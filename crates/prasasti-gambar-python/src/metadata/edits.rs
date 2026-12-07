//! Edit builders and Python-to-EditPlan parsing.

use prasasti_gambar::{Edit, EditPlan};
use pyo3::exceptions::PyTypeError;
use pyo3::prelude::*;
use pyo3::types::{PyAny, PyDict, PyIterator, PyString, PyTuple};

use super::types::{PyTag, PyTagSelector, parse_keep_selector, parse_selector, py_to_value};

/// A single metadata edit operation.
#[pyclass(
    frozen,
    from_py_object,
    module = "prasasti_gambar._prasasti_gambar",
    name = "Edit"
)]
#[derive(Clone)]
pub(crate) struct PyEdit {
    pub(crate) inner: Edit,
}

#[pymethods]
impl PyEdit {
    #[staticmethod]
    fn set(tag: &Bound<'_, PyAny>, value: &Bound<'_, PyAny>) -> PyResult<Self> {
        if value.is_none() {
            return Err(PyTypeError::new_err(
                "Edit.set value must not be None; use Edit.remove(tag)",
            ));
        }
        let selector = parse_selector(tag)?;
        Ok(Self {
            inner: Edit::set(selector, py_to_value(value)?),
        })
    }

    #[staticmethod]
    fn remove(tag: &Bound<'_, PyAny>) -> PyResult<Self> {
        let selector = parse_selector(tag)?;
        Ok(Self {
            inner: Edit::remove(selector),
        })
    }

    #[staticmethod]
    fn add_items(tag: &Bound<'_, PyAny>, value: &Bound<'_, PyAny>) -> PyResult<Self> {
        if value.is_none() {
            return Err(PyTypeError::new_err(
                "Edit.add_items value must not be None",
            ));
        }
        let selector = parse_selector(tag)?;
        Ok(Self {
            inner: Edit::add_items(selector, py_to_value(value)?),
        })
    }

    #[staticmethod]
    fn remove_items(tag: &Bound<'_, PyAny>, value: &Bound<'_, PyAny>) -> PyResult<Self> {
        if value.is_none() {
            return Err(PyTypeError::new_err(
                "Edit.remove_items value must not be None",
            ));
        }
        let selector = parse_selector(tag)?;
        Ok(Self {
            inner: Edit::remove_items(selector, py_to_value(value)?),
        })
    }

    #[staticmethod]
    fn clear_exif() -> Self {
        Self {
            inner: Edit::ClearExif,
        }
    }

    #[staticmethod]
    fn clear_all() -> Self {
        Self {
            inner: Edit::clear_all(),
        }
    }

    #[staticmethod]
    fn clear_except(keep: &Bound<'_, PyAny>) -> PyResult<Self> {
        Ok(Self {
            inner: Edit::clear_except(parse_keep_selectors(keep)?),
        })
    }

    #[staticmethod]
    fn copy(tag: &PyTag, target: &Bound<'_, PyAny>) -> PyResult<Self> {
        let selector = parse_selector(target)?;
        Ok(Self {
            inner: Edit::copy(tag.tag(), selector),
        })
    }

    fn __repr__(&self) -> String {
        match &self.inner {
            Edit::Set(selector, value) => format!("Edit.set({selector:?}, {value:?})"),
            Edit::Remove(selector) => format!("Edit.remove({selector:?})"),
            Edit::AddItems(selector, value) => format!("Edit.add_items({selector:?}, {value:?})"),
            Edit::RemoveItems(selector, value) => {
                format!("Edit.remove_items({selector:?}, {value:?})")
            }
            Edit::ClearExif => "Edit.clear_exif()".to_owned(),
            Edit::ClearAll => "Edit.clear_all()".to_owned(),
            Edit::ClearExcept(selectors) => {
                let names: Vec<String> = selectors.iter().map(ToString::to_string).collect();
                format!("Edit.clear_except({names:?})")
            }
            _ => "Edit(...)".to_owned(),
        }
    }
}

/// Ordered collection of metadata edits.
#[pyclass(
    from_py_object,
    module = "prasasti_gambar._prasasti_gambar",
    name = "EditPlan"
)]
#[derive(Clone, Default)]
pub(crate) struct PyEditPlan {
    pub(crate) edits: Vec<Edit>,
}

#[pymethods]
impl PyEditPlan {
    #[new]
    #[pyo3(signature = (edits=None))]
    fn new(edits: Option<&Bound<'_, PyAny>>) -> PyResult<Self> {
        match edits {
            None => Ok(Self::default()),
            Some(items) => Ok(Self {
                edits: parse_edit_vec(items)?,
            }),
        }
    }

    fn push(&mut self, edit: &Bound<'_, PyAny>) -> PyResult<()> {
        push_item(&mut self.edits, edit)
    }

    fn __len__(&self) -> usize {
        self.edits.len()
    }

    fn __repr__(&self) -> String {
        format!("EditPlan(edits={})", self.edits.len())
    }
}

fn push_pair(
    out: &mut Vec<Edit>,
    key: &Bound<'_, PyAny>,
    value: &Bound<'_, PyAny>,
) -> PyResult<()> {
    let selector = parse_selector(key)?;
    if value.is_none() {
        out.push(Edit::remove(selector));
    } else {
        out.push(Edit::set(selector, py_to_value(value)?));
    }
    Ok(())
}

fn push_item(out: &mut Vec<Edit>, item: &Bound<'_, PyAny>) -> PyResult<()> {
    if let Ok(edit) = item.cast::<PyEdit>() {
        out.push(edit.get().inner.clone());
        return Ok(());
    }
    if let Ok(tuple) = item.cast::<PyTuple>() {
        if tuple.len() != 2 {
            return Err(PyTypeError::new_err(
                "tuple edits must be (tag, value) pairs",
            ));
        }
        return push_pair(out, &tuple.get_item(0)?, &tuple.get_item(1)?);
    }
    if let Ok(list) = item.extract::<(Bound<'_, PyAny>, Bound<'_, PyAny>)>() {
        // Avoid accidentally unpacking a 2-char string or TagSelector
        if !item.is_instance_of::<PyString>() && !item.is_instance_of::<PyTagSelector>() {
            return push_pair(out, &list.0, &list.1);
        }
    }
    Err(PyTypeError::new_err(
        "each edit must be an Edit or a (tag, value) pair",
    ))
}

fn parse_edit_vec(object: &Bound<'_, PyAny>) -> PyResult<Vec<Edit>> {
    if let Ok(plan) = object.cast::<PyEditPlan>() {
        return Ok(plan.borrow().edits.clone());
    }
    if let Ok(edit) = object.cast::<PyEdit>() {
        return Ok(vec![edit.get().inner.clone()]);
    }
    if let Ok(dict) = object.cast::<PyDict>() {
        let mut out = Vec::with_capacity(dict.len());
        for (key, value) in dict.iter() {
            push_pair(&mut out, &key, &value)?;
        }
        return Ok(out);
    }
    if object.is_instance_of::<PyString>()
        || object.cast::<pyo3::types::PyBytes>().is_ok()
        || object.cast::<pyo3::types::PyByteArray>().is_ok()
    {
        return Err(PyTypeError::new_err(
            "edits must be an EditPlan, Edit, mapping, or sequence of edits",
        ));
    }
    // Support general collections.abc.Mapping objects via .items()
    if let Ok(mapping) = object.getattr("items")
        && mapping.is_callable()
    {
        let items = mapping.call0()?;
        let iter = PyIterator::from_object(&items)?;
        let mut out = Vec::new();
        for pair in iter {
            let pair = pair?;
            push_item(&mut out, &pair)?;
        }
        return Ok(out);
    }
    let iter = PyIterator::from_object(object).map_err(|_| {
        PyTypeError::new_err("edits must be an EditPlan, Edit, mapping, or sequence of edits")
    })?;
    let mut out = Vec::new();
    for item in iter {
        push_item(&mut out, &item?)?;
    }
    Ok(out)
}

/// Converts Python edits into a `prasasti_gambar::EditPlan`.
pub(crate) fn parse_edits(object: &Bound<'_, PyAny>) -> PyResult<EditPlan> {
    Ok(EditPlan::from_iter(parse_edit_vec(object)?))
}

/// Parses either a single keep selector/group or an iterable of them.
pub(crate) fn parse_keep_selectors(
    object: &Bound<'_, PyAny>,
) -> PyResult<Vec<prasasti_gambar::TagSelector>> {
    if object.is_none() {
        return Ok(Vec::new());
    }
    if object.is_instance_of::<PyString>() || object.cast::<PyTagSelector>().is_ok() {
        return Ok(vec![parse_keep_selector(object)?]);
    }
    if object.cast::<pyo3::types::PyBytes>().is_ok()
        || object.cast::<pyo3::types::PyByteArray>().is_ok()
    {
        return Err(PyTypeError::new_err(
            "keep selectors must be strings, MetadataGroup, TagSelector, or an iterable of them",
        ));
    }
    let iter = PyIterator::from_object(object).map_err(|_| {
        PyTypeError::new_err(
            "keep selectors must be strings, MetadataGroup, TagSelector, or an iterable of them",
        )
    })?;
    let mut out = Vec::new();
    for item in iter {
        out.push(parse_keep_selector(&item?)?);
    }
    Ok(out)
}
