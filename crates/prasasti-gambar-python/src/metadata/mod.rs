//! Native metadata reading, rewriting, and sidecar creation via prasasti-gambar.

mod edits;
mod options;
mod types;

use std::borrow::Cow;
use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::Arc;

use prasasti_gambar::{
    BackupPolicy, DestinationPolicy, Edit, EditPlan, Group, Metadata, PathOptions, ReadOptions,
    SymlinkPolicy, TagSelector, Value,
};
use pyo3::IntoPyObjectExt;
use pyo3::buffer::PyBuffer;
use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyAny, PyBool, PyBytes, PyDict, PyIterator, PyList, PyString, PyTuple};

use crate::{buffer, errors};
use edits::{PyEdit, PyEditPlan, parse_edits, parse_keep_selectors};
use options::{parse_read_options, parse_sidecar_format, parse_write_options};
use types::{
    PyDiagnostic, PyMetadata, PyRational, PyTag, PyTagSelector, PyWriteReport, PyWriteResult,
};

/// Adapter exposing a Python binary file-like object as `Read + Seek`.
struct PySeekRead {
    stream: Py<PyAny>,
    saved_error: Option<PyErr>,
}

impl PySeekRead {
    fn open(object: &Bound<'_, PyAny>) -> PyResult<Self> {
        if object.is_instance_of::<PyString>() || object.hasattr("__fspath__")? {
            return Err(PyTypeError::new_err(
                "expected bytes-like data or a seekable binary file object; use read_path() for paths",
            ));
        }
        let read_attr = object.getattr("read").ok();
        let seek_attr = object.getattr("seek").ok();
        if !read_attr.is_some_and(|attr| attr.is_callable())
            || !seek_attr.is_some_and(|attr| attr.is_callable())
        {
            return Err(PyTypeError::new_err(
                "expected bytes-like data or a seekable binary file object with .read() and .seek()",
            ));
        }
        Ok(Self {
            stream: object.clone().unbind(),
            saved_error: None,
        })
    }

    fn fail(&mut self, error: PyErr) -> io::Error {
        self.saved_error = Some(error);
        io::Error::other("python stream error")
    }
}

impl Read for PySeekRead {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        Python::attach(|py| {
            let stream = self.stream.bind(py);
            let chunk = match stream.call_method1("read", (out.len(),)) {
                Ok(chunk) => chunk,
                Err(error) => return Err(self.fail(error)),
            };
            if chunk.is_instance_of::<PyString>() {
                return Err(self.fail(PyTypeError::new_err(
                    "file object must be opened in binary mode",
                )));
            }
            if let Ok(bytes) = chunk.cast::<PyBytes>() {
                let slice = bytes.as_bytes();
                let count = slice.len().min(out.len());
                out[..count].copy_from_slice(&slice[..count]);
                return Ok(count);
            }
            match buffer::bytes_of(&chunk, "stream read result") {
                Ok(vec) => {
                    let count = vec.len().min(out.len());
                    out[..count].copy_from_slice(&vec[..count]);
                    Ok(count)
                }
                Err(error) => Err(self.fail(error)),
            }
        })
    }
}

impl Seek for PySeekRead {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let (offset, whence): (i64, i32) = match pos {
            SeekFrom::Start(at) => (
                i64::try_from(at).map_err(|_| io::Error::other("seek offset overflows i64"))?,
                0,
            ),
            SeekFrom::Current(at) => (at, 1),
            SeekFrom::End(at) => (at, 2),
        };
        Python::attach(|py| {
            let stream = self.stream.bind(py);
            let position = match stream.call_method1("seek", (offset, whence)) {
                Ok(pos) => pos,
                Err(error) => return Err(self.fail(error)),
            };
            match position.extract::<u64>() {
                Ok(value) => Ok(value),
                Err(error) => Err(self.fail(error)),
            }
        })
    }
}

fn is_buffer(object: &Bound<'_, PyAny>) -> bool {
    PyBuffer::<u8>::get(object).is_ok()
}

fn meta_err(py: Python<'_>, error: prasasti_gambar::Error, stream_error: Option<PyErr>) -> PyErr {
    if let Some(py_err) = stream_error {
        return py_err;
    }
    errors::metadata(py, error)
}

fn read_opt_dict<'py>(
    options: Option<&Bound<'py, PyDict>>,
) -> PyResult<prasasti_gambar::ReadOptions> {
    match options {
        Some(dict) => parse_read_options(dict),
        None => Ok(prasasti_gambar::ReadOptions::default()),
    }
}

fn write_opt_dict<'py>(
    options: Option<&Bound<'py, PyDict>>,
) -> PyResult<prasasti_gambar::WriteOptions> {
    match options {
        Some(dict) => parse_write_options(dict),
        None => Ok(prasasti_gambar::WriteOptions::default()),
    }
}

/// Reads metadata from bytes-like data or a seekable binary file object.
#[pyfunction]
#[pyo3(signature = (source, options=None))]
fn read_metadata(
    py: Python<'_>,
    source: &Bound<'_, PyAny>,
    options: Option<&Bound<'_, PyDict>>,
) -> PyResult<PyMetadata> {
    let parsed_options = read_opt_dict(options)?;
    if is_buffer(source) {
        let result = buffer::with_bytes(py, source, "source", |bytes| {
            prasasti_gambar::read_bytes(bytes, &parsed_options)
        })?;
        return match result {
            Ok(metadata) => Ok(PyMetadata {
                inner: Arc::new(metadata),
            }),
            Err(error) => Err(errors::metadata(py, error)),
        };
    }

    let mut reader = PySeekRead::open(source)?;
    let result = py.detach(|| prasasti_gambar::read(&mut reader, &parsed_options));
    match result {
        Ok(metadata) => Ok(PyMetadata {
            inner: Arc::new(metadata),
        }),
        Err(error) => Err(meta_err(py, error, reader.saved_error)),
    }
}

/// Reads metadata from a file path, using the extension hint as prasasti-gambar does.
#[pyfunction]
#[pyo3(signature = (path, options=None))]
fn read_metadata_path(
    py: Python<'_>,
    path: PathBuf,
    options: Option<&Bound<'_, PyDict>>,
) -> PyResult<PyMetadata> {
    let parsed_options = read_opt_dict(options)?;
    let result = py.detach(|| prasasti_gambar::read_path(&path, &parsed_options));
    match result {
        Ok(metadata) => Ok(PyMetadata {
            inner: Arc::new(metadata),
        }),
        Err(error) => Err(errors::metadata(py, error)),
    }
}

/// Applies metadata edits to bytes-like data or a seekable binary file object.
#[pyfunction]
#[pyo3(signature = (source, edits, options=None))]
fn rewrite_metadata(
    py: Python<'_>,
    source: &Bound<'_, PyAny>,
    edits: &Bound<'_, PyAny>,
    options: Option<&Bound<'_, PyDict>>,
) -> PyResult<PyWriteResult> {
    let plan = parse_edits(edits)?;
    let parsed_options = write_opt_dict(options)?;

    if is_buffer(source) {
        let outcome = buffer::with_bytes(py, source, "source", |bytes| {
            let mut cursor = Cursor::new(bytes);
            let mut output = Vec::new();
            prasasti_gambar::rewrite(&mut cursor, &mut output, &plan, &parsed_options)
                .map(|report| (output, report))
        })?;
        return match outcome {
            Ok((data, report)) => Ok(PyWriteResult { data, report }),
            Err(error) => Err(errors::metadata(py, error)),
        };
    }

    let mut reader = PySeekRead::open(source)?;
    let outcome = py.detach(|| {
        let mut output = Vec::new();
        prasasti_gambar::rewrite(&mut reader, &mut output, &plan, &parsed_options)
            .map(|report| (output, report))
    });
    match outcome {
        Ok((data, report)) => Ok(PyWriteResult { data, report }),
        Err(error) => Err(meta_err(py, error, reader.saved_error)),
    }
}

fn build_path_options(
    preserve_timestamps: bool,
    backup: bool,
    overwrite: bool,
    follow_symlinks: bool,
) -> PathOptions {
    let mut opts = PathOptions::default();
    opts.preserve_timestamps = preserve_timestamps;
    opts.backup = if backup {
        BackupPolicy::Original
    } else {
        BackupPolicy::None
    };
    opts.destination = if overwrite {
        DestinationPolicy::Overwrite
    } else {
        DestinationPolicy::CreateOnly
    };
    opts.symlinks = if follow_symlinks {
        SymlinkPolicy::Follow
    } else {
        SymlinkPolicy::Refuse
    };
    opts
}

fn parse_batch_paths(items: &Bound<'_, PyAny>) -> PyResult<Vec<PathBuf>> {
    if items.is_instance_of::<PyString>() {
        return Err(PyTypeError::new_err(
            "paths must be an iterable of file paths, not a single str",
        ));
    }
    let iter = PyIterator::from_object(items)?;
    let mut paths = Vec::new();
    for item in iter {
        paths.push(item?.extract::<PathBuf>()?);
    }
    Ok(paths)
}

fn parse_batch_pairs(items: &Bound<'_, PyAny>) -> PyResult<Vec<(PathBuf, PathBuf)>> {
    if items.is_instance_of::<PyString>() {
        return Err(PyTypeError::new_err(
            "items must be an iterable of paths or (source, destination) pairs",
        ));
    }
    let iter = PyIterator::from_object(items)?;
    let mut pairs = Vec::new();
    for item in iter {
        let item = item?;
        if let Ok(tuple) = item.cast::<PyTuple>() {
            if tuple.len() != 2 {
                return Err(PyTypeError::new_err(
                    "batch path pairs must have length 2: (source, destination)",
                ));
            }
            let src = tuple.get_item(0)?.extract::<PathBuf>()?;
            let dst = tuple.get_item(1)?.extract::<PathBuf>()?;
            pairs.push((src, dst));
        } else if let Ok(path) = item.extract::<PathBuf>() {
            pairs.push((path.clone(), path));
        } else {
            return Err(PyTypeError::new_err(
                "each batch item must be a path or a (source, destination) tuple",
            ));
        }
    }
    Ok(pairs)
}

fn batch_result_to_py<'py, T, U>(
    py: Python<'py>,
    items: Vec<prasasti_gambar::BatchItem<T>>,
    convert: impl Fn(T) -> U,
) -> PyResult<Bound<'py, PyList>>
where
    U: IntoPyObjectExt<'py>,
{
    let list = PyList::empty(py);
    for item in items {
        let path_obj = item.path.into_py_any(py)?;
        match item.result {
            Ok(value) => {
                let ok_obj = convert(value).into_py_any(py)?;
                list.append((path_obj, ok_obj, py.None()))?;
            }
            Err(error) => {
                let py_err = errors::metadata(py, error);
                list.append((path_obj, py.None(), py_err.into_value(py)))?;
            }
        }
    }
    Ok(list)
}

/// Applies metadata edits from `source` to `destination` safely via a sibling temporary file.
#[pyfunction]
#[pyo3(signature = (source, destination, edits, options=None, *, preserve_timestamps=false, backup=false, overwrite=true, follow_symlinks=true))]
#[allow(clippy::too_many_arguments)]
fn rewrite_metadata_path(
    py: Python<'_>,
    source: PathBuf,
    destination: PathBuf,
    edits: &Bound<'_, PyAny>,
    options: Option<&Bound<'_, PyDict>>,
    preserve_timestamps: bool,
    backup: bool,
    overwrite: bool,
    follow_symlinks: bool,
) -> PyResult<PyWriteReport> {
    let plan = parse_edits(edits)?;
    let parsed_options = write_opt_dict(options)?;
    let path_options = build_path_options(preserve_timestamps, backup, overwrite, follow_symlinks);

    let outcome = py.detach(|| {
        prasasti_gambar::rewrite_path_options(
            source,
            destination,
            &plan,
            &parsed_options,
            &path_options,
        )
    });

    match outcome {
        Ok(report) => Ok(PyWriteReport { inner: report }),
        Err(error) => Err(errors::metadata(py, error)),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum KeepIcc {
    None,
    All,
    Foreign,
}

fn parse_keep_icc(value: &Bound<'_, PyAny>) -> PyResult<KeepIcc> {
    if let Ok(flag) = value.cast::<PyBool>() {
        return Ok(if flag.is_true() {
            KeepIcc::All
        } else {
            KeepIcc::None
        });
    }
    if let Ok(text) = value.extract::<String>() {
        return match text.trim().to_ascii_lowercase().as_str() {
            "none" => Ok(KeepIcc::None),
            "all" => Ok(KeepIcc::All),
            "foreign" => Ok(KeepIcc::Foreign),
            _ => Err(PyValueError::new_err(format!(
                "invalid keep_icc mode {text:?}; expected False/'none', True/'all', or 'foreign'"
            ))),
        };
    }
    Err(PyTypeError::new_err(
        "keep_icc must be a bool or one of 'none', 'all', 'foreign'",
    ))
}

fn is_libjxl_srgb(description: &str) -> bool {
    let mut parts = description.split('_');
    matches!(
        (
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
        ),
        (Some("Gra"), Some("D65"), Some(_), Some("SRG"), None)
    )
}

fn metadata_has_foreign_icc(metadata: &Metadata) -> bool {
    let mut has_icc = false;
    let mut exact = None;
    let mut fallback = None;
    for tag in metadata.tags() {
        if tag.group().family() != "ICC_Profile" {
            continue;
        }
        has_icc = true;
        if tag.group() == Group::IccProfile
            && let Value::Text(text) = tag.raw_value()
        {
            let clean = text.trim_end_matches('\0');
            if tag.name() == "ProfileDescription" {
                exact = Some(clean);
                break;
            }
            if fallback.is_none() && tag.name().starts_with("ProfileDescription") {
                fallback = Some(clean);
            }
        }
    }
    if !has_icc {
        return false;
    }
    let description = exact.or(fallback).unwrap_or("");
    !description.to_lowercase().contains("srgb") && !is_libjxl_srgb(description)
}

fn strip_plan(mut keep: Vec<TagSelector>, keep_icc: bool) -> EditPlan {
    if keep_icc {
        keep.push(TagSelector::named("ICC_Profile"));
    }
    if keep.is_empty() {
        EditPlan::from([Edit::clear_all()])
    } else {
        EditPlan::from([Edit::clear_except(keep)])
    }
}

/// Checks whether a Metadata object, buffer, or seekable binary stream embeds a
/// non-sRGB ICC color profile.
#[pyfunction]
#[pyo3(signature = (source, options=None))]
fn has_foreign_icc(
    py: Python<'_>,
    source: &Bound<'_, PyAny>,
    options: Option<&Bound<'_, PyDict>>,
) -> PyResult<bool> {
    if let Ok(metadata) = source.cast::<PyMetadata>() {
        return Ok(metadata_has_foreign_icc(&metadata.borrow().inner));
    }
    let metadata = read_metadata(py, source, options)?;
    Ok(metadata_has_foreign_icc(&metadata.inner))
}

/// Checks whether a file on disk embeds a non-sRGB ICC color profile.
#[pyfunction]
#[pyo3(signature = (path, options=None))]
fn has_foreign_icc_path(
    py: Python<'_>,
    path: PathBuf,
    options: Option<&Bound<'_, PyDict>>,
) -> PyResult<bool> {
    let parsed_options = read_opt_dict(options)?;
    let result = py.detach(|| {
        prasasti_gambar::read_path(&path, &parsed_options)
            .map(|meta| metadata_has_foreign_icc(&meta))
    });
    result.map_err(|error| errors::metadata(py, error))
}

/// Strips writable metadata from bytes-like data or a seekable binary stream.
#[pyfunction]
#[pyo3(signature = (source, *, keep_icc=None, keep=None, options=None))]
fn strip_metadata(
    py: Python<'_>,
    source: &Bound<'_, PyAny>,
    keep_icc: Option<&Bound<'_, PyAny>>,
    keep: Option<&Bound<'_, PyAny>>,
    options: Option<&Bound<'_, PyDict>>,
) -> PyResult<PyWriteResult> {
    let keep_mode = match keep_icc {
        Some(value) => parse_keep_icc(value)?,
        None => KeepIcc::None,
    };
    let extra_keep = match keep {
        Some(value) => parse_keep_selectors(value)?,
        None => Vec::new(),
    };
    let parsed_options = write_opt_dict(options)?;

    if is_buffer(source) {
        let outcome = buffer::with_bytes(py, source, "source", |bytes| {
            let keep_profile = match keep_mode {
                KeepIcc::None => false,
                KeepIcc::All => true,
                KeepIcc::Foreign => metadata_has_foreign_icc(&prasasti_gambar::read_bytes(
                    bytes,
                    &ReadOptions::default(),
                )?),
            };
            let plan = strip_plan(extra_keep.clone(), keep_profile);
            let mut cursor = Cursor::new(bytes);
            let mut output = Vec::new();
            prasasti_gambar::rewrite(&mut cursor, &mut output, &plan, &parsed_options)
                .map(|report| (output, report))
        })?;
        return match outcome {
            Ok((data, report)) => Ok(PyWriteResult { data, report }),
            Err(error) => Err(errors::metadata(py, error)),
        };
    }

    let mut reader = PySeekRead::open(source)?;
    let outcome = py.detach(|| {
        let keep_profile = match keep_mode {
            KeepIcc::None => false,
            KeepIcc::All => true,
            KeepIcc::Foreign => {
                let meta = prasasti_gambar::read(&mut reader, &ReadOptions::default())?;
                reader.rewind()?;
                metadata_has_foreign_icc(&meta)
            }
        };
        let plan = strip_plan(extra_keep, keep_profile);
        let mut output = Vec::new();
        prasasti_gambar::rewrite(&mut reader, &mut output, &plan, &parsed_options)
            .map(|report| (output, report))
    });
    match outcome {
        Ok((data, report)) => Ok(PyWriteResult { data, report }),
        Err(error) => Err(meta_err(py, error, reader.saved_error)),
    }
}

/// Strips writable metadata from a file on disk, in-place when `destination` is `None`.
#[pyfunction]
#[pyo3(signature = (source, destination=None, *, keep_icc=None, keep=None, preserve_timestamps=false, backup=false, overwrite=true, follow_symlinks=true, options=None))]
#[allow(clippy::too_many_arguments)]
fn strip_metadata_path(
    py: Python<'_>,
    source: PathBuf,
    destination: Option<PathBuf>,
    keep_icc: Option<&Bound<'_, PyAny>>,
    keep: Option<&Bound<'_, PyAny>>,
    preserve_timestamps: bool,
    backup: bool,
    overwrite: bool,
    follow_symlinks: bool,
    options: Option<&Bound<'_, PyDict>>,
) -> PyResult<PyWriteReport> {
    let keep_mode = match keep_icc {
        Some(value) => parse_keep_icc(value)?,
        None => KeepIcc::None,
    };
    let extra_keep = match keep {
        Some(value) => parse_keep_selectors(value)?,
        None => Vec::new(),
    };
    let parsed_options = write_opt_dict(options)?;
    let destination = destination.unwrap_or_else(|| source.clone());
    let path_options = build_path_options(preserve_timestamps, backup, overwrite, follow_symlinks);

    let outcome = py.detach(
        || -> Result<prasasti_gambar::WriteReport, prasasti_gambar::Error> {
            prasasti_gambar::rewrite_path_with_options(
                source,
                destination,
                &parsed_options,
                &path_options,
                |input| {
                    let keep_profile = match keep_mode {
                        KeepIcc::None => false,
                        KeepIcc::All => true,
                        KeepIcc::Foreign => {
                            let meta = prasasti_gambar::read(input, &ReadOptions::default())?;
                            metadata_has_foreign_icc(&meta)
                        }
                    };
                    Ok(Cow::Owned(strip_plan(extra_keep, keep_profile)))
                },
            )
        },
    );

    match outcome {
        Ok(report) => Ok(PyWriteReport { inner: report }),
        Err(error) => Err(errors::metadata(py, error)),
    }
}

/// Reads metadata for each path in a batch, isolating failures per file.
#[pyfunction]
#[pyo3(signature = (paths, options=None))]
fn read_metadata_batch<'py>(
    py: Python<'py>,
    paths: &Bound<'py, PyAny>,
    options: Option<&Bound<'py, PyDict>>,
) -> PyResult<Bound<'py, PyList>> {
    let parsed_paths = parse_batch_paths(paths)?;
    let parsed_options = read_opt_dict(options)?;
    let results = py.detach(|| prasasti_gambar::read_batch(parsed_paths, &parsed_options));
    batch_result_to_py(py, results, |metadata| PyMetadata {
        inner: Arc::new(metadata),
    })
}

/// Applies metadata edits to each path or `(source, destination)` pair in a batch.
#[pyfunction]
#[pyo3(signature = (items, edits, options=None, *, preserve_timestamps=false, backup=false, overwrite=true, follow_symlinks=true))]
#[allow(clippy::too_many_arguments)]
fn rewrite_metadata_batch<'py>(
    py: Python<'py>,
    items: &Bound<'py, PyAny>,
    edits: &Bound<'py, PyAny>,
    options: Option<&Bound<'py, PyDict>>,
    preserve_timestamps: bool,
    backup: bool,
    overwrite: bool,
    follow_symlinks: bool,
) -> PyResult<Bound<'py, PyList>> {
    let pairs = parse_batch_pairs(items)?;
    let plan = parse_edits(edits)?;
    let parsed_options = write_opt_dict(options)?;
    let path_options = build_path_options(preserve_timestamps, backup, overwrite, follow_symlinks);
    let results =
        py.detach(|| prasasti_gambar::rewrite_batch(pairs, &plan, &parsed_options, &path_options));
    batch_result_to_py(py, results, |report| PyWriteReport { inner: report })
}

/// Strips writable metadata across a batch of paths or `(source, destination)` pairs.
#[pyfunction]
#[pyo3(signature = (items, *, keep_icc=None, keep=None, preserve_timestamps=false, backup=false, overwrite=true, follow_symlinks=true, options=None))]
#[allow(clippy::too_many_arguments)]
fn strip_metadata_batch<'py>(
    py: Python<'py>,
    items: &Bound<'py, PyAny>,
    keep_icc: Option<&Bound<'py, PyAny>>,
    keep: Option<&Bound<'py, PyAny>>,
    preserve_timestamps: bool,
    backup: bool,
    overwrite: bool,
    follow_symlinks: bool,
    options: Option<&Bound<'py, PyDict>>,
) -> PyResult<Bound<'py, PyList>> {
    let pairs = parse_batch_pairs(items)?;
    let keep_mode = match keep_icc {
        Some(value) => parse_keep_icc(value)?,
        None => KeepIcc::None,
    };
    let extra_keep = match keep {
        Some(value) => parse_keep_selectors(value)?,
        None => Vec::new(),
    };
    let parsed_options = write_opt_dict(options)?;
    let path_options = build_path_options(preserve_timestamps, backup, overwrite, follow_symlinks);
    let results = py.detach(|| {
        prasasti_gambar::rewrite_batch_with(pairs, &parsed_options, &path_options, |_, input| {
            let keep_profile = match keep_mode {
                KeepIcc::None => false,
                KeepIcc::All => true,
                KeepIcc::Foreign => {
                    let meta = prasasti_gambar::read(input, &ReadOptions::default())?;
                    metadata_has_foreign_icc(&meta)
                }
            };
            Ok(Cow::Owned(strip_plan(extra_keep.clone(), keep_profile)))
        })
    });
    batch_result_to_py(py, results, |report| PyWriteReport { inner: report })
}

/// Creates a metadata-only sidecar (XMP, EXIF, EXV, or ICC) from edits.
#[pyfunction]
#[pyo3(signature = (edits, format="xmp", options=None))]
fn create_sidecar(
    py: Python<'_>,
    edits: &Bound<'_, PyAny>,
    format: &str,
    options: Option<&Bound<'_, PyDict>>,
) -> PyResult<PyWriteResult> {
    let plan = parse_edits(edits)?;
    let sidecar_format = parse_sidecar_format(format)?;
    let parsed_options = write_opt_dict(options)?;

    let outcome = py.detach(|| {
        let mut output = Vec::new();
        prasasti_gambar::create_sidecar_as(sidecar_format, &mut output, &plan, &parsed_options)
            .map(|report| (output, report))
    });

    match outcome {
        Ok((data, report)) => Ok(PyWriteResult { data, report }),
        Err(error) => Err(errors::metadata(py, error)),
    }
}

/// Registers metadata classes and functions on the native module.
pub(crate) fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_class::<PyRational>()?;
    module.add_class::<PyTagSelector>()?;
    module.add_class::<PyDiagnostic>()?;
    module.add_class::<PyTag>()?;
    module.add_class::<PyMetadata>()?;
    module.add_class::<PyEdit>()?;
    module.add_class::<PyEditPlan>()?;
    module.add_class::<PyWriteReport>()?;
    module.add_class::<PyWriteResult>()?;
    module.add_function(wrap_pyfunction!(read_metadata, module)?)?;
    module.add_function(wrap_pyfunction!(read_metadata_path, module)?)?;
    module.add_function(wrap_pyfunction!(read_metadata_batch, module)?)?;
    module.add_function(wrap_pyfunction!(rewrite_metadata, module)?)?;
    module.add_function(wrap_pyfunction!(rewrite_metadata_path, module)?)?;
    module.add_function(wrap_pyfunction!(rewrite_metadata_batch, module)?)?;
    module.add_function(wrap_pyfunction!(has_foreign_icc, module)?)?;
    module.add_function(wrap_pyfunction!(has_foreign_icc_path, module)?)?;
    module.add_function(wrap_pyfunction!(strip_metadata, module)?)?;
    module.add_function(wrap_pyfunction!(strip_metadata_path, module)?)?;
    module.add_function(wrap_pyfunction!(strip_metadata_batch, module)?)?;
    module.add_function(wrap_pyfunction!(create_sidecar, module)?)?;
    Ok(())
}
