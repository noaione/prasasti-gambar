//! prasasti-gambar native module: metadata reading and writing.
//!
//! The Python-facing API lives in the prasasti_gambar package; this module only
//! validates arguments and hands the work to the Rust crate with the GIL
//! released.

mod buffer;
mod errors;
mod metadata;
mod options;

use pyo3::prelude::*;
use pyo3::types::PyDict;

/// Library version and build information.
fn build_info(py: Python<'_>) -> PyResult<Py<PyDict>> {
    let dictionary = PyDict::new(py);
    dictionary.set_item("prasasti_gambar", env!("CARGO_PKG_VERSION"))?;
    dictionary.set_item("python", Python::version_str())?;
    Ok(dictionary.unbind())
}

#[pymodule]
fn _prasasti_gambar(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add("__version__", env!("CARGO_PKG_VERSION"))?;
    module.add("__build_info__", build_info(module.py())?)?;
    metadata::register(module)?;
    errors::register(module)?;
    Ok(())
}
