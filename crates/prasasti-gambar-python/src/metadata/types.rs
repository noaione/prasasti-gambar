//! Python value types wrapping prasasti-gambar's metadata model.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use prasasti_gambar::{
    Diagnostic, Group, Metadata, Rational, Tag, TagId, TagSelector, Value, WriteReport,
};
use pyo3::IntoPyObjectExt;
use pyo3::exceptions::{PyKeyError, PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyBool, PyBytes, PyDict, PyList, PyTuple};

use crate::errors;

const GROUPS: &[(&str, Group)] = &[
    ("file", Group::File),
    ("system", Group::System),
    ("jfif", Group::Jfif),
    ("jfxx", Group::Jfxx),
    ("ifd0", Group::Ifd0),
    ("geotiff", Group::GeoTiff),
    ("ifd1", Group::Ifd1),
    ("subifd", Group::SubIfd),
    ("exififd", Group::ExifIfd),
    ("gps", Group::Gps),
    ("interopifd", Group::InteropIfd),
    ("iptc", Group::Iptc),
    ("photoshop", Group::Photoshop),
    ("icc_profile", Group::IccProfile),
    ("icc-header", Group::IccHeader),
    ("icc-view", Group::IccView),
    ("icc-meas", Group::IccMeas),
    ("icc-chrm", Group::IccChrm),
    ("icc-cicp", Group::IccCicp),
    ("icc-clrt", Group::IccClrt),
    ("icc-meta", Group::IccMeta),
    ("xmp", Group::Xmp),
    ("xml", Group::Xml),
    ("mpf", Group::Mpf),
    ("riff", Group::Riff),
    ("png", Group::Png),
    ("mng", Group::Mng),
    ("radiance", Group::Radiance),
    ("openexr", Group::OpenExr),
    ("dicom", Group::Dicom),
    ("fits", Group::Fits),
    ("itc", Group::Itc),
    ("json", Group::Json),
    ("gimp", Group::Gimp),
    ("miff", Group::Miff),
    ("psp", Group::Psp),
    ("photocd", Group::PhotoCd),
    ("flashpix", Group::FlashPix),
    ("sony", Group::Sony),
    ("makernotes", Group::MakerNotes),
    ("exiftool", Group::ExifTool),
    ("svg", Group::Svg),
    ("jumbf", Group::Jumbf),
    ("seal", Group::Seal),
    ("gif", Group::Gif),
    ("jpeg2000", Group::Jpeg2000),
    ("quicktime", Group::QuickTime),
    ("mini", Group::Mini),
    ("trailer", Group::Trailer),
    ("afcp", Group::Afcp),
    ("printim", Group::PrintIm),
    ("fotostation", Group::FotoStation),
    ("photomechanic", Group::PhotoMechanic),
    ("vivo", Group::Vivo),
    ("samsung", Group::Samsung),
    ("panasonicraw", Group::PanasonicRaw),
    ("raf", Group::Raf),
    ("flir", Group::Flir),
    ("leaf", Group::Leaf),
    ("lytro", Group::Lytro),
    ("sigmaraw", Group::SigmaRaw),
    ("avi1", Group::Avi1),
    ("ocad", Group::Ocad),
    ("app2", Group::App2),
    ("jps", Group::Jps),
    ("scalado", Group::Scalado),
    ("nitf", Group::Nitf),
    ("spiff", Group::Spiff),
    ("arot", Group::Arot),
    ("jpeg-hdr", Group::JpegHdr),
    ("ducky", Group::Ducky),
    ("pictureinfo", Group::PictureInfo),
    ("adobecm", Group::AdobeCm),
    ("adobe", Group::Adobe),
    ("graphconv", Group::GraphConv),
    ("stim", Group::Stim),
    ("mie", Group::Mie),
    ("postscript", Group::PostScript),
    ("pdf", Group::Pdf),
    ("pdf-update", Group::PdfUpdate),
    ("composite", Group::Composite),
];

/// Parses a metadata group name case-insensitively (allowing `-` or `_`).
pub(crate) fn group_from_str(name: &str) -> PyResult<Group> {
    let trimmed = name.trim();
    let lower = trimmed.to_ascii_lowercase();
    let dashed = lower.replace('_', "-");
    if let Some((_, group)) = GROUPS
        .iter()
        .find(|(candidate, _)| *candidate == lower || *candidate == dashed)
    {
        return Ok(*group);
    }
    if lower == "exif" {
        return Err(PyValueError::new_err(
            "unknown metadata group 'EXIF'; use an IFD group such as 'IFD0', 'ExifIFD', \
             'GPS', 'InteropIFD', or 'IFD1'",
        ));
    }
    Err(PyValueError::new_err(format!(
        "unknown metadata group {name:?}"
    )))
}

/// Converts a prasasti-gambar `Value` into the matching Python object.
pub(crate) fn value_to_py<'py>(py: Python<'py>, value: &Value) -> PyResult<Bound<'py, PyAny>> {
    match value {
        Value::Text(text) => text.into_bound_py_any(py),
        Value::Unsigned(number) => number.into_bound_py_any(py),
        Value::Signed(number) => number.into_bound_py_any(py),
        Value::Rational(rational) => PyRational { inner: *rational }.into_bound_py_any(py),
        Value::Float(number) => number.into_bound_py_any(py),
        Value::Bytes(bytes) => Ok(PyBytes::new(py, bytes).into_any()),
        Value::List(items) => {
            let converted: Vec<Bound<'py, PyAny>> = items
                .iter()
                .map(|item| value_to_py(py, item))
                .collect::<PyResult<_>>()?;
            Ok(PyList::new(py, converted)?.into_any())
        }
        Value::Struct(fields) => {
            let dict = PyDict::new(py);
            for (name, field_value) in fields {
                dict.set_item(name, value_to_py(py, field_value)?)?;
            }
            Ok(dict.into_any())
        }
        _ => value.to_string().into_bound_py_any(py),
    }
}

/// Converts a Python value into a prasasti-gambar `Value`.
pub(crate) fn py_to_value(object: &Bound<'_, PyAny>) -> PyResult<Value> {
    if object.is_instance_of::<PyBool>() {
        return Err(PyTypeError::new_err(
            "metadata tag values must be str, int, float, bytes, Rational, list/tuple, or dict \
             (use 0/1 or 'True'/'False' instead of bool)",
        ));
    }
    if let Ok(rational) = object.cast::<PyRational>() {
        return Ok(Value::Rational(rational.get().inner));
    }
    if let Ok(text) = object.extract::<String>() {
        return Ok(Value::Text(text));
    }
    if let Ok(bytes) = object.cast::<PyBytes>() {
        return Ok(Value::Bytes(bytes.as_bytes().to_vec()));
    }
    if let Ok(unsigned) = object.extract::<u64>() {
        return Ok(Value::Unsigned(unsigned));
    }
    if let Ok(signed) = object.extract::<i64>() {
        return Ok(Value::Signed(signed));
    }
    if let Ok(float) = object.extract::<f64>() {
        return Ok(Value::Float(float));
    }
    if let Ok(dict) = object.cast::<PyDict>() {
        let mut fields = Vec::with_capacity(dict.len());
        for (key, value) in dict.iter() {
            let name = key
                .extract::<String>()
                .map_err(|_| PyTypeError::new_err("struct field names must be strings"))?;
            fields.push((name, py_to_value(&value)?));
        }
        return Ok(Value::Struct(fields));
    }
    if let Ok(list) = object.cast::<PyList>() {
        let mut items = Vec::with_capacity(list.len());
        for item in list.iter() {
            items.push(py_to_value(&item)?);
        }
        return Ok(Value::List(items));
    }
    if let Ok(tuple) = object.cast::<PyTuple>() {
        let mut items = Vec::with_capacity(tuple.len());
        for item in tuple.iter() {
            items.push(py_to_value(&item)?);
        }
        return Ok(Value::List(items));
    }
    if let Ok(bytes) = crate::buffer::bytes_of(object, "metadata value") {
        return Ok(Value::Bytes(bytes));
    }
    Err(PyTypeError::new_err(
        "unsupported metadata tag value; expected str, int, float, bytes, Rational, list, or dict",
    ))
}

/// Parses a `TagSelector` or selector string (`"Name"` or `"Group:Name"`).
pub(crate) fn parse_selector(object: &Bound<'_, PyAny>) -> PyResult<TagSelector> {
    if let Ok(selector) = object.cast::<PyTagSelector>() {
        return Ok(selector.get().inner.clone());
    }
    if let Ok(text) = object.extract::<String>() {
        return selector_from_str(&text);
    }
    Err(PyTypeError::new_err(
        "tag selector must be a str or TagSelector",
    ))
}

pub(crate) fn parse_keep_selector(object: &Bound<'_, PyAny>) -> PyResult<TagSelector> {
    if let Ok(selector) = object.cast::<PyTagSelector>() {
        return Ok(selector.get().inner.clone());
    }
    if object
        .get_type()
        .name()
        .is_ok_and(|name| name == "MetadataGroup")
        && let Ok(text) = object.extract::<String>()
    {
        let group = group_from_str(&text)?;
        return Ok(TagSelector::qualified(group, "All"));
    }
    parse_selector(object)
}

pub(crate) fn selector_from_str(text: &str) -> PyResult<TagSelector> {
    if text.is_empty() {
        return Err(PyValueError::new_err("tag name must not be empty"));
    }
    if let Some((group_name, name)) = text.split_once(':') {
        if name.is_empty() {
            return Err(PyValueError::new_err(format!(
                "tag name in selector {text:?} must not be empty"
            )));
        }
        let group = group_from_str(group_name)?;
        return Ok(TagSelector::qualified(group, name));
    }
    Ok(TagSelector::named(text))
}

fn parse_tag_id(object: &Bound<'_, PyAny>) -> PyResult<TagId> {
    if let Ok((record, dataset)) = object.extract::<(u8, u8)>() {
        return Ok(TagId::Iptc(record, dataset));
    }
    if !object.is_instance_of::<PyBool>()
        && let Ok(id) = object.extract::<u16>()
    {
        return Ok(TagId::Tiff(id));
    }
    Err(PyTypeError::new_err(
        "tag id must be an int (TIFF/EXIF tag id) or a (record, dataset) tuple (IPTC)",
    ))
}

/// Exact integer ratio used for EXIF rational values.
#[pyclass(
    frozen,
    from_py_object,
    module = "prasasti_gambar._prasasti_gambar",
    name = "Rational"
)]
#[derive(Clone, Copy)]
pub(crate) struct PyRational {
    pub(crate) inner: Rational,
}

#[pymethods]
impl PyRational {
    #[new]
    fn new(numerator: i64, denominator: i64) -> Self {
        Self {
            inner: Rational::new(numerator, denominator),
        }
    }

    #[getter]
    fn numerator(&self) -> i64 {
        self.inner.numerator
    }

    #[getter]
    fn denominator(&self) -> i64 {
        self.inner.denominator
    }

    fn as_float(&self) -> f64 {
        self.inner.as_f64()
    }

    fn __float__(&self) -> f64 {
        self.inner.as_f64()
    }

    fn __repr__(&self) -> String {
        format!(
            "Rational({}, {})",
            self.inner.numerator, self.inner.denominator
        )
    }

    fn __str__(&self) -> String {
        format!("{}/{}", self.inner.numerator, self.inner.denominator)
    }

    fn __eq__(&self, other: &Bound<'_, PyAny>) -> bool {
        other
            .cast::<PyRational>()
            .is_ok_and(|rhs| self.inner == rhs.get().inner)
    }

    fn __hash__(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        self.inner.numerator.hash(&mut hasher);
        self.inner.denominator.hash(&mut hasher);
        hasher.finish()
    }
}

/// Selects tags by name and optional group.
#[pyclass(
    frozen,
    from_py_object,
    module = "prasasti_gambar._prasasti_gambar",
    name = "TagSelector"
)]
#[derive(Clone)]
pub(crate) struct PyTagSelector {
    pub(crate) inner: TagSelector,
    group: Option<Group>,
    name: String,
}

impl PyTagSelector {
    fn from_parts(
        group: Option<Group>,
        name: String,
        location: Option<String>,
        document_path: Option<Vec<usize>>,
    ) -> Self {
        let mut inner = match group {
            Some(group) => TagSelector::qualified(group, name.clone()),
            None => TagSelector::named(name.clone()),
        };
        if let Some(location) = location {
            inner = inner.in_location(location);
        }
        if let Some(document) = document_path {
            inner = inner.in_document(document);
        }
        Self { inner, group, name }
    }
}

#[pymethods]
impl PyTagSelector {
    #[new]
    #[pyo3(signature = (name, group=None, *, location=None, document_path=None))]
    fn new(
        name: String,
        group: Option<&str>,
        location: Option<String>,
        document_path: Option<Vec<usize>>,
    ) -> PyResult<Self> {
        if name.is_empty() {
            return Err(PyValueError::new_err("tag name must not be empty"));
        }
        if let Some(loc) = &location
            && loc.is_empty()
        {
            return Err(PyValueError::new_err("location must not be empty"));
        }
        let parsed_group = match group {
            Some(group_name) => Some(group_from_str(group_name)?),
            None => None,
        };
        Ok(Self::from_parts(
            parsed_group,
            name,
            location,
            document_path,
        ))
    }

    #[staticmethod]
    fn named(name: String) -> PyResult<Self> {
        Self::new(name, None, None, None)
    }

    #[staticmethod]
    fn qualified(group: &str, name: String) -> PyResult<Self> {
        Self::new(name, Some(group), None, None)
    }

    #[staticmethod]
    fn parse(text: &str) -> PyResult<Self> {
        if text.is_empty() {
            return Err(PyValueError::new_err("tag name must not be empty"));
        }
        if let Some((group_name, name)) = text.split_once(':') {
            return Self::new(name.to_owned(), Some(group_name), None, None);
        }
        Self::new(text.to_owned(), None, None, None)
    }

    #[getter]
    fn name(&self) -> &str {
        &self.name
    }

    #[getter]
    fn group(&self) -> Option<&'static str> {
        self.group.map(Group::name)
    }

    #[getter]
    fn location(&self) -> Option<&str> {
        self.inner.location()
    }

    #[getter]
    fn document_path(&self) -> Option<Vec<usize>> {
        self.inner.document_path().map(<[usize]>::to_vec)
    }

    fn __repr__(&self) -> String {
        match (
            self.group,
            self.inner.location(),
            self.inner.document_path(),
        ) {
            (Some(group), None, None) => {
                format!("TagSelector({:?}, group={:?})", self.name, group.name())
            }
            (None, None, None) => format!("TagSelector({:?})", self.name),
            (group, location, doc) => {
                let mut parts = vec![format!("{:?}", self.name)];
                if let Some(group) = group {
                    parts.push(format!("group={:?}", group.name()));
                }
                if let Some(location) = location {
                    parts.push(format!("location={location:?}"));
                }
                if let Some(doc) = doc {
                    parts.push(format!("document_path={doc:?}"));
                }
                format!("TagSelector({})", parts.join(", "))
            }
        }
    }

    fn __str__(&self) -> String {
        self.inner.to_string()
    }

    fn __eq__(&self, other: &Bound<'_, PyAny>) -> bool {
        other
            .cast::<PyTagSelector>()
            .is_ok_and(|rhs| self.inner == rhs.get().inner)
    }

    fn __hash__(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        self.group.map(Group::name).hash(&mut hasher);
        self.name.to_ascii_lowercase().hash(&mut hasher);
        self.inner
            .location()
            .map(str::to_ascii_lowercase)
            .hash(&mut hasher);
        self.inner.document_path().hash(&mut hasher);
        hasher.finish()
    }
}

/// Recoverable metadata diagnostic or warning emitted while reading.
#[pyclass(
    frozen,
    module = "prasasti_gambar._prasasti_gambar",
    name = "Diagnostic"
)]
pub(crate) struct PyDiagnostic {
    pub(crate) inner: Diagnostic,
}

#[pymethods]
impl PyDiagnostic {
    #[getter]
    fn offset(&self) -> u64 {
        self.inner.offset
    }

    #[getter]
    fn message(&self) -> &str {
        &self.inner.message
    }

    #[getter]
    fn location(&self) -> Option<&str> {
        self.inner.location.as_deref()
    }

    fn __repr__(&self) -> String {
        match &self.inner.location {
            Some(location) => format!(
                "Diagnostic(offset={}, message={:?}, location={:?})",
                self.inner.offset, self.inner.message, location
            ),
            None => format!(
                "Diagnostic(offset={}, message={:?})",
                self.inner.offset, self.inner.message
            ),
        }
    }

    fn __str__(&self) -> &str {
        &self.inner.message
    }

    fn __eq__(&self, other: &Bound<'_, PyAny>) -> bool {
        other
            .cast::<PyDiagnostic>()
            .is_ok_and(|rhs| self.inner == rhs.get().inner)
    }
}

/// One decoded metadata tag occurrence.
#[pyclass(frozen, module = "prasasti_gambar._prasasti_gambar", name = "Tag")]
pub(crate) struct PyTag {
    pub(crate) meta: Arc<Metadata>,
    pub(crate) index: usize,
}

impl PyTag {
    pub(crate) fn tag(&self) -> &Tag {
        &self.meta.tags()[self.index]
    }
}

#[pymethods]
impl PyTag {
    #[getter]
    fn name(&self) -> &str {
        self.tag().name()
    }

    #[getter]
    fn group(&self) -> &'static str {
        self.tag().group().name()
    }

    #[getter]
    fn family(&self) -> &str {
        self.tag().family()
    }

    #[getter]
    fn priority(&self) -> i16 {
        self.tag().priority()
    }

    #[getter]
    fn location(&self) -> &str {
        self.tag().location()
    }

    #[getter]
    fn document_number(&self) -> Option<usize> {
        self.tag().document_number()
    }

    #[getter]
    fn document_path(&self) -> Vec<usize> {
        self.tag().document_path().to_vec()
    }

    #[getter]
    fn id_kind(&self) -> &'static str {
        match self.tag().id() {
            TagId::Tiff(_) => "tiff",
            TagId::Iptc(_, _) => "iptc",
            TagId::Photoshop(_) => "photoshop",
            TagId::Named => "named",
            _ => "named",
        }
    }

    #[getter]
    fn id<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        match self.tag().id() {
            TagId::Tiff(id) | TagId::Photoshop(id) => id.into_bound_py_any(py),
            TagId::Iptc(record, dataset) => (*record, *dataset).into_bound_py_any(py),
            TagId::Named => Ok(py.None().into_bound(py)),
            _ => Ok(py.None().into_bound(py)),
        }
    }

    #[getter]
    fn raw_value<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        value_to_py(py, self.tag().raw_value())
    }

    #[getter]
    fn value<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        value_to_py(py, self.tag().value())
    }

    #[getter]
    fn printed_value<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        value_to_py(py, &self.tag().printed_value())
    }

    #[getter]
    fn display_value(&self) -> String {
        self.tag().display_value()
    }

    #[getter]
    fn is_list(&self) -> bool {
        self.tag().is_list()
    }

    #[getter]
    fn stored_bytes<'py>(&self, py: Python<'py>) -> Option<Bound<'py, PyBytes>> {
        self.tag()
            .stored_bytes()
            .map(|bytes| PyBytes::new(py, bytes))
    }

    fn binary_value<'py>(&self, py: Python<'py>) -> PyResult<Option<Bound<'py, PyBytes>>> {
        match self.tag().binary_value() {
            Ok(Some(bytes)) => Ok(Some(PyBytes::new(py, bytes))),
            Ok(None) => Ok(None),
            Err(error) => Err(errors::metadata(py, error)),
        }
    }

    fn __repr__(&self) -> String {
        let tag = self.tag();
        format!(
            "Tag({}:{}={:?})",
            tag.location(),
            tag.name(),
            tag.display_value()
        )
    }

    fn __str__(&self) -> String {
        self.tag().display_value()
    }

    fn __eq__(&self, other: &Bound<'_, PyAny>) -> bool {
        other
            .cast::<PyTag>()
            .is_ok_and(|rhs| self.tag() == rhs.get().tag())
    }
}

#[pyclass(module = "prasasti_gambar._prasasti_gambar", name = "_TagIterator")]
pub(crate) struct PyTagIter {
    meta: Arc<Metadata>,
    index: usize,
}

#[pymethods]
impl PyTagIter {
    fn __iter__(slf: PyRef<'_, Self>) -> PyRef<'_, Self> {
        slf
    }

    fn __next__(&mut self) -> Option<PyTag> {
        if self.index >= self.meta.tags().len() {
            return None;
        }
        let item = PyTag {
            meta: Arc::clone(&self.meta),
            index: self.index,
        };
        self.index += 1;
        Some(item)
    }
}

/// Ordered metadata tags and diagnostics extracted from an image or sidecar.
#[pyclass(frozen, module = "prasasti_gambar._prasasti_gambar", name = "Metadata")]
pub(crate) struct PyMetadata {
    pub(crate) inner: Arc<Metadata>,
}

impl PyMetadata {
    fn position_of(&self, target: &Tag) -> usize {
        self.inner
            .tags()
            .iter()
            .position(|tag| std::ptr::eq(tag, target))
            .expect("selected tag belongs to Metadata")
    }
}

#[pymethods]
impl PyMetadata {
    #[getter]
    fn tags(&self) -> Vec<PyTag> {
        (0..self.inner.tags().len())
            .map(|index| PyTag {
                meta: Arc::clone(&self.inner),
                index,
            })
            .collect()
    }

    #[getter]
    fn diagnostics(&self) -> Vec<PyDiagnostic> {
        self.inner
            .diagnostics()
            .iter()
            .cloned()
            .map(|inner| PyDiagnostic { inner })
            .collect()
    }

    fn get(&self, selector: &Bound<'_, PyAny>) -> PyResult<Option<PyTag>> {
        let parsed = parse_selector(selector)?;
        Ok(self.inner.get(&parsed).map(|tag| PyTag {
            meta: Arc::clone(&self.inner),
            index: self.position_of(tag),
        }))
    }

    fn select(&self, selector: &Bound<'_, PyAny>) -> PyResult<Vec<PyTag>> {
        let parsed = parse_selector(selector)?;
        Ok(self
            .inner
            .select(&parsed)
            .map(|tag| PyTag {
                meta: Arc::clone(&self.inner),
                index: self.position_of(tag),
            })
            .collect())
    }

    fn select_group(&self, group: &str) -> PyResult<Vec<PyTag>> {
        let parsed = group_from_str(group)?;
        Ok(self
            .inner
            .select_group(parsed)
            .map(|tag| PyTag {
                meta: Arc::clone(&self.inner),
                index: self.position_of(tag),
            })
            .collect())
    }

    fn select_by_id(&self, id: &Bound<'_, PyAny>) -> PyResult<Vec<PyTag>> {
        let parsed = parse_tag_id(id)?;
        Ok(self
            .inner
            .select_by_id(&parsed)
            .map(|tag| PyTag {
                meta: Arc::clone(&self.inner),
                index: self.position_of(tag),
            })
            .collect())
    }

    fn get_by_id(&self, id: &Bound<'_, PyAny>) -> PyResult<Option<PyTag>> {
        let parsed = parse_tag_id(id)?;
        Ok(self.inner.get_by_id(&parsed).map(|tag| PyTag {
            meta: Arc::clone(&self.inner),
            index: self.position_of(tag),
        }))
    }

    fn unique_tags(&self) -> Vec<PyTag> {
        self.inner
            .unique_tags()
            .into_iter()
            .map(|tag| PyTag {
                meta: Arc::clone(&self.inner),
                index: self.position_of(tag),
            })
            .collect()
    }

    fn __len__(&self) -> usize {
        self.inner.tags().len()
    }

    fn __iter__(&self) -> PyTagIter {
        PyTagIter {
            meta: Arc::clone(&self.inner),
            index: 0,
        }
    }

    fn __contains__(&self, selector: &Bound<'_, PyAny>) -> PyResult<bool> {
        let parsed = parse_selector(selector)?;
        Ok(self.inner.get(&parsed).is_some())
    }

    fn __getitem__(&self, selector: &Bound<'_, PyAny>) -> PyResult<PyTag> {
        let parsed = parse_selector(selector)?;
        let Some(tag) = self.inner.get(&parsed) else {
            return Err(PyKeyError::new_err(parsed.to_string()));
        };
        Ok(PyTag {
            meta: Arc::clone(&self.inner),
            index: self.position_of(tag),
        })
    }

    fn __repr__(&self) -> String {
        format!(
            "Metadata(tags={}, diagnostics={})",
            self.inner.tags().len(),
            self.inner.diagnostics().len()
        )
    }
}

/// Summary of an applied edit plan.
#[pyclass(
    frozen,
    module = "prasasti_gambar._prasasti_gambar",
    name = "WriteReport"
)]
#[derive(Clone)]
pub(crate) struct PyWriteReport {
    pub(crate) inner: WriteReport,
}

#[pymethods]
impl PyWriteReport {
    #[getter]
    fn outcomes(&self) -> Vec<&'static str> {
        self.inner
            .outcomes()
            .iter()
            .map(|outcome| match outcome {
                prasasti_gambar::EditOutcome::Applied => "applied",
                prasasti_gambar::EditOutcome::Absent => "absent",
            })
            .collect()
    }

    #[getter]
    fn warnings(&self) -> Vec<String> {
        self.inner.warnings().to_vec()
    }

    #[getter]
    fn changed(&self) -> bool {
        self.inner.changed()
    }

    fn __bool__(&self) -> bool {
        self.inner.changed()
    }

    fn __repr__(&self) -> String {
        format!(
            "WriteReport(changed={}, outcomes={}, warnings={})",
            if self.inner.changed() {
                "True"
            } else {
                "False"
            },
            self.inner.outcomes().len(),
            self.inner.warnings().len()
        )
    }
}

/// Rewritten bytes paired with the edit report.
#[pyclass(
    frozen,
    module = "prasasti_gambar._prasasti_gambar",
    name = "WriteResult"
)]
pub(crate) struct PyWriteResult {
    pub(crate) data: Vec<u8>,
    pub(crate) report: WriteReport,
}

#[pymethods]
impl PyWriteResult {
    #[getter]
    fn data<'py>(&self, py: Python<'py>) -> Bound<'py, PyBytes> {
        PyBytes::new(py, &self.data)
    }

    #[getter]
    fn report(&self) -> PyWriteReport {
        PyWriteReport {
            inner: self.report.clone(),
        }
    }

    #[getter]
    fn changed(&self) -> bool {
        self.report.changed()
    }

    #[getter]
    fn warnings(&self) -> Vec<String> {
        self.report.warnings().to_vec()
    }

    #[getter]
    fn outcomes(&self) -> Vec<&'static str> {
        self.report().outcomes()
    }

    fn __bytes__<'py>(&self, py: Python<'py>) -> Bound<'py, PyBytes> {
        PyBytes::new(py, &self.data)
    }

    fn __len__(&self) -> usize {
        self.data.len()
    }

    fn __bool__(&self) -> bool {
        self.report.changed()
    }

    fn __repr__(&self) -> String {
        format!(
            "WriteResult(bytes={}, changed={}, warnings={})",
            self.data.len(),
            if self.report.changed() {
                "True"
            } else {
                "False"
            },
            self.report.warnings().len()
        )
    }
}
