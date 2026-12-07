//! Python exception types raised by prasasti-gambar.

use pyo3::create_exception;
use pyo3::exceptions::PyException;
use pyo3::prelude::*;

create_exception!(
    prasasti_gambar,
    MetadataError,
    PyException,
    "Base class for every metadata failure raised by prasasti-gambar."
);
create_exception!(
    prasasti_gambar,
    UnsupportedFormatError,
    MetadataError,
    "Raised when a file or stream format is not supported by prasasti-gambar."
);
create_exception!(
    prasasti_gambar,
    InvalidMetadataError,
    MetadataError,
    "Raised when a container, JPEG, or EXIF structure is malformed."
);
create_exception!(
    prasasti_gambar,
    UnsupportedTagError,
    MetadataError,
    "Raised when a metadata edit targets an unsupported tag or group."
);
create_exception!(
    prasasti_gambar,
    InvalidTagValueError,
    MetadataError,
    "Raised when a metadata tag edit value is invalid."
);
create_exception!(
    prasasti_gambar,
    MetadataLimitError,
    MetadataError,
    "Raised when metadata exceeds configured size or format limits."
);
create_exception!(
    prasasti_gambar,
    UnsafeRewriteError,
    MetadataError,
    "Raised when rewriting a file could corrupt offsets or unsupported payloads."
);

/// Converts a prasasti-gambar error into the matching Python exception.
pub(crate) fn metadata(py: Python<'_>, error: prasasti_gambar::Error) -> PyErr {
    let message = error.to_string();
    match error {
        prasasti_gambar::Error::Io(io_error) => PyErr::from(io_error),
        prasasti_gambar::Error::UnsupportedFormat => {
            PyErr::new::<UnsupportedFormatError, _>(message)
        }
        prasasti_gambar::Error::InvalidContainer(_)
        | prasasti_gambar::Error::InvalidJpeg(_)
        | prasasti_gambar::Error::InvalidExif(_) => PyErr::new::<InvalidMetadataError, _>(message),
        prasasti_gambar::Error::UnsupportedTag(tag) => {
            let err = PyErr::new::<UnsupportedTagError, _>(message);
            let _ = err.value(py).setattr("tag", tag.to_string());
            err
        }
        prasasti_gambar::Error::InvalidValue { tag, reason } => {
            let err = PyErr::new::<InvalidTagValueError, _>(message);
            let value = err.value(py);
            let _ = value.setattr("tag", tag.to_string());
            let _ = value.setattr("reason", reason);
            err
        }
        prasasti_gambar::Error::LimitExceeded(_) | prasasti_gambar::Error::ExifTooLarge => {
            PyErr::new::<MetadataLimitError, _>(message)
        }
        prasasti_gambar::Error::UnsafeRewrite(_) => PyErr::new::<UnsafeRewriteError, _>(message),
        _ => PyErr::new::<MetadataError, _>(message),
    }
}

/// Registers the exception types on the native module.
pub(crate) fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = module.py();
    module.add("MetadataError", py.get_type::<MetadataError>())?;
    module.add(
        "UnsupportedFormatError",
        py.get_type::<UnsupportedFormatError>(),
    )?;
    module.add(
        "InvalidMetadataError",
        py.get_type::<InvalidMetadataError>(),
    )?;
    module.add("UnsupportedTagError", py.get_type::<UnsupportedTagError>())?;
    module.add(
        "InvalidTagValueError",
        py.get_type::<InvalidTagValueError>(),
    )?;
    module.add("MetadataLimitError", py.get_type::<MetadataLimitError>())?;
    module.add("UnsafeRewriteError", py.get_type::<UnsafeRewriteError>())?;
    Ok(())
}
