//! Option dictionary validation for metadata reading and rewriting.

use std::path::PathBuf;

use prasasti_gambar::{ByteOrder, ReadOptions, SidecarFormat, WriteOptions};
use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyBool, PyDict};

use crate::options;

const READ_KEYS: &[&str] = &[
    "unknown_tags",
    "filesystem_tags",
    "extract_xml_blocks",
    "extract_jumbf_blocks",
    "extract_geo_tiff_blocks",
    "extract_exr_parts",
    "extract_mrc_frames",
    "extract_xisf_structures",
    "geolocation_database",
    "max_metadata_bytes",
];

const WRITE_KEYS: &[&str] = &[
    "new_exif_byte_order",
    "xmp_toolkit",
    "wrap_jxl_codestream",
    "remove_gain_maps",
    "iptc_time_offset_minutes",
];

const BYTE_ORDER_CHOICES: &[(&str, ByteOrder)] =
    &[("big", ByteOrder::Big), ("little", ByteOrder::Little)];

const SIDECAR_FORMAT_CHOICES: &[(&str, SidecarFormat)] = &[
    ("xmp", SidecarFormat::Xmp),
    ("exif", SidecarFormat::Exif),
    ("exv", SidecarFormat::Exv),
    ("icc", SidecarFormat::Icc),
    ("mie", SidecarFormat::Mie),
];

fn u64_opt(dict: &Bound<'_, PyDict>, key: &str) -> PyResult<Option<u64>> {
    match options::get(dict, key)? {
        None => Ok(None),
        Some(value) => {
            if value.is_instance_of::<PyBool>() {
                return Err(PyTypeError::new_err(format!(
                    "option '{key}' must be a non-negative int"
                )));
            }
            let number = value
                .extract::<i128>()
                .map_err(|_| PyTypeError::new_err(format!("option '{key}' must be an int")))?;
            u64::try_from(number)
                .map(Some)
                .map_err(|_| PyValueError::new_err(format!("option '{key}' must be >= 0")))
        }
    }
}

fn i16_opt(dict: &Bound<'_, PyDict>, key: &str) -> PyResult<Option<i16>> {
    match options::get(dict, key)? {
        None => Ok(None),
        Some(value) => {
            if value.is_instance_of::<PyBool>() {
                return Err(PyTypeError::new_err(format!(
                    "option '{key}' must be an int"
                )));
            }
            let number = value
                .extract::<i64>()
                .map_err(|_| PyTypeError::new_err(format!("option '{key}' must be an int")))?;
            i16::try_from(number).map(Some).map_err(|_| {
                PyValueError::new_err(format!("option '{key}' must be in -1439..=1439"))
            })
        }
    }
}

/// Parses a `ReadOptions` dictionary into `prasasti_gambar::ReadOptions`.
pub(crate) fn parse_read_options(options_dict: &Bound<'_, PyDict>) -> PyResult<ReadOptions> {
    options::check_unknown(options_dict, READ_KEYS, "metadata reader")?;
    let mut parsed = ReadOptions::default();
    if let Some(value) = options::bool_opt(options_dict, "filesystem_tags")? {
        parsed.filesystem_tags = value;
    }
    if let Some(value) = options::bool_opt(options_dict, "unknown_tags")? {
        parsed.unknown_tags = value;
    }
    if let Some(value) = options::bool_opt(options_dict, "extract_xml_blocks")? {
        parsed.extract_xml_blocks = value;
    }
    if let Some(value) = options::bool_opt(options_dict, "extract_jumbf_blocks")? {
        parsed.extract_jumbf_blocks = value;
    }
    if let Some(value) = options::bool_opt(options_dict, "extract_geo_tiff_blocks")? {
        parsed.extract_geo_tiff_blocks = value;
    }
    if let Some(value) = options::bool_opt(options_dict, "extract_exr_parts")? {
        parsed.extract_exr_parts = value;
    }
    if let Some(value) = options::bool_opt(options_dict, "extract_mrc_frames")? {
        parsed.extract_mrc_frames = value;
    }
    if let Some(value) = options::bool_opt(options_dict, "extract_xisf_structures")? {
        parsed.extract_xisf_structures = value;
    }
    if let Some(value) = options::get(options_dict, "geolocation_database")? {
        let path = value.extract::<PathBuf>().map_err(|_| {
            PyTypeError::new_err("option 'geolocation_database' must be a str or path-like")
        })?;
        parsed.geolocation_database = Some(path);
    }
    if let Some(value) = u64_opt(options_dict, "max_metadata_bytes")? {
        parsed.max_metadata_bytes = value;
    }
    Ok(parsed)
}

/// Parses a `WriteOptions` dictionary into `prasasti_gambar::WriteOptions`.
pub(crate) fn parse_write_options(options_dict: &Bound<'_, PyDict>) -> PyResult<WriteOptions> {
    options::check_unknown(options_dict, WRITE_KEYS, "metadata writer")?;
    let mut parsed = WriteOptions::default();
    if let Some(order) =
        options::str_choice_opt(options_dict, "new_exif_byte_order", BYTE_ORDER_CHOICES)?
    {
        parsed.new_exif_byte_order = order;
    }
    if let Some(toolkit) = options::str_opt(options_dict, "xmp_toolkit")? {
        parsed.xmp_toolkit = Some(toolkit);
    }
    if let Some(remove) = options::bool_opt(options_dict, "remove_gain_maps")? {
        parsed.remove_gain_maps = remove;
    }
    if let Some(wrap) = options::bool_opt(options_dict, "wrap_jxl_codestream")? {
        parsed.wrap_jxl_codestream = wrap;
    }
    if let Some(minutes) = i16_opt(options_dict, "iptc_time_offset_minutes")? {
        if !(-1439..=1439).contains(&minutes) {
            return Err(PyValueError::new_err(
                "option 'iptc_time_offset_minutes' must be in -1439..=1439",
            ));
        }
        parsed.iptc_time_offset_minutes = Some(minutes);
    }
    Ok(parsed)
}

/// Parses a `SidecarFormat` string or StrEnum.
pub(crate) fn parse_sidecar_format(value: &str) -> PyResult<SidecarFormat> {
    options::choice(value, "format", SIDECAR_FORMAT_CHOICES)
}
