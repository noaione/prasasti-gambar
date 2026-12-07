//! Strict parsing helpers for the option dictionaries the Python facade sends.

use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::PyDict;

/// Rejects option names the encoder does not know.
pub(crate) fn check_unknown(
    options: &Bound<'_, PyDict>,
    allowed: &[&str],
    what: &str,
) -> PyResult<()> {
    for (key, _) in options.iter() {
        let name = key
            .extract::<String>()
            .map_err(|_| PyTypeError::new_err(format!("{what} option names must be strings")))?;
        if !allowed.contains(&name.as_str()) {
            return Err(PyTypeError::new_err(format!(
                "unknown {what} option '{name}'"
            )));
        }
    }
    Ok(())
}

/// Fetches one option, treating a missing key and None identically.
pub(crate) fn get<'py>(
    options: &Bound<'py, PyDict>,
    key: &str,
) -> PyResult<Option<Bound<'py, PyAny>>> {
    match options.get_item(key)? {
        Some(value) if !value.is_none() => Ok(Some(value)),
        _ => Ok(None),
    }
}

fn type_error(key: &str, expected: &str) -> PyErr {
    PyTypeError::new_err(format!("option '{key}' must be {expected}"))
}

/// Parses an optional boolean option.
pub(crate) fn bool_opt(options: &Bound<'_, PyDict>, key: &str) -> PyResult<Option<bool>> {
    match get(options, key)? {
        None => Ok(None),
        Some(value) => value
            .extract::<bool>()
            .map(Some)
            .map_err(|_| type_error(key, "a bool")),
    }
}

/// Parses an optional string option (Python str subclasses such as StrEnum
/// work as-is).
pub(crate) fn str_opt(options: &Bound<'_, PyDict>, key: &str) -> PyResult<Option<String>> {
    match get(options, key)? {
        None => Ok(None),
        Some(value) => value
            .extract::<String>()
            .map(Some)
            .map_err(|_| type_error(key, "a string")),
    }
}

/// Normalizes an enum-like string: trimmed, lowercased, dashes and spaces
/// become underscores.
pub(crate) fn normalize(value: &str) -> String {
    value.trim().to_ascii_lowercase().replace(['-', ' '], "_")
}

/// Resolves a normalized string against a table of accepted values.
pub(crate) fn choice<T: Copy>(value: &str, key: &str, choices: &[(&str, T)]) -> PyResult<T> {
    let normalized = normalize(value);
    if let Some((_, parsed)) = choices.iter().find(|(name, _)| *name == normalized) {
        return Ok(*parsed);
    }
    let names = choices
        .iter()
        .map(|(name, _)| *name)
        .collect::<Vec<_>>()
        .join(", ");
    Err(PyValueError::new_err(format!(
        "invalid value '{value}' for option '{key}'; expected one of: {names}"
    )))
}

/// Parses an optional enum-like string using a value table.
pub(crate) fn str_choice_opt<T: Copy>(
    options: &Bound<'_, PyDict>,
    key: &str,
    choices: &[(&str, T)],
) -> PyResult<Option<T>> {
    match str_opt(options, key)? {
        None => Ok(None),
        Some(value) => choice(&value, key, choices).map(Some),
    }
}
