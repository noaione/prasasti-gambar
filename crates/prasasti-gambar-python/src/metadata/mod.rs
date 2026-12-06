//! Native metadata reading, rewriting, and sidecar creation via metagambar.

mod edits;
mod options;
mod types;

use std::fs::{File, FileTimes, OpenOptions};
use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use metagambar::{Edit, EditPlan, Group, Metadata, ReadOptions, TagSelector, Value};
use pyo3::buffer::PyBuffer;
use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyAny, PyBool, PyBytes, PyDict, PyString};

use crate::{buffer, errors};
use edits::{PyEdit, PyEditPlan, parse_edits, parse_keep_selectors};
use options::{parse_read_options, parse_sidecar_format, parse_write_options};
use types::{
    PyDiagnostic, PyMetadata, PyRational, PyTag, PyTagSelector, PyWriteReport, PyWriteResult,
};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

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

fn meta_err(py: Python<'_>, error: metagambar::Error, stream_error: Option<PyErr>) -> PyErr {
    if let Some(py_err) = stream_error {
        return py_err;
    }
    errors::metadata(py, error)
}

fn read_opt_dict<'py>(options: Option<&Bound<'py, PyDict>>) -> PyResult<metagambar::ReadOptions> {
    match options {
        Some(dict) => parse_read_options(dict),
        None => Ok(metagambar::ReadOptions::default()),
    }
}

fn write_opt_dict<'py>(options: Option<&Bound<'py, PyDict>>) -> PyResult<metagambar::WriteOptions> {
    match options {
        Some(dict) => parse_write_options(dict),
        None => Ok(metagambar::WriteOptions::default()),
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
            metagambar::read_bytes(bytes, &parsed_options)
        })?;
        return match result {
            Ok(metadata) => Ok(PyMetadata {
                inner: Arc::new(metadata),
            }),
            Err(error) => Err(errors::metadata(py, error)),
        };
    }

    let mut reader = PySeekRead::open(source)?;
    let result = py.detach(|| metagambar::read(&mut reader, &parsed_options));
    match result {
        Ok(metadata) => Ok(PyMetadata {
            inner: Arc::new(metadata),
        }),
        Err(error) => Err(meta_err(py, error, reader.saved_error)),
    }
}

/// Reads metadata from a file path, using the extension hint as metagambar does.
#[pyfunction]
#[pyo3(signature = (path, options=None))]
fn read_metadata_path(
    py: Python<'_>,
    path: PathBuf,
    options: Option<&Bound<'_, PyDict>>,
) -> PyResult<PyMetadata> {
    let parsed_options = read_opt_dict(options)?;
    let result = py.detach(|| metagambar::read_path(&path, &parsed_options));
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
            metagambar::rewrite(&mut cursor, &mut output, &plan, &parsed_options)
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
        metagambar::rewrite(&mut reader, &mut output, &plan, &parsed_options)
            .map(|report| (output, report))
    });
    match outcome {
        Ok((data, report)) => Ok(PyWriteResult { data, report }),
        Err(error) => Err(meta_err(py, error, reader.saved_error)),
    }
}

fn open_temp_sibling(destination: &Path, in_place: bool) -> io::Result<(PathBuf, File)> {
    let parent = destination
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let stem = destination
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("output");
    let pid = std::process::id();
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    if in_place {
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
    }
    loop {
        let count = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".{stem}.jixelli-{pid}-{count}.tmp"));
        match options.open(&candidate) {
            Ok(file) => return Ok((candidate, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
}

/// Applies metadata edits from `source` to `destination` safely via a sibling temporary file.
#[pyfunction]
#[pyo3(signature = (source, destination, edits, options=None, *, preserve_timestamps=false))]
fn rewrite_metadata_path(
    py: Python<'_>,
    source: PathBuf,
    destination: PathBuf,
    edits: &Bound<'_, PyAny>,
    options: Option<&Bound<'_, PyDict>>,
    preserve_timestamps: bool,
) -> PyResult<PyWriteReport> {
    let plan = parse_edits(edits)?;
    let parsed_options = write_opt_dict(options)?;

    let outcome = py.detach(|| -> Result<metagambar::WriteReport, metagambar::Error> {
        let mut input = File::open(&source)?;
        let stat = input.metadata()?;
        let saved_times = preserve_timestamps.then(|| file_times(&stat));
        let permissions = (source == destination).then(|| stat.permissions());
        write_atomic(&destination, saved_times, permissions, |temp_file| {
            metagambar::rewrite(&mut input, temp_file, &plan, &parsed_options)
        })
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

fn file_times(meta: &std::fs::Metadata) -> FileTimes {
    let mut times = FileTimes::new();
    if let Ok(accessed) = meta.accessed() {
        times = times.set_accessed(accessed);
    }
    if let Ok(modified) = meta.modified() {
        times = times.set_modified(modified);
    }
    times
}

fn write_atomic(
    destination: &Path,
    times: Option<FileTimes>,
    permissions: Option<std::fs::Permissions>,
    write: impl FnOnce(&mut File) -> Result<metagambar::WriteReport, metagambar::Error>,
) -> Result<metagambar::WriteReport, metagambar::Error> {
    let (temp_path, mut temp_file) = open_temp_sibling(destination, permissions.is_some())?;
    let staged = (|| {
        let report = write(&mut temp_file)?;
        if permissions.is_some() && !report.changed() {
            return Ok((report, false));
        }
        if let Some(times) = times {
            temp_file.set_times(times)?;
        }
        if let Some(permissions) = permissions {
            #[cfg(unix)]
            let permissions = {
                use std::os::unix::fs::PermissionsExt;
                std::fs::Permissions::from_mode(permissions.mode() & 0o777)
            };
            temp_file.set_permissions(permissions)?;
        }
        temp_file.sync_all()?;
        Ok((report, true))
    })();
    drop(temp_file);
    if let Ok((report, true)) = staged {
        if let Err(error) = std::fs::rename(&temp_path, destination) {
            let _ = std::fs::remove_file(&temp_path);
            return Err(error.into());
        }
        Ok(report)
    } else {
        let _ = std::fs::remove_file(&temp_path);
        staged.map(|(report, _)| report)
    }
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
        metagambar::read_path(&path, &parsed_options).map(|meta| metadata_has_foreign_icc(&meta))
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
                KeepIcc::Foreign => metadata_has_foreign_icc(&metagambar::read_bytes(
                    bytes,
                    &ReadOptions::default(),
                )?),
            };
            let plan = strip_plan(extra_keep.clone(), keep_profile);
            let mut cursor = Cursor::new(bytes);
            let mut output = Vec::new();
            metagambar::rewrite(&mut cursor, &mut output, &plan, &parsed_options)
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
                let meta = metagambar::read(&mut reader, &ReadOptions::default())?;
                reader.rewind()?;
                metadata_has_foreign_icc(&meta)
            }
        };
        let plan = strip_plan(extra_keep, keep_profile);
        let mut output = Vec::new();
        metagambar::rewrite(&mut reader, &mut output, &plan, &parsed_options)
            .map(|report| (output, report))
    });
    match outcome {
        Ok((data, report)) => Ok(PyWriteResult { data, report }),
        Err(error) => Err(meta_err(py, error, reader.saved_error)),
    }
}

/// Strips writable metadata from a file on disk, in-place when `destination` is `None`.
#[pyfunction]
#[pyo3(signature = (source, destination=None, *, keep_icc=None, keep=None, preserve_timestamps=false, options=None))]
fn strip_metadata_path(
    py: Python<'_>,
    source: PathBuf,
    destination: Option<PathBuf>,
    keep_icc: Option<&Bound<'_, PyAny>>,
    keep: Option<&Bound<'_, PyAny>>,
    preserve_timestamps: bool,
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

    let outcome = py.detach(|| -> Result<metagambar::WriteReport, metagambar::Error> {
        let mut input = File::open(&source)?;
        let stat = input.metadata()?;
        let saved_times = preserve_timestamps.then(|| file_times(&stat));
        let permissions = (source == destination).then(|| stat.permissions());
        let keep_profile = match keep_mode {
            KeepIcc::None => false,
            KeepIcc::All => true,
            KeepIcc::Foreign => {
                let meta = metagambar::read(&mut input, &ReadOptions::default())?;
                input.rewind()?;
                metadata_has_foreign_icc(&meta)
            }
        };
        let plan = strip_plan(extra_keep, keep_profile);
        write_atomic(&destination, saved_times, permissions, |temp_file| {
            metagambar::rewrite(&mut input, temp_file, &plan, &parsed_options)
        })
    });

    match outcome {
        Ok(report) => Ok(PyWriteReport { inner: report }),
        Err(error) => Err(errors::metadata(py, error)),
    }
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
        metagambar::create_sidecar_as(sidecar_format, &mut output, &plan, &parsed_options)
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
    module.add_function(wrap_pyfunction!(rewrite_metadata, module)?)?;
    module.add_function(wrap_pyfunction!(rewrite_metadata_path, module)?)?;
    module.add_function(wrap_pyfunction!(has_foreign_icc, module)?)?;
    module.add_function(wrap_pyfunction!(has_foreign_icc_path, module)?)?;
    module.add_function(wrap_pyfunction!(strip_metadata, module)?)?;
    module.add_function(wrap_pyfunction!(strip_metadata_path, module)?)?;
    module.add_function(wrap_pyfunction!(create_sidecar, module)?)?;
    Ok(())
}
