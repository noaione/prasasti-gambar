use std::fmt;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ByteOrder {
    Little,
    #[default]
    Big,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum Group {
    File,
    System,
    Jfif,
    Jfxx,
    Ifd0,
    GeoTiff,
    Ifd1,
    SubIfd,
    ExifIfd,
    Gps,
    InteropIfd,
    Iptc,
    Photoshop,
    IccProfile,
    IccHeader,
    IccView,
    IccMeas,
    IccChrm,
    IccCicp,
    IccClrt,
    IccMeta,
    /// Every XMP namespace; `Tag::location` names the namespace group.
    Xmp,
    Xml,
    /// Multi-picture format; `Tag::location` names `MPF0` or `MPImage1`.
    Mpf,
    Riff,
    Png,
    Mng,
    Radiance,
    OpenExr,
    Dicom,
    Fits,
    Itc,
    Json,
    Gimp,
    Miff,
    Psp,
    PhotoCd,
    /// Compound binary file property sets.
    FlashPix,
    /// Sony DSC-F1 PMP header.
    Sony,
    /// Camera maker notes; `Tag::location` names the vendor group, such as `Canon`.
    MakerNotes,
    /// Tags the reference reports as its own, such as a PMP file's make.
    ExifTool,
    Svg,
    Jumbf,
    /// SEAL signatures. Their tags are read as `XML`; this names them for removal.
    Seal,
    Gif,
    Jpeg2000,
    QuickTime,
    /// The SlimHEIF mini header, in the QuickTime family.
    Mini,
    /// JPEG trailers.
    Trailer,
    Afcp,
    PrintIm,
    FotoStation,
    PhotoMechanic,
    /// A Vivo trailer, in the reference's `Trailer` family.
    Vivo,
    Samsung,
    /// The binary directories in IFD0 of a Panasonic RAW file.
    PanasonicRaw,
    /// The header and raw image directories of a FujiFilm RAF file.
    Raf,
    Flir,
    /// Leaf camera back data in MOS files.
    Leaf,
    Lytro,
    /// Canon DPP recipe data; `Tag::location` names `CanonVRD` or `CanonDR4`.
    CanonVrd,
    SigmaRaw,
    /// Uncommon JPEG APP segments, each its own family 1 group.
    Avi1,
    Ocad,
    App2,
    Jps,
    Scalado,
    Nitf,
    Spiff,
    Arot,
    JpegHdr,
    Ducky,
    PictureInfo,
    AdobeCm,
    Adobe,
    GraphConv,
    Stim,
    /// MIE groups; the family 1 group, such as `MIE-Doc`, is the location.
    Mie,
    /// PostScript DSC comments.
    PostScript,
    /// PDF dictionaries.
    Pdf,
    /// The reference's `PDF-update` group: the incremental updates it wrote.
    PdfUpdate,
    Composite,
}

impl Group {
    pub fn name(self) -> &'static str {
        match self {
            Self::File => "File",
            Self::System => "System",
            Self::Jfif => "JFIF",
            Self::Jfxx => "JFXX",
            Self::Ifd0 => "IFD0",
            Self::GeoTiff => "GeoTiff",
            Self::Ifd1 => "IFD1",
            Self::SubIfd => "SubIFD",
            Self::ExifIfd => "ExifIFD",
            Self::Gps => "GPS",
            Self::InteropIfd => "InteropIFD",
            Self::Iptc => "IPTC",
            Self::Photoshop => "Photoshop",
            Self::IccProfile => "ICC_Profile",
            Self::IccHeader => "ICC-header",
            Self::IccView => "ICC-view",
            Self::IccMeas => "ICC-meas",
            Self::IccChrm => "ICC-chrm",
            Self::IccCicp => "ICC-cicp",
            Self::IccClrt => "ICC-clrt",
            Self::IccMeta => "ICC-meta",
            Self::Xmp => "XMP",
            Self::Xml => "XML",
            Self::Mpf => "MPF",
            Self::Riff => "RIFF",
            Self::Png => "PNG",
            Self::Mng => "MNG",
            Self::Radiance => "Radiance",
            Self::OpenExr => "OpenEXR",
            Self::Dicom => "DICOM",
            Self::Fits => "FITS",
            Self::Itc => "ITC",
            Self::Json => "JSON",
            Self::Gimp => "GIMP",
            Self::Miff => "MIFF",
            Self::Psp => "PSP",
            Self::PhotoCd => "PhotoCD",
            Self::FlashPix => "FlashPix",
            Self::Sony => "Sony",
            Self::MakerNotes => "MakerNotes",
            Self::ExifTool => "ExifTool",
            Self::Svg => "SVG",
            Self::Jumbf => "JUMBF",
            Self::Seal => "SEAL",
            Self::Gif => "GIF",
            Self::Jpeg2000 => "Jpeg2000",
            Self::QuickTime => "QuickTime",
            Self::Mini => "Mini",
            Self::Trailer => "Trailer",
            Self::Afcp => "AFCP",
            Self::PrintIm => "PrintIM",
            Self::FotoStation => "FotoStation",
            Self::PhotoMechanic => "PhotoMechanic",
            Self::Vivo => "Vivo",
            Self::Samsung => "Samsung",
            Self::PanasonicRaw => "PanasonicRaw",
            Self::Raf => "RAF",
            Self::Flir => "FLIR",
            Self::Leaf => "Leaf",
            Self::Lytro => "Lytro",
            Self::CanonVrd => "CanonVRD",
            Self::SigmaRaw => "SigmaRaw",
            Self::Avi1 => "AVI1",
            Self::Ocad => "Ocad",
            Self::App2 => "APP2",
            Self::Jps => "JPS",
            Self::Scalado => "Scalado",
            Self::Nitf => "NITF",
            Self::Spiff => "SPIFF",
            Self::Arot => "AROT",
            Self::JpegHdr => "JPEG-HDR",
            Self::Ducky => "Ducky",
            Self::PictureInfo => "PictureInfo",
            Self::AdobeCm => "AdobeCM",
            Self::Adobe => "Adobe",
            Self::GraphConv => "GraphConv",
            Self::Stim => "Stim",
            Self::Mie => "MIE",
            Self::PostScript => "PostScript",
            Self::Pdf => "PDF",
            Self::PdfUpdate => "PDF-update",
            Self::Composite => "Composite",
        }
    }

    pub fn family(self) -> &'static str {
        match self {
            Self::System => "File",
            Self::Ifd0
            | Self::Ifd1
            | Self::SubIfd
            | Self::ExifIfd
            | Self::Gps
            | Self::InteropIfd => "EXIF",
            Self::Jfxx | Self::Jfif => "JFIF",
            Self::IccProfile
            | Self::IccHeader
            | Self::IccView
            | Self::IccMeas
            | Self::IccChrm
            | Self::IccCicp
            | Self::IccClrt
            | Self::IccMeta => "ICC_Profile",
            Self::Samsung | Self::Sony => "MakerNotes",
            Self::Vivo => "Trailer",
            Self::Mini => "QuickTime",
            Self::Avi1 | Self::Ocad => "APP0",
            Self::App2 => "JPEG",
            Self::Jps => "APP3",
            Self::Scalado => "APP4",
            Self::Nitf => "APP6",
            Self::Spiff => "APP8",
            Self::Arot => "APP10",
            Self::JpegHdr => "APP11",
            Self::PictureInfo => "APP12",
            Self::AdobeCm => "APP13",
            Self::Adobe => "APP14",
            Self::GraphConv => "APP15",
            _ => self.name(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TagSelector {
    pub(crate) group: Option<Group>,
    pub(crate) name: String,
    pub(crate) location: Option<String>,
    pub(crate) document: Option<Vec<usize>>,
}

impl TagSelector {
    pub fn named(name: impl Into<String>) -> Self {
        Self {
            group: None,
            name: name.into(),
            location: None,
            document: None,
        }
    }

    pub fn qualified(group: Group, name: impl Into<String>) -> Self {
        Self {
            group: Some(group),
            name: name.into(),
            location: None,
            document: None,
        }
    }

    /// Restricts the selector to tags whose family 1 location matches (e.g. `XMP-dc`).
    pub fn in_location(mut self, location: impl Into<String>) -> Self {
        self.location = Some(location.into());
        self
    }

    /// Restricts the selector to tags from a specific embedded document path.
    pub fn in_document(mut self, path: impl Into<Vec<usize>>) -> Self {
        self.document = Some(path.into());
        self
    }

    /// Restricts the selector to tags from the top-level subdocument `number` (1-based).
    pub fn document_number(self, number: usize) -> Self {
        self.in_document(vec![number])
    }

    /// Restricts the selector to tags from the main document (excluding subdocuments).
    pub fn main_document(self) -> Self {
        self.in_document(Vec::new())
    }

    pub fn group(&self) -> Option<Group> {
        self.group
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn location(&self) -> Option<&str> {
        self.location.as_deref()
    }

    pub fn document_path(&self) -> Option<&[usize]> {
        self.document.as_deref()
    }

    pub(crate) fn matches(&self, tag: &Tag) -> bool {
        // a group matches its own tags and those of the family it names
        self.group
            .is_none_or(|group| group == tag.group || group.name() == tag.group.family())
            && self
                .location
                .as_deref()
                .is_none_or(|location| location.eq_ignore_ascii_case(tag.location()))
            && self
                .document
                .as_deref()
                .is_none_or(|document| document == tag.document_path())
            && self.name.eq_ignore_ascii_case(tag.name())
    }
}

impl fmt::Display for TagSelector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(group) = self.group {
            write!(f, "{}:", group.name())?;
        }
        if let Some(location) = &self.location
            && self
                .group
                .is_none_or(|group| !location.eq_ignore_ascii_case(group.name()))
        {
            write!(f, "{location}:")?;
        }
        f.write_str(&self.name)
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Rational {
    pub numerator: i64,
    pub denominator: i64,
}

impl Rational {
    pub const fn new(numerator: i64, denominator: i64) -> Self {
        Self {
            numerator,
            denominator,
        }
    }

    pub fn as_f64(self) -> f64 {
        self.numerator as f64 / self.denominator as f64
    }
}

#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Value {
    Text(String),
    Unsigned(u64),
    Signed(i64),
    Rational(Rational),
    Float(f64),
    Bytes(Vec<u8>),
    List(Vec<Value>),
    /// An XMP structure: field names and values, sorted by name.
    Struct(Vec<(String, Value)>),
}

impl Value {
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Rational(value) => Some(value.as_f64()),
            Self::Unsigned(value) => Some(*value as f64),
            Self::Signed(value) => Some(*value as f64),
            Self::Float(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Unsigned(value) => Some(*value),
            Self::Signed(value) => u64::try_from(*value).ok(),
            _ => None,
        }
    }
}

impl From<&str> for Value {
    fn from(text: &str) -> Self {
        Self::Text(text.into())
    }
}

impl From<String> for Value {
    fn from(text: String) -> Self {
        Self::Text(text)
    }
}

impl From<Rational> for Value {
    fn from(value: Rational) -> Self {
        Self::Rational(value)
    }
}

impl From<u32> for Value {
    fn from(value: u32) -> Self {
        Self::Unsigned(value.into())
    }
}

impl From<i32> for Value {
    fn from(value: i32) -> Self {
        Self::Signed(value.into())
    }
}

impl From<i64> for Value {
    fn from(value: i64) -> Self {
        Self::Signed(value)
    }
}

impl From<f64> for Value {
    fn from(value: f64) -> Self {
        Self::Float(value)
    }
}

impl<T: Into<Value>> From<Vec<T>> for Value {
    fn from(values: Vec<T>) -> Self {
        Self::List(values.into_iter().map(Into::into).collect())
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Text(value) => f.write_str(value),
            Self::Unsigned(value) => value.fmt(f),
            Self::Signed(value) => value.fmt(f),
            // the reference reads a rational as `RoundFloat(n / d, 10)`
            Self::Rational(value) => f.write_str(&crate::number::general(value.as_f64(), 10)),
            // the reference stringifies numbers with `%.15g`
            Self::Float(value) => f.write_str(&crate::number::perl(*value)),
            Self::Bytes(bytes) => write!(
                f,
                "(Binary data {} bytes, use -b option to extract)",
                bytes.len()
            ),
            Self::List(values) => {
                for (index, value) in values.iter().enumerate() {
                    if index != 0 {
                        f.write_str(" ")?;
                    }
                    value.fmt(f)?;
                }
                Ok(())
            }
            // the reference's serialized form, without its escapes
            Self::Struct(fields) => {
                f.write_str("{")?;
                for (index, (name, value)) in fields.iter().enumerate() {
                    if index != 0 {
                        f.write_str(",")?;
                    }
                    write!(f, "{name}={value}")?;
                }
                f.write_str("}")
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum TagId {
    Tiff(u16),
    /// IPTC record and dataset numbers.
    Iptc(u8, u8),
    /// Photoshop image resource ID.
    Photoshop(u16),
    Named,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tag {
    pub(crate) group: Group,
    pub(crate) name: String,
    pub(crate) id: TagId,
    pub(crate) raw: Value,
    pub(crate) stored: Option<Vec<u8>>,
    pub(crate) converted: Option<Value>,
    pub(crate) display: Option<String>,
    pub(crate) list: bool,
    pub(crate) priority: i16,
    /// The original family 0 for an exported XML tag without a native group.
    pub(crate) family: Option<Box<str>>,
    /// The family 1 group when it is not fixed by `group`, such as `XMP-dc`.
    pub(crate) location: Option<Box<str>>,
    pub(crate) document: Option<Box<[usize]>>,
    /// The printed form of a list or structure, item by item.
    pub(crate) printed: Option<Value>,
    /// The lens table a maker-note LensType prints with, for the LensID composite.
    pub(crate) lenses: Option<crate::makernotes::KeyTable>,
}

impl Tag {
    pub(crate) fn new(group: Group, name: impl Into<String>, raw: Value) -> Self {
        Self {
            group,
            name: name.into(),
            id: TagId::Named,
            raw,
            stored: None,
            converted: None,
            display: None,
            list: false,
            priority: 1,
            family: None,
            location: None,
            document: None,
            printed: None,
            lenses: None,
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn group(&self) -> Group {
        self.group
    }

    /// The family 0 group name, including original groups in ExifTool XML.
    pub fn family(&self) -> &str {
        self.family.as_deref().unwrap_or(self.group.family())
    }

    /// Relative precedence among occurrences in the same group.
    pub fn priority(&self) -> i16 {
        self.priority
    }
    /// The family 1 group name, such as `IFD0` or `XMP-dc`.
    pub fn location(&self) -> &str {
        self.location.as_deref().unwrap_or(self.group.name())
    }
    /// The one-based top-level subdocument number, or `None` for the main document.
    pub fn document_number(&self) -> Option<usize> {
        self.document_path().first().copied()
    }
    /// One-based subdocument indices from the top level to the containing document.
    pub fn document_path(&self) -> &[usize] {
        self.document.as_deref().unwrap_or_default()
    }
    pub fn id(&self) -> &TagId {
        &self.id
    }
    pub fn raw_value(&self) -> &Value {
        &self.raw
    }
    /// Reports a list-type tag whose repeated occurrences form one value.
    pub fn is_list(&self) -> bool {
        self.list
    }
    pub fn stored_bytes(&self) -> Option<&[u8]> {
        self.stored.as_deref()
    }
    /// Extracts a binary tag. Malformed JPEG previews and thumbnails remain
    /// visible in metadata and are rejected here when requested as images.
    pub fn binary_value(&self) -> Result<Option<&[u8]>, crate::Error> {
        if self.group == Group::Lytro && self.name == "JSONMetadata" {
            return Ok(self.stored_bytes());
        }
        let Value::Bytes(bytes) = self.value() else {
            return Ok(None);
        };
        let diagnostic = match (self.name.as_str(), self.group) {
            ("ThumbnailImage", _) => Some("ThumbnailImage is not a valid JPEG image"),
            ("PreviewImage", Group::MakerNotes | Group::File) => {
                Some("PreviewImage is not a valid JPEG image")
            }
            _ => None,
        };
        if let Some(message) = diagnostic
            && !bytes.starts_with(&[0xff, 0xd8, 0xff])
        {
            return Err(crate::Error::InvalidJpeg(message));
        }
        Ok(Some(bytes))
    }
    pub fn value(&self) -> &Value {
        self.converted.as_ref().unwrap_or(&self.raw)
    }
    /// The printed value, keeping the shape of lists and structures.
    pub fn printed_value(&self) -> Value {
        self.printed
            .clone()
            .unwrap_or_else(|| Value::Text(self.display_value()))
    }
    pub fn display_value(&self) -> String {
        self.display
            .clone()
            .unwrap_or_else(|| self.value().to_string())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Diagnostic {
    pub offset: u64,
    pub message: String,
    /// The family 1 group the reference files the warning under, such as
    /// `MIE-Doc`, when it is not the main one.
    pub location: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Metadata {
    pub(crate) tags: Vec<Tag>,
    pub(crate) diagnostics: Vec<Diagnostic>,
}

impl Metadata {
    pub fn tags(&self) -> &[Tag] {
        &self.tags
    }
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }

    pub fn select<'s, 'q>(
        &'s self,
        selector: &'q TagSelector,
    ) -> impl Iterator<Item = &'s Tag> + use<'s, 'q> {
        self.tags.iter().filter(move |tag| selector.matches(tag))
    }

    /// Selects every tag occurrence matching a native `TagId`.
    pub fn select_by_id<'s, 'q>(
        &'s self,
        id: &'q TagId,
    ) -> impl Iterator<Item = &'s Tag> + use<'s, 'q> {
        self.tags.iter().filter(move |tag| &tag.id == id)
    }

    /// Returns the winning tag occurrence for a native `TagId` using ExifTool precedence.
    pub fn get_by_id(&self, id: &TagId) -> Option<&Tag> {
        best_occurrence(self.select_by_id(id))
    }

    /// Returns every tag matching a group (including members of the family it names).
    pub fn select_group(&self, group: Group) -> impl Iterator<Item = &Tag> + '_ {
        self.tags
            .iter()
            .filter(move |tag| group == tag.group || group.name() == tag.group.family())
    }

    /// Returns one winning occurrence per tag name, in original discovery order.
    pub fn unique_tags(&self) -> Vec<&Tag> {
        let mut by_name: std::collections::HashMap<String, &Tag> = std::collections::HashMap::new();
        for tag in &self.tags {
            let key = tag.name().to_ascii_lowercase();
            by_name
                .entry(key)
                .and_modify(|prev| {
                    if supersedes(tag, prev) {
                        *prev = tag;
                    }
                })
                .or_insert(tag);
        }
        self.tags
            .iter()
            .filter(|tag| {
                by_name
                    .get(&tag.name().to_ascii_lowercase())
                    .is_some_and(|winner| std::ptr::eq(*tag, *winner))
            })
            .collect()
    }

    /// Enriches GPS coordinates in this metadata with `Geolocation` tags.
    pub fn enrich_geolocation(&mut self, database: &crate::GeolocationDatabase) {
        crate::geolocation::enrich(self, database);
    }

    pub fn get(&self, selector: &TagSelector) -> Option<&Tag> {
        best_occurrence(self.select(selector))
    }
}

fn group_bucket(tag: &Tag) -> u8 {
    match tag.group {
        Group::Composite
            if matches!(tag.name(), "GPSLatitude" | "GPSLongitude" | "GPSAltitude") =>
        {
            0
        }
        Group::File
        | Group::System
        | Group::Riff
        | Group::Svg
        | Group::Png
        | Group::Mng
        | Group::Radiance
        | Group::OpenExr
        | Group::Json
        | Group::Itc
        | Group::Fits
        | Group::Dicom
        | Group::Gimp
        | Group::Miff
        | Group::Gif
        | Group::Jpeg2000
        | Group::Sony
        | Group::FlashPix
        | Group::ExifTool
        | Group::QuickTime
        | Group::Mini => 0,
        // IPTC outside APP13 has the reference's low priority
        Group::Iptc if tag.location.is_some() => 3,
        Group::Ifd0
        | Group::ExifIfd
        | Group::PrintIm
        | Group::Gps
        | Group::InteropIfd
        | Group::Iptc
        | Group::PanasonicRaw
        | Group::Raf
        | Group::Flir
        | Group::Leaf
        | Group::Lytro => 1,
        Group::Trailer
        | Group::Afcp
        | Group::FotoStation
        | Group::PhotoMechanic
        | Group::Vivo
        | Group::Samsung => 3,
        Group::Jfxx | Group::Composite | Group::Psp | Group::PhotoCd => 2,
        Group::Avi1
        | Group::Ocad
        | Group::App2
        | Group::Jps
        | Group::Scalado
        | Group::Nitf
        | Group::Spiff
        | Group::Arot
        | Group::JpegHdr
        | Group::AdobeCm
        | Group::Adobe
        | Group::GraphConv
        | Group::Stim => 1,
        // read last at the default priority, so the reference keeps it
        Group::Mie => 0,
        // the reference reads Ducky and PictureInfo at priority zero
        Group::PictureInfo | Group::Ducky | Group::PostScript | Group::Pdf | Group::PdfUpdate => 3,
        // EXIF tags of the same name win over the maker note's
        Group::MakerNotes | Group::CanonVrd => 2,
        // the reference reads these at priority zero, so the first one found wins
        Group::Ifd1 | Group::SubIfd | Group::Photoshop | Group::SigmaRaw => 3,
        Group::IccProfile
        | Group::IccHeader
        | Group::IccView
        | Group::IccMeas
        | Group::IccChrm
        | Group::IccCicp
        | Group::IccClrt
        | Group::IccMeta => 1,
        Group::Xmp | Group::Xml | Group::Mpf | Group::Jumbf | Group::Seal | Group::GeoTiff => 1,
        // JFIF density has priority -1 and yields to every other location
        Group::Jfif => 4,
    }
}

/// Whether `candidate` replaces `current` under ExifTool's `FoundTag` rules:
/// earlier subdocument path and lower group bucket win; on ties, an existing
/// zero priority promotes to 1 and later tags with `priority >= current` win.
fn supersedes(candidate: &Tag, current: &Tag) -> bool {
    match candidate.document_path().cmp(current.document_path()) {
        std::cmp::Ordering::Less => true,
        std::cmp::Ordering::Greater => false,
        std::cmp::Ordering::Equal => match group_bucket(candidate).cmp(&group_bucket(current)) {
            std::cmp::Ordering::Less => true,
            std::cmp::Ordering::Greater => false,
            std::cmp::Ordering::Equal => {
                let effective = match current.priority {
                    0 => 1,
                    priority => priority,
                };
                candidate.priority >= effective
            }
        },
    }
}

fn best_occurrence<'a>(tags: impl Iterator<Item = &'a Tag>) -> Option<&'a Tag> {
    let mut best: Option<&'a Tag> = None;
    for tag in tags {
        best = Some(match best {
            None => tag,
            Some(current) if supersedes(tag, current) => tag,
            Some(current) => current,
        });
    }
    best
}
