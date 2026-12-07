//! Buffer-protocol plumbing: validate byte buffers and lend them to the
//! reader with the GIL released.

use pyo3::buffer::PyBuffer;
use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::PyBytes;

/// Copies any bytes-like object (including memoryview and bytearray).
pub(crate) fn bytes_of(object: &Bound<'_, PyAny>, what: &str) -> PyResult<Vec<u8>> {
    if let Ok(bytes) = object.cast::<PyBytes>() {
        return Ok(bytes.as_bytes().to_vec());
    }
    let buffer = PyBuffer::<u8>::get(object).map_err(|_| {
        PyTypeError::new_err(format!(
            "{what} must be bytes-like (bytes, bytearray or memoryview)"
        ))
    })?;
    if !buffer.is_c_contiguous() {
        return Err(PyValueError::new_err(format!(
            "{what} must be C-contiguous"
        )));
    }
    buffer.to_vec(object.py())
}

/// Borrows any contiguous 8-bit buffer and runs `f` with the GIL released.
/// Read-only buffers are read in place; writable buffers are copied once.
pub(crate) fn with_bytes<R>(
    py: Python<'_>,
    object: &Bound<'_, PyAny>,
    what: &str,
    f: impl FnOnce(&[u8]) -> R + Send,
) -> PyResult<R>
where
    R: Send,
{
    let buffer = PyBuffer::<u8>::get(object).map_err(|_| {
        PyTypeError::new_err(format!(
            "{what} must be bytes-like (bytes, bytearray or memoryview)"
        ))
    })?;
    if !buffer.is_c_contiguous() {
        return Err(PyValueError::new_err(format!(
            "{what} must be C-contiguous"
        )));
    }
    if buffer.readonly() {
        let pointer = buffer
            .as_slice_ptr()
            .ok_or_else(|| PyValueError::new_err(format!("{what} must be C-contiguous")))?;
        // SAFETY: a read-only buffer cannot be resized or written while it is
        // exported, so the slice stays valid without the GIL.
        let data: &[u8] = unsafe { pointer.as_ref() };
        Ok(py.detach(|| f(data)))
    } else {
        let owned: Vec<u8> = buffer.to_vec(py)?;
        Ok(py.detach(|| f(&owned)))
    }
}
