//! PDF documents, read like the reference's `PDF.pm` (the Info dictionary,
//! the document catalog and its pages, XMP, Photoshop and ICC streams,
//! Illustrator PostScript, C2PA manifests and the standard security
//! handler) and written like `WritePDF.pl`, as incremental updates.

mod crypt;
mod filter;
mod object;
mod write;

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io::{Read, Seek, Write};
use std::sync::LazyLock;

use regex::bytes::Regex;

use self::crypt::Crypt;
use self::object::{Dict, ExtractContext, Object, Raf, Source, latin1};
use crate::{
    Diagnostic, Edit, Error, Group, Metadata, ReadOptions, Tag, Value, WriteOptions, WriteReport,
};

static HEADER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?-u)^(\s*)%PDF-(\d+\.\d+)").expect("valid regex"));

pub(crate) fn detect(head: &[u8]) -> bool {
    HEADER.is_match(&head[..head.len().min(1024)])
}

pub(crate) fn read(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
) -> Result<Metadata, Error> {
    let reader = Reader::run(input, options, false);
    let mut output = reader.output;
    super::postscript::composites(&mut output);
    crate::exif::composites(&mut output);
    crate::iptc::composites(&mut output);
    Ok(output)
}

pub(crate) fn rewrite(
    input: &mut (impl Read + Seek),
    output: &mut impl Write,
    edits: &[Edit],
    options: &WriteOptions,
) -> Result<WriteReport, Error> {
    write::rewrite(input, output, edits, options)
}

/// The reference makes a PDF with Illustrator data an `AI` file unless its
/// extension is `.pdf`.
pub(crate) fn illustrator_alias(output: &mut Metadata, extension: &str) {
    if extension.eq_ignore_ascii_case("pdf")
        && output.tags.first().is_some_and(|tag| {
            tag.group == Group::File
                && tag.name() == "FileType"
                && tag.value() == &Value::from("AI")
        })
    {
        let file = super::blocks::file("PDF", "PDF", "application/pdf");
        output.tags.splice(0..3, file.tags);
    }
}

/// An xref entry: a file offset (0 for a free object, or the next free
/// object), or `I<index> <stream ref>` for an object in an object stream.
#[derive(Clone, Debug, PartialEq)]
enum XVal {
    Offset(u64),
    Stream(String),
}

impl XVal {
    fn truthy(&self) -> bool {
        !matches!(self, Self::Offset(0))
    }
}

/// The reference's `%xref`: keyed by object number and by `N G R`.
#[derive(Clone, Debug, Default)]
struct XRef {
    entries: HashMap<String, Option<XVal>>,
    dicts: Vec<Dict>,
}

/// What `WritePDF` captures while reading.
#[derive(Clone, Debug, Default)]
struct Capture {
    main: Option<Dict>,
    prev: Option<Dict>,
    info: Option<Dict>,
    root: Option<Dict>,
    startxref: Vec<u8>,
    newline: Vec<u8>,
    main_free: BTreeMap<u64, (u64, u64)>,
    error: Option<String>,
    has_xref: bool,
    /// The XMP packets read, in order; the reference's XMP tag keeps the last.
    xmp: Vec<Vec<u8>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Table {
    Main,
    Info,
    Root,
    Pages,
    Perms,
    AcroForm,
    Af,
    Ef,
    F,
    Kids,
    Resources,
    ColorSpace,
    DefaultRgb,
    IccBased,
    PieceInfo,
    AdobePhotoshop,
    Illustrator,
    Private,
    AiPrivate,
    AiMetaData,
    ImageResources,
    MarkInfo,
    Metadata,
    Signature,
    Reference,
    TransformParams,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Conv {
    None,
    YesNo,
    Trapped,
    Version,
    AuthTime,
    Modification,
    FieldPermissions,
}

#[derive(Clone, Copy, Debug)]
struct TagDef {
    name: &'static str,
    list: bool,
    date: bool,
    conv: Conv,
}

const fn tag(name: &'static str) -> TagDef {
    TagDef {
        name,
        list: false,
        date: false,
        conv: Conv::None,
    }
}

const fn list(name: &'static str) -> TagDef {
    TagDef {
        name,
        list: true,
        date: false,
        conv: Conv::None,
    }
}

const fn date(name: &'static str) -> TagDef {
    TagDef {
        name,
        list: false,
        date: true,
        conv: Conv::None,
    }
}

const fn conv(name: &'static str, conv: Conv) -> TagDef {
    TagDef {
        name,
        list: false,
        date: false,
        conv,
    }
}

#[derive(Clone, Copy, Debug)]
enum Entry {
    Sub {
        table: Table,
        ignore_duplicates: bool,
        convert_to_dict: bool,
    },
    Tag(TagDef),
    /// A tag the reference does not process (Encrypt, read in advance).
    Skip,
}

const fn sub(table: Table) -> Entry {
    Entry::Sub {
        table,
        ignore_duplicates: false,
        convert_to_dict: false,
    }
}

/// The Info entries the reference knows; others are named by `NewPDFTag`.
fn info_tag(id: &str) -> Option<TagDef> {
    Some(match id {
        "Title" => tag("Title"),
        "Author" => tag("Author"),
        "Subject" => tag("Subject"),
        "Keywords" => list("Keywords"),
        "Creator" => tag("Creator"),
        "Producer" => tag("Producer"),
        "CreationDate" => date("CreateDate"),
        "ModDate" => date("ModifyDate"),
        "SourceModified" => date("SourceModified"),
        "Trapped" => conv("Trapped", Conv::Trapped),
        "AAPL:Keywords" => list("AppleKeywords"),
        _ => return None,
    })
}

fn entry(table: Table, id: &str) -> Option<Entry> {
    use Table as T;
    Some(match (table, id) {
        (T::Main, "Info") => Entry::Sub {
            table: T::Info,
            ignore_duplicates: true,
            convert_to_dict: false,
        },
        (T::Main, "Root") => sub(T::Root),
        (T::Main, "Encrypt") => Entry::Skip,
        (T::Info, id) => Entry::Tag(info_tag(id)?),
        (T::Root, "MarkInfo") => sub(T::MarkInfo),
        (T::Root, "Metadata") | (T::Kids, "Metadata") => sub(T::Metadata),
        (T::Root, "Pages") => sub(T::Pages),
        (T::Root, "Perms") => sub(T::Perms),
        (T::Root, "AcroForm") => sub(T::AcroForm),
        (T::Root, "AF") => sub(T::Af),
        (T::Root, "Lang") => Entry::Tag(tag("Language")),
        (T::Root, "PageLayout") => Entry::Tag(tag("PageLayout")),
        (T::Root, "PageMode") => Entry::Tag(tag("PageMode")),
        (T::Root, "Version") => Entry::Tag(conv("PDFVersion", Conv::Version)),
        (T::Pages, "Count") => Entry::Tag(tag("PageCount")),
        (T::Pages, "Kids") => sub(T::Kids),
        (T::Pages, "MediaBox") => Entry::Tag(list("MediaBox")),
        (T::Perms, "DocMDP" | "FieldMDP" | "UR3") => sub(T::Signature),
        (T::Af, "EF") => sub(T::Ef),
        (T::Ef, "F") => sub(T::F),
        (T::Kids, "PieceInfo") => sub(T::PieceInfo),
        (T::Kids, "Resources") => sub(T::Resources),
        (T::Resources, "ColorSpace") => sub(T::ColorSpace),
        (T::ColorSpace, "DefaultRGB" | "DefaultCMYK" | "Cs1" | "CS0") => Entry::Sub {
            table: T::DefaultRgb,
            ignore_duplicates: false,
            convert_to_dict: true,
        },
        (T::DefaultRgb, "ICCBased") => sub(T::IccBased),
        (T::PieceInfo, "AdobePhotoshop") => sub(T::AdobePhotoshop),
        (T::PieceInfo, "Illustrator") => sub(T::Illustrator),
        (T::AdobePhotoshop, "Private") => sub(T::Private),
        (T::Illustrator, "Private") => sub(T::AiPrivate),
        (T::Private, "ImageResources") => sub(T::ImageResources),
        (T::AiPrivate, "AIMetaData") => sub(T::AiMetaData),
        // joined only with ExtractEmbedded
        (T::AiPrivate, "AIPrivateData" | "AIPDFPrivateData") => Entry::Skip,
        (T::AiPrivate, "RoundTripVersion") => Entry::Tag(tag("RoundTripVersion")),
        (T::AiPrivate, "ContainerVersion") => Entry::Tag(tag("ContainerVersion")),
        (T::AiPrivate, "CreatorVersion") => Entry::Tag(tag("CreatorVersion")),
        (T::MarkInfo, "Marked") => Entry::Tag(conv("TaggedPDF", Conv::YesNo)),
        (T::Signature, "ContactInfo") => Entry::Tag(tag("SignerContactInfo")),
        (T::Signature, "Location") => Entry::Tag(tag("SigningLocation")),
        (T::Signature, "M") => Entry::Tag(date("SigningDate")),
        (T::Signature, "Name") => Entry::Tag(tag("SigningAuthority")),
        (T::Signature, "Reason") => Entry::Tag(tag("SigningReason")),
        (T::Signature, "Reference") => sub(T::Reference),
        (T::Signature, "Prop_AuthTime") => Entry::Tag(conv("AuthenticationTime", Conv::AuthTime)),
        (T::Signature, "Prop_AuthType") => Entry::Tag(tag("AuthenticationType")),
        (T::Reference, "TransformParams") => sub(T::TransformParams),
        (T::TransformParams, "Annots") => Entry::Tag(list("AnnotationUsageRights")),
        (T::TransformParams, "Document") => Entry::Tag(list("DocumentUsageRights")),
        (T::TransformParams, "Form") => Entry::Tag(list("FormUsageRights")),
        (T::TransformParams, "FormEX") => Entry::Tag(list("FormExtraUsageRights")),
        (T::TransformParams, "Signature") => Entry::Tag(list("SignatureUsageRights")),
        (T::TransformParams, "EF") => Entry::Tag(list("EmbeddedFileUsageRights")),
        (T::TransformParams, "Msg") => Entry::Tag(tag("UsageRightsMessage")),
        (T::TransformParams, "P") => {
            Entry::Tag(conv("ModificationPermissions", Conv::Modification))
        }
        (T::TransformParams, "Action") => {
            Entry::Tag(conv("FieldPermissions", Conv::FieldPermissions))
        }
        (T::TransformParams, "Fields") => Entry::Tag(list("FormFields")),
        _ => return None,
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum StreamKind {
    Xmp,
    Icc,
    Photoshop,
    PostScript,
    Jumbf,
}

impl StreamKind {
    fn name(self) -> &'static str {
        match self {
            Self::Xmp => "XMP",
            Self::Icc => "ICC_Profile",
            Self::Photoshop => "PhotoshopStream",
            Self::PostScript => "AIStream",
            Self::Jumbf => "JUMBF",
        }
    }
}

fn stream_entry(table: Table, id: &str) -> Option<StreamKind> {
    Some(match (table, id) {
        (Table::Metadata, "XML_stream") => StreamKind::Xmp,
        (Table::IccBased, "_stream") => StreamKind::Icc,
        (Table::ImageResources, "_stream") => StreamKind::Photoshop,
        (Table::AiMetaData, "_stream") => StreamKind::PostScript,
        (Table::F, "_stream") => StreamKind::Jumbf,
        _ => return None,
    })
}

/// The reference's `NewPDFTag` name for an unknown Info entry.
fn new_tag_name(id: &str) -> String {
    let decoded = object::unlatin1(id);
    let mut bytes = Vec::with_capacity(decoded.len());
    let mut at = 0;
    while at < decoded.len() {
        if decoded[at] == b'#'
            && let Some(hex) = decoded.get(at + 1..at + 3)
            && hex.iter().all(u8::is_ascii_hexdigit)
        {
            let text = std::str::from_utf8(hex).expect("hex digits");
            bytes.push(u8::from_str_radix(text, 16).expect("hex digits"));
            at += 3;
        } else {
            bytes.push(decoded[at]);
            at += 1;
        }
    }
    // runs of characters outside [-\w] become one underscore
    let mut name = String::new();
    let mut in_run = false;
    for &byte in &bytes {
        if byte == b'-' || byte == b'_' || byte.is_ascii_alphanumeric() {
            name.push(char::from(byte));
            in_run = false;
        } else if !in_run {
            name.push('_');
            in_run = true;
        }
    }
    // words start in upper case: (^|_)([a-z])
    let mut out = String::with_capacity(name.len());
    let mut chars = name.chars().peekable();
    let mut start = true;
    while let Some(ch) = chars.next() {
        if ch == '_' && chars.peek().is_some_and(char::is_ascii_lowercase) {
            out.push(chars.next().expect("peeked").to_ascii_uppercase());
            start = false;
            continue;
        }
        if start && ch.is_ascii_lowercase() {
            out.push(ch.to_ascii_uppercase());
        } else {
            out.push(ch);
        }
        start = false;
    }
    out
}

/// `ConvertPDFDate`.
fn convert_date(date: &str) -> String {
    let date = date.strip_prefix("D:").unwrap_or(date);
    let mut date = date.to_owned();
    const DEFAULT: &str = "00000101000000";
    if date.len() < DEFAULT.len() {
        date.push_str(&DEFAULT[date.len()..]);
    }
    static DATE: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?s)^(\d{4})(\d{2})(\d{2})(\d{2})(\d{2})(\d{2})(.*)").expect("regex")
    });
    static ZONE: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"^\s*([-+])\s*(\d+)[': ]+(\d*)").expect("regex"));
    let Some(caps) = DATE.captures(&date) else {
        return date;
    };
    let mut out = format!(
        "{}:{}:{} {}:{}:{}",
        &caps[1], &caps[2], &caps[3], &caps[4], &caps[5], &caps[6]
    );
    let zone = &caps[7];
    if !zone.is_empty() && zone != "0" {
        if zone.trim_start().starts_with(['Z', 'z']) {
            out.push('Z');
        } else if let Some(caps) = ZONE.captures(zone) {
            let minutes = if caps[3].is_empty() || &caps[3] == "0" {
                "00"
            } else {
                &caps[3]
            };
            out.push_str(&format!("{}{}:{minutes}", &caps[1], &caps[2]));
        }
    }
    out
}

/// PDFDocEncoding beyond Latin-1.
fn pdf_doc(byte: u8) -> char {
    let code = match byte {
        0x18 => 0x02d8,
        0x19 => 0x02c7,
        0x1a => 0x02c6,
        0x1b => 0x02d9,
        0x1c => 0x02dd,
        0x1d => 0x02db,
        0x1e => 0x02da,
        0x1f => 0x02dc,
        0x80 => 0x2022,
        0x81 => 0x2020,
        0x82 => 0x2021,
        0x83 => 0x2026,
        0x84 => 0x2014,
        0x85 => 0x2013,
        0x86 => 0x0192,
        0x87 => 0x2044,
        0x88 => 0x2039,
        0x89 => 0x203a,
        0x8a => 0x2212,
        0x8b => 0x2030,
        0x8c => 0x201e,
        0x8d => 0x201c,
        0x8e => 0x201d,
        0x8f => 0x2018,
        0x90 => 0x2019,
        0x91 => 0x201a,
        0x92 => 0x2122,
        0x93 => 0xfb01,
        0x94 => 0xfb02,
        0x95 => 0x0141,
        0x96 => 0x0152,
        0x97 => 0x0160,
        0x98 => 0x0178,
        0x99 => 0x017d,
        0x9a => 0x0131,
        0x9b => 0x0142,
        0x9c => 0x0153,
        0x9d => 0x0161,
        0x9e => 0x017e,
        0xa0 => 0x20ac,
        other => u32::from(other),
    };
    char::from_u32(code).expect("valid code point")
}

/// A text string as the reference decodes it: UTF-16 after a BOM,
/// otherwise PDFDocEncoding when it has characters beyond ASCII.
fn decode_text(value: &[u8]) -> String {
    let special = value
        .iter()
        .any(|&byte| (0x18..=0x1f).contains(&byte) || byte >= 0x80);
    if !special {
        return String::from_utf8_lossy(value).into_owned();
    }
    if let Some(rest) = value.strip_prefix(b"\xfe\xff") {
        let units: Vec<u16> = rest
            .chunks(2)
            .filter(|pair| pair.len() == 2)
            .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
            .collect();
        return char::decode_utf16(units)
            .map(|unit| unit.unwrap_or('?'))
            .collect();
    }
    value.iter().map(|&byte| pdf_doc(byte)).collect()
}

/// `ConvertTimeSpan`.
fn time_span(value: &str) -> String {
    let Ok(seconds) = value.trim().parse::<f64>() else {
        return value.to_owned();
    };
    if seconds == 0.0
        || !value
            .trim()
            .bytes()
            .all(|b| b.is_ascii_digit() || b"+-.eE".contains(&b))
    {
        return value.to_owned();
    }
    if seconds < 60.0 {
        format!("{value} seconds")
    } else if seconds < 3600.0 {
        format!("{:.1} minutes", seconds / 60.0)
    } else if seconds < 24.0 * 3600.0 {
        format!("{:.1} hours", seconds / 3600.0)
    } else {
        format!("{:.1} days", seconds / (24.0 * 3600.0))
    }
}

fn print(conv: Conv, value: &str) -> Option<String> {
    let lookup = |pairs: &[(&str, &str)]| {
        Some(pairs.iter().find(|(key, _)| *key == value).map_or_else(
            || format!("Unknown ({value})"),
            |(_, text)| (*text).to_owned(),
        ))
    };
    match conv {
        Conv::None | Conv::Trapped | Conv::Version => None,
        Conv::YesNo => lookup(&[("true", "Yes"), ("false", "No")]),
        Conv::AuthTime => Some(format!("{} ago", time_span(value))),
        Conv::Modification => lookup(&[
            ("1", "No changes permitted"),
            ("2", "Fill forms, Create page templates, Sign"),
            (
                "3",
                "Fill forms, Create page templates, Sign, Create/Delete/Edit annotations",
            ),
            ("true", "Restrict all applications to reader permissions"),
            (
                "false",
                "Do not restrict applications to reader permissions",
            ),
        ]),
        Conv::FieldPermissions => lookup(&[
            ("All", "Disallow changes to all form fields"),
            ("Include", "Disallow changes to specified form fields"),
            ("Exclude", "Allow changes to specified form fields"),
        ]),
    }
}

fn user_access(bits: i64) -> String {
    const NAMES: [(u32, &str); 8] = [
        (2, "Print"),
        (3, "Modify"),
        (4, "Copy"),
        (5, "Annotate"),
        (8, "Fill forms"),
        (9, "Extract"),
        (10, "Assemble"),
        (11, "Print high-res"),
    ];
    let set: Vec<&str> = NAMES
        .iter()
        .filter(|(bit, _)| bits & (1 << bit) != 0)
        .map(|(_, name)| *name)
        .collect();
    if set.is_empty() {
        "(none)".into()
    } else {
        set.join(", ")
    }
}

/// Perl's `split` with the reference's list rules for one string.
fn split_list(value: &str) -> Vec<String> {
    let commas = value.matches(',').count();
    let semis = value.matches(';').count();
    let mut items: Vec<String> = if commas > 0 || semis > 0 {
        let pattern = if commas > semis { r",+\s*" } else { r";+\s*" };
        regex::Regex::new(pattern)
            .expect("regex")
            .split(value)
            .map(str::to_owned)
            .collect()
    } else {
        return value.split_whitespace().map(str::to_owned).collect();
    };
    while items.last().is_some_and(String::is_empty) {
        items.pop();
    }
    items
}

/// A value from `ReadPDFValue`.
enum PdfValue {
    Undef,
    Scalar(Vec<u8>),
    Array(Vec<PdfValue>),
    /// A reference or dictionary, which the reference does not store.
    Other,
}

struct Reader<'a, 'o> {
    raf: Raf<'a>,
    base: u64,
    file_size: u64,
    /// `$pdfVer`: the header version.
    version: f64,
    /// `$$et{PDFVersion}`: the highest version, with the catalog's.
    doc_version: (f64, String),
    xref: XRef,
    crypt: Option<Crypt>,
    crypt_string: bool,
    crypt_stream: bool,
    last_fetched: Option<String>,
    last_offset: Option<XVal>,
    stream_objs: HashMap<String, Option<Dict>>,
    fetched: HashSet<String>,
    processed_info: bool,
    af_relationship: Vec<u8>,
    list_tags: HashMap<(Table, String), usize>,
    warned: HashSet<String>,
    options: &'o ReadOptions,
    capture: Option<Capture>,
    output: Metadata,
}

impl<'a> ExtractContext<'a> for Reader<'a, '_> {
    fn warn(&mut self, message: String) {
        Reader::warn(self, message);
    }

    fn raf(&mut self) -> &mut Raf<'a> {
        &mut self.raf
    }

    fn stream_length(&mut self, reference: &str) -> Option<f64> {
        let offset = match self.locate_any(reference) {
            Some(XVal::Offset(offset)) if offset != 0 => offset,
            _ => return None,
        };
        let here = self.raf.tell();
        let data = self.check_object("stream Length", reference, offset)?;
        static LENGTH: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?-u)^\s*(\d+)").expect("regex"));
        let Some(caps) = LENGTH.captures(&data) else {
            self.warn("Stream Length not found".into());
            return None;
        };
        let length = object::number(&caps[1]);
        self.raf.seek(here);
        Some(length)
    }
}

static TRAILER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?s-u)^.*startxref(\s+)(\d+)(\s+)((%[^\x0d\x0a]*\s+)*)%%EOF").expect("regex")
});
static XREF: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s-u)^\s*xref\s+").expect("regex"));
static TRAILER_WORD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s-u)^\s*trailer([\s<\[(])").expect("regex"));
static SUBSECTION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s-u)^\s*(\d+)\s+(\d+)\s+").expect("regex"));
static XREF_ENTRY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s-u)^\s*(\d+)\s+(\d+)\s+(f|n)\s*$").expect("regex"));
static XREF_STREAM: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s-u)^\s*(\d+)\s+(\d+)\s+obj").expect("regex"));

fn has_text(data: &[u8]) -> bool {
    data.iter().any(|&byte| !object::is_space(byte))
}

impl<'a, 'o> Reader<'a, 'o> {
    fn run(input: &'a mut dyn Source, options: &'o ReadOptions, capture: bool) -> Self {
        let mut raf = Raf::new(input);
        let file_size = raf.len();
        let mut reader = Reader {
            raf,
            base: 0,
            file_size,
            version: 0.0,
            doc_version: (0.0, String::new()),
            xref: XRef::default(),
            crypt: None,
            crypt_string: false,
            crypt_stream: false,
            last_fetched: None,
            last_offset: None,
            stream_objs: HashMap::new(),
            fetched: HashSet::new(),
            processed_info: false,
            af_relationship: Vec::new(),
            list_tags: HashMap::new(),
            warned: HashSet::new(),
            options,
            capture: capture.then(Capture::default),
            output: super::blocks::file("PDF", "PDF", "application/pdf"),
        };
        let result = reader.read_pdf();
        let message = match result {
            -2 => Some("Error seeking in file"),
            -3 => Some("Error reading file"),
            -4 => Some("Invalid xref table"),
            -5 => Some("Invalid xref offset"),
            -6 => Some("Error reading xref table"),
            -7 => Some("Error reading trailer"),
            -8 => Some("Error reading main dictionary"),
            -9 => Some("Invalid xref stream in main dictionary"),
            _ => None,
        };
        if let Some(message) = message {
            reader.warn(message.into());
        }
        reader
    }

    fn warn(&mut self, message: String) {
        if self.warned.insert(message.clone()) {
            self.output.diagnostics.push(Diagnostic {
                location: None,
                offset: 0,
                message,
            });
        }
    }

    fn found(
        &mut self,
        table: Table,
        id: &str,
        name: &str,
        def: TagDef,
        value: String,
        fresh: bool,
    ) {
        let (raw, display) = match def.conv {
            Conv::Trapped => (value.strip_prefix('/').unwrap_or(&value).to_owned(), None),
            Conv::Version => {
                let number = object::number(value.as_bytes());
                if self.doc_version.0 < number {
                    self.doc_version = (number, value.clone());
                }
                (value, None)
            }
            conv => {
                let display = print(conv, &value);
                (value, display)
            }
        };
        let priority = if table == Table::Info { 0 } else { 1 };
        let key = (table, id.to_owned());
        if def.list {
            if fresh {
                self.list_tags.remove(&key);
            }
            if let Some(&index) = self.list_tags.get(&key)
                && let Some(Value::List(items)) =
                    self.output.tags.get_mut(index).map(|tag| &mut tag.raw)
            {
                items.push(Value::Text(raw));
                return;
            }
            let mut tag = Tag::new(Group::Pdf, name, Value::List(vec![Value::Text(raw)]));
            tag.list = true;
            tag.priority = priority;
            self.list_tags.insert(key, self.output.tags.len());
            self.output.tags.push(tag);
            return;
        }
        let mut tag = Tag::new(Group::Pdf, name, Value::Text(raw));
        tag.display = display;
        tag.priority = priority;
        self.output.tags.push(tag);
    }

    fn read_pdf(&mut self) -> i32 {
        let mut buff = Vec::new();
        self.raf.seek(0);
        if self.raf.read(1024, &mut buff) < 8 {
            return 0;
        }
        let Some(caps) = HEADER.captures(&buff) else {
            return 0;
        };
        self.base = caps[1].len() as u64;
        let version = latin1(&caps[2]);
        if self.base != 0 {
            self.warn("[minor] PDF header is not at start of file".into());
        }
        self.version = object::number(version.as_bytes());
        self.doc_version = (self.version, version.clone());
        self.found(
            Table::Root,
            "Version",
            "PDFVersion",
            conv("PDFVersion", Conv::Version),
            version,
            false,
        );
        if self.capture.is_none() {
            let mut linearized = "false";
            if let Some(at) = buff.windows(2).position(|pair| pair == b"<<") {
                let mut data = buff[at..].to_vec();
                if let Some(Object::Dict(dict)) = object::extract(self, &mut data, false)
                    && dict.truthy("Linearized")
                    && dict.truthy("L")
                    && dict.number("L") == (self.file_size - self.base) as f64
                {
                    linearized = "true";
                }
            }
            let mut tag = Tag::new(Group::Pdf, "Linearized", Value::Text(linearized.into()));
            tag.display = print(Conv::YesNo, linearized);
            self.output.tags.push(tag);
        }

        // the last xref table, from startxref in the final 1024 bytes
        let len = self.file_size.min(1024);
        if !self.raf.seek(self.file_size - len) {
            return -2;
        }
        if self.raf.read(len, &mut buff) as u64 != len {
            return -3;
        }
        let Some(caps) = TRAILER.captures(&buff) else {
            return -4;
        };
        if self.capture.is_none() {
            for line in caps[4].split(|byte| matches!(byte, b'\r' | b'\n')) {
                if let Some(comment) = line.trim_ascii_start().strip_prefix(b"%") {
                    let start = comment.iter().take_while(|&&byte| byte == b'%').count();
                    let xml = comment[start..].trim_ascii_start();
                    if xml.starts_with(b"<seal seal=") {
                        crate::xmp::extract_seal(xml, &mut self.output);
                    }
                }
            }
        }
        let mut space = caps[1].to_vec();
        space.extend_from_slice(&caps[3]);
        let startxref = caps[2].to_vec();
        self.raf.newline = match space
            .iter()
            .position(|&byte| byte == b'\r' || byte == b'\n')
        {
            Some(at) if space[at..].starts_with(b"\r\n") => b"\r\n".to_vec(),
            Some(at) => vec![space[at]],
            None => b"\n".to_vec(),
        };
        if let Some(capture) = &mut self.capture {
            capture.startxref = startxref.clone();
            capture.newline = self.raf.newline.clone();
            capture.has_xref = true;
        }
        let mut main_free = self.capture.is_some();
        let mut queue: VecDeque<(Vec<u8>, &'static str)> = VecDeque::from([(startxref, "Main")]);
        let mut loaded: HashSet<Vec<u8>> = HashSet::new();
        let mut main_dicts: Vec<(Dict, &'static str)> = Vec::new();
        let (mut xref_size, mut dict_size) = (0u64, (0.0f64, "0".to_owned()));
        let mut encrypt: Option<Object> = None;
        let mut id: Option<Vec<u8>> = None;
        'xref: while let Some((offset, kind)) = queue.pop_front() {
            if loaded.contains(&offset) {
                continue;
            }
            let at = object::number(&offset) + self.base as f64;
            if at < 0.0 || !self.raf.seek(at as u64) {
                if loaded.is_empty() {
                    return -5;
                }
                self.warn("Bad offset for secondary xref table".into());
                continue;
            }
            loop {
                if !self.raf.read_line(&mut buff) {
                    if loaded.is_empty() {
                        return -6;
                    }
                    self.warn("Bad offset for secondary xref table".into());
                    continue 'xref;
                }
                if has_text(&buff) {
                    break;
                }
            }
            let mut stream = false;
            if let Some(found) = XREF.find(&buff) {
                buff.drain(..found.end());
                loop {
                    while !has_text(&buff) {
                        if !self.raf.read_line(&mut buff) {
                            return -6;
                        }
                    }
                    if let Some(caps) = TRAILER_WORD.captures(&buff) {
                        let keep = caps.get(1).expect("delimiter").start();
                        buff.drain(..keep);
                        break;
                    }
                    let Some(caps) = SUBSECTION.captures(&buff) else {
                        return -4;
                    };
                    let start = object::number(&caps[1]) as u64;
                    let count = object::number(&caps[2]) as u64;
                    let end = caps.get(0).expect("match").end();
                    buff.drain(..end);
                    let here = self.raf.tell();
                    if !self.raf.seek(here - buff.len() as u64) {
                        return -4;
                    }
                    let mut entry = Vec::new();
                    for index in 0..count {
                        if self.raf.read(20, &mut entry) != 20 {
                            return -6;
                        }
                        let Some(caps) = XREF_ENTRY.captures(&entry) else {
                            return -4;
                        };
                        let number = start + index;
                        xref_size = xref_size.max(number);
                        if !self.xref.dicts.is_empty() {
                            self.locate_any(&number.to_string());
                        }
                        let key = number.to_string();
                        if self.xref.entries.get(&key).is_some_and(Option::is_some) {
                            continue;
                        }
                        let offset = object::number(&caps[1]) as u64;
                        let generation = object::number(&caps[2]) as u64;
                        self.xref.entries.insert(key, Some(XVal::Offset(offset)));
                        if &caps[3] == b"f" {
                            if main_free && let Some(capture) = &mut self.capture {
                                capture.main_free.insert(number, (offset, generation));
                            }
                            continue;
                        }
                        self.xref.entries.insert(
                            format!("{number} {generation} R"),
                            Some(XVal::Offset(offset)),
                        );
                    }
                    buff.clear();
                }
                main_free = false;
            } else if let Some(found) = XREF_STREAM.find(&buff) {
                buff.drain(..found.end());
                stream = true;
            } else {
                if loaded.is_empty() {
                    return -4;
                }
                self.warn("Invalid secondary xref table".into());
                continue;
            }
            let Some(Object::Dict(main)) = object::extract(self, &mut buff, true) else {
                if loaded.is_empty() {
                    return -8;
                }
                self.warn("Error loading secondary dictionary".into());
                continue;
            };
            let mut main = *main;
            if main.truthy("Size") && main.number("Size") > dict_size.0 {
                dict_size = (
                    main.number("Size"),
                    main.get("Size").map(Object::text).unwrap_or_default(),
                );
            }
            if stream {
                let widths = match main.get("W") {
                    Some(Object::Array(items)) => items.clone(),
                    _ => Vec::new(),
                };
                if main.raw_is("Type", b"/XRef")
                    && widths.len() > 2
                    && main.truthy("Size")
                    && self.decode_stream(&mut main)
                {
                    if !main.truthy("Index") {
                        let size = main.get("Size").cloned().unwrap_or(Object::Undef);
                        main.insert(
                            "Index",
                            Object::Array(vec![Object::Raw(b"0".to_vec()), size]),
                        );
                    }
                    main.entry_size = widths.iter().map(|width| width.number() as usize).sum();
                    self.xref.dicts.push(main.clone());
                } else {
                    if loaded.is_empty() {
                        return -9;
                    }
                    self.warn("Invalid xref stream in secondary dictionary".into());
                }
            }
            loaded.insert(offset);
            if let Some(next) = main.get("XRefStm").filter(|value| value.truthy()) {
                queue.push_back((object::unlatin1(&next.text()), "XRefStm"));
            }
            if let Some(found) = main.get("Encrypt").filter(|value| value.truthy()) {
                encrypt = (found.raw() != Some(b"null")).then(|| found.clone());
            }
            if let Some(Object::Array(items)) = main.get("ID")
                && let Some(first) = items.first()
            {
                id = Some(self.read_value(first).scalar());
            }
            if let Some(prev) = main.get("Prev").filter(|value| value.truthy()) {
                queue.push_back((object::unlatin1(&prev.text()), "Prev"));
            }
            main_dicts.push((main, kind));
        }
        if xref_size as f64 > dict_size.0 {
            let message = format!(
                "Objects in xref table ({xref_size}) exceed trailer dictionary Size ({})",
                dict_size.1
            );
            match &mut self.capture {
                Some(capture) => {
                    capture.error.get_or_insert(message);
                }
                None => self.warn(message),
            }
        }
        if let Some(found) = encrypt {
            let found = match found {
                Object::Ref(reference) => self.fetch_object(&reference, "Encrypt"),
                other => Some(other),
            };
            if let Err(message) = self.decrypt_init(found, &id.unwrap_or_default()) {
                self.warn(message.clone());
                if let Some(capture) = &mut self.capture {
                    capture.error.get_or_insert(message);
                }
                return -1;
            }
        }
        for (mut dict, kind) in main_dicts {
            self.process_dict(Table::Main, &mut dict, 0, Some(kind));
        }
        if let Some(message) = self.crypt.as_ref().and_then(|crypt| crypt.error.clone()) {
            self.warn(message.clone());
            if let Some(capture) = &mut self.capture {
                capture.error.get_or_insert(message);
            }
            return -1;
        }
        1
    }

    /// Port of `LocateAnyObject`.
    fn locate_any(&mut self, reference: &str) -> Option<XVal> {
        if let Some(found) = self.xref.entries.get(reference) {
            return found.clone();
        }
        let digits = reference.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        let number: u64 = reference[..digits].parse().ok()?;
        if self
            .xref
            .entries
            .get(&number.to_string())
            .is_some_and(Option::is_some)
        {
            return Some(XVal::Offset(0));
        }
        let mut found = None;
        'dicts: for dict in &self.xref.dicts {
            if number as f64 >= dict.number("Size") {
                continue;
            }
            let Some(Object::Array(index)) = dict.get("Index") else {
                continue;
            };
            let index: Vec<u64> = index.iter().map(|item| item.number() as u64).collect();
            if index.first().is_none_or(|&first| number < first) {
                continue;
            }
            let widths: Vec<usize> = match dict.get("W") {
                Some(Object::Array(items)) => {
                    items.iter().map(|item| item.number() as usize).collect()
                }
                _ => continue,
            };
            let size = dict.entry_size;
            let stream = dict.stream.as_deref().unwrap_or_default();
            let mut total = 0;
            for pair in index.chunks(2) {
                let (start, count) = (pair[0], pair.get(1).copied().unwrap_or(0));
                if number < start {
                    break;
                }
                if number < start + count {
                    let offset = size * (number - start + total) as usize;
                    if offset + size > stream.len() {
                        break;
                    }
                    let mut bytes = stream[offset..offset + size].iter();
                    let mut fields = [0u64; 3];
                    for (slot, field) in fields.iter_mut().enumerate() {
                        let width = widths.get(slot).copied().unwrap_or(0);
                        if width == 0 {
                            *field = u64::from(slot == 0);
                            continue;
                        }
                        for _ in 0..width {
                            *field = (*field << 8) | u64::from(*bytes.next().unwrap_or(&0));
                        }
                    }
                    let mut key = format!("{number} {} R", fields[2]);
                    let value = match fields[0] {
                        1 => Some(XVal::Offset(fields[1])),
                        2 => {
                            key = format!("{number} 0 R");
                            Some(XVal::Stream(format!("I{} {} 0 R", fields[2], fields[1])))
                        }
                        0 => Some(XVal::Offset(0)),
                        _ => None,
                    };
                    found = Some((key, value, fields[1]));
                    break 'dicts;
                }
                total += count;
            }
        }
        let (key, value, second) = found?;
        self.xref.entries.insert(key.clone(), value.clone());
        self.xref
            .entries
            .insert(number.to_string(), Some(XVal::Offset(second)));
        if key == reference {
            value
        } else {
            Some(XVal::Offset(0))
        }
    }

    /// Port of `CheckObject`: the first line of the object's data.
    fn check_object(&mut self, tag: &str, reference: &str, offset: u64) -> Option<Vec<u8>> {
        if !self.raf.seek(offset + self.base) {
            self.warn(format!("Bad {tag} offset"));
            return None;
        }
        let object = reference.replacen('R', "obj", 1);
        let mut data = Vec::new();
        let mut more = Vec::new();
        loop {
            if !self.raf.read_line(&mut data) {
                self.warn(format!("Error reading {tag} data"));
                return None;
            }
            if data.starts_with(object.as_bytes()) {
                data.drain(..object.len());
                break;
            }
            if data.iter().all(|&byte| object::is_space(byte)) && !data.is_empty() {
                continue;
            }
            static PARTIAL: LazyLock<Regex> =
                LazyLock::new(|| Regex::new(r"(?-u)^\d+(\s+\d+)?\s*$").expect("regex"));
            while PARTIAL.is_match(&data) {
                if !self.raf.read_line(&mut more) {
                    break;
                }
                data.extend_from_slice(&more);
            }
            let pattern = object
                .split(' ')
                .map(regex::escape)
                .collect::<Vec<_>>()
                .join(r"\s+");
            let found = Regex::new(&format!("(?-u){pattern}"))
                .ok()
                .and_then(|re| re.find(&data).map(|found| found.range()));
            let Some(range) = found else {
                let mut name = tag.to_owned();
                if let Some(first) = name.get(..1) {
                    name = first.to_ascii_uppercase() + &name[1..];
                }
                self.warn(format!(
                    "{name} object ({object}) not found at offset {offset}"
                ));
                return None;
            };
            data.drain(range);
            break;
        }
        loop {
            let comment = data
                .iter()
                .position(|&byte| !object::is_space(byte))
                .is_some_and(|at| data[at] == b'%');
            if has_text(&data) && !comment {
                return Some(data);
            }
            if !self.raf.read_line(&mut data) {
                self.warn(format!("Error reading {tag} data"));
                return None;
            }
        }
    }

    /// Port of `FetchObject`.
    fn fetch_object(&mut self, reference: &str, tag: &str) -> Option<Object> {
        self.last_fetched = Some(reference.to_owned());
        let offset = self.locate_any(reference);
        self.last_offset = offset.clone();
        let offset = match offset {
            None => {
                self.warn(format!("Bad {tag} reference"));
                return None;
            }
            Some(found) if !found.truthy() => return None,
            Some(found) => found,
        };
        let offset = match offset {
            XVal::Stream(text) => return self.fetch_from_stream(reference, &text, tag),
            XVal::Offset(offset) => offset,
        };
        let mut data = self.check_object(tag, reference, offset)?;
        object::extract(self, &mut data, true)
    }

    fn fetch_from_stream(&mut self, reference: &str, text: &str, tag: &str) -> Option<Object> {
        let (index, stream_ref) = text.strip_prefix('I')?.split_once(' ')?;
        let index: usize = index.parse().ok()?;
        let number: f64 = reference.split(' ').next()?.parse().ok()?;
        let stream_ref = stream_ref.to_owned();
        if !matches!(self.stream_objs.get(&stream_ref), Some(Some(_))) {
            if self.stream_objs.contains_key(&stream_ref) {
                return None;
            }
            self.stream_objs.insert(stream_ref.clone(), None);
            let Some(Object::Dict(dict)) = self.fetch_object(&stream_ref, tag) else {
                return None;
            };
            let mut dict = *dict;
            if !dict.truthy("First") || !dict.truthy("N") {
                return None;
            }
            if !self.decode_stream(&mut dict) {
                return None;
            }
            let count = dict.number("N") as usize * 2;
            let stream = dict.stream.clone().unwrap_or_default();
            let mut table = awk_split(&stream, count);
            if table.len() != count {
                return None;
            }
            let first = (dict.number("First") as usize).min(stream.len());
            dict.stream = Some(stream[first..].to_vec());
            if let Some(last) = table.last_mut() {
                let digits = last.iter().take_while(|byte| byte.is_ascii_digit()).count();
                if digits > 0 {
                    last.truncate(digits);
                }
            }
            let table: Vec<String> = table.iter().map(|item| latin1(item)).collect();
            dict.order.push("_table".into());
            dict.entries.insert(
                "_table".into(),
                Object::Array(
                    table
                        .into_iter()
                        .map(|item| Object::Raw(item.into_bytes()))
                        .collect(),
                ),
            );
            self.stream_objs.insert(stream_ref.clone(), Some(dict));
        }
        let dict = self.stream_objs.get(&stream_ref)?.as_ref()?;
        let Some(Object::Array(table)) = dict.get("_table") else {
            return None;
        };
        let at = 2 * index;
        if (index as f64) >= dict.number("N")
            || table.get(at).is_none_or(|item| item.number() != number)
        {
            self.warn(format!("Bad index for stream object {tag}"));
            return None;
        }
        let stream = dict.stream.as_deref().unwrap_or_default();
        let offset = table.get(at + 1).map_or(0.0, Object::number) as usize;
        let end = table
            .get(at + 3)
            .filter(|item| item.truthy())
            .map_or(stream.len(), |item| item.number() as usize);
        let mut data = stream
            .get(offset.min(stream.len())..end.clamp(offset.min(stream.len()), stream.len()))
            .unwrap_or_default()
            .to_vec();
        if self.crypt_stream {
            self.last_fetched = None;
        }
        object::extract(self, &mut data, false)
    }

    /// Port of `CryptStream`.
    fn crypt_stream_dict(&mut self, dict: &mut Dict, extension: Option<String>) {
        if !self.crypt_stream {
            return;
        }
        let kind = dict.raw("Type").unwrap_or_default().to_vec();
        match &mut self.crypt {
            Some(crypt) if kind != b"/XRef" && (crypt.meta || kind != b"/Metadata") => {
                let encrypt = dict.decrypted == Some(true);
                if let Some(extension) = extension {
                    let stream = dict.stream.get_or_insert_with(Vec::new);
                    crypt.apply(stream, &extension, encrypt);
                }
                dict.decrypted = if dict.decrypted == Some(true) {
                    None
                } else {
                    Some(true)
                };
            }
            _ => dict.decrypted = Some(false),
        }
    }

    /// Port of `DecodeStream`.
    fn decode_stream(&mut self, dict: &mut Dict) -> bool {
        if !dict.stream_truthy() {
            return false;
        }
        let filters: Vec<Object> = match dict.get("Filter") {
            Some(Object::Array(items)) => items.clone(),
            Some(Object::Undef) | None => Vec::new(),
            Some(other) => vec![other.clone()],
        };
        const SUPPORTED: [&[u8]; 8] = [
            b"/FlateDecode",
            b"/Crypt",
            b"/Identity",
            b"/DCTDecode",
            b"/JPXDecode",
            b"/LZWDecode",
            b"/ASCIIHexDecode",
            b"/ASCII85Decode",
        ];
        for filter in &filters {
            if !filter.raw().is_some_and(|raw| SUPPORTED.contains(&raw)) {
                self.warn(format!("Unsupported Filter {}", filter.text()));
                return false;
            }
        }
        if dict.decrypted.is_none() && filters.first().and_then(Object::raw) != Some(b"/Crypt") {
            let extension = self.last_fetched.clone();
            self.crypt_stream_dict(dict, extension);
        }
        if !dict.truthy("Filter") {
            return true;
        }
        if dict.filtered {
            return false;
        }
        dict.filtered = true;
        let parms: Vec<Object> = match dict.get("DecodeParms") {
            Some(Object::Array(items)) => items.clone(),
            other => vec![other.cloned().unwrap_or(Object::Undef)],
        };
        for (index, filter) in filters.iter().enumerate() {
            let parms = parms.get(index).and_then(Object::dict);
            let stream = dict.stream.clone().unwrap_or_default();
            match filter.raw().unwrap_or_default() {
                b"/FlateDecode" => {
                    let predictor = parms
                        .and_then(|parms| parms.raw("Predictor"))
                        .map(<[u8]>::to_vec);
                    if let Some(predictor) = &predictor
                        && object::truthy(predictor)
                        && predictor != b"1"
                        && predictor != b"12"
                    {
                        self.warn(format!(
                            "FlateDecode Predictor {} currently not supported",
                            latin1(predictor)
                        ));
                        return false;
                    }
                    let Some(mut data) = filter::inflate(&stream) else {
                        self.warn("Error inflating stream".into());
                        return false;
                    };
                    if predictor.as_deref() == Some(b"12") {
                        let columns = parms.map_or(0.0, |parms| parms.number("Columns"));
                        if !parms.is_some_and(|parms| parms.truthy("Columns")) {
                            self.warn("No Columns for decoding stream".into());
                            return false;
                        }
                        match filter::undo_up(&data, columns as usize) {
                            Ok(decoded) => data = decoded,
                            Err(message) => {
                                self.warn(message);
                                return false;
                            }
                        }
                    }
                    dict.stream = Some(data);
                }
                b"/Crypt" => {
                    if dict.decrypted.is_some() {
                        continue;
                    }
                    let Some(parms) = parms else {
                        continue;
                    };
                    let Some(name) = parms.get("Name") else {
                        continue;
                    };
                    if name.raw() != Some(b"StdCF") {
                        self.warn(format!("Unsupported Crypt Filter {}", name.text()));
                        return false;
                    }
                    let Some(crypt) = &mut self.crypt else {
                        self.warn("Missing Encrypt StdCF entry".into());
                        return false;
                    };
                    let mut data = stream;
                    crypt.apply(&mut data, "none", false);
                    dict.stream = Some(data);
                    dict.decrypted = Some(self.crypt_stream);
                }
                b"/LZWDecode" => {
                    if let Some(parms) = parms {
                        if parms.truthy("Predictor") {
                            let text = parms.get("Predictor").map(Object::text).unwrap_or_default();
                            self.warn(format!(
                                "LZWDecode Predictor {text} currently not supported"
                            ));
                            return false;
                        }
                        if parms.truthy("EarlyChange") {
                            self.warn("LZWDecode EarlyChange currently not supported".into());
                            return false;
                        }
                    }
                    let Some(data) = filter::lzw(&stream) else {
                        self.warn("LZW decompress error".into());
                        return false;
                    };
                    dict.stream = Some(data);
                }
                b"/ASCIIHexDecode" => dict.stream = Some(filter::ascii_hex(&stream)),
                b"/ASCII85Decode" => {
                    let (data, error) = filter::ascii85(&stream);
                    if let Some(error) = error {
                        self.warn(format!("ASCII85Decode error {error}"));
                    }
                    dict.stream = Some(data);
                }
                _ => {}
            }
        }
        true
    }

    /// Port of `ReadPDFValue`.
    fn read_value(&mut self, value: &Object) -> PdfValue {
        match value {
            Object::Undef => PdfValue::Undef,
            Object::Array(items) => {
                PdfValue::Array(items.iter().map(|item| self.read_value(item)).collect())
            }
            Object::Raw(raw) => {
                let version = self.version;
                let extension = self.last_fetched.clone();
                let crypt_string = self.crypt_string;
                let crypt = &mut self.crypt;
                PdfValue::Scalar(object::read_value(raw, version, &mut |data| {
                    if crypt_string
                        && let (Some(crypt), Some(extension)) =
                            (crypt.as_mut(), extension.as_deref())
                    {
                        crypt.apply(data, extension, false);
                    }
                }))
            }
            Object::Ref(_) | Object::Dict(_) => PdfValue::Other,
        }
    }

    /// Port of `DecryptInit`.
    fn decrypt_init(&mut self, encrypt: Option<Object>, id: &[u8]) -> Result<(), String> {
        let Some(Object::Dict(encrypt)) = encrypt else {
            return Err("Error loading Encrypt object".into());
        };
        let filter = encrypt
            .raw("Filter")
            .filter(|raw| object::truthy(raw))
            .and_then(|raw| raw.strip_prefix(b"/"))
            .ok_or("Encrypt dictionary has no Filter!")?;
        let filter = latin1(filter);
        let text = |key: &str, default: &str| {
            encrypt
                .get(key)
                .filter(|value| value.truthy())
                .map_or_else(|| default.to_owned(), Object::text)
        };
        let (version, revision) = (text("V", "0"), text("R", "0"));
        let mut name = format!("{filter} V{version}");
        if filter == "Standard" {
            name.push_str(&format!(".{revision}"));
        }
        if let Some(sub) = encrypt.raw("SubFilter").filter(|raw| object::truthy(raw))
            && let Some(rest) = sub.strip_prefix(b"/")
        {
            name.push_str(&format!(" ({})", latin1(rest)));
        }
        if filter == "Standard" {
            name.push_str(&format!(" ({}-bit)", text("Length", "40")));
        }
        self.output
            .tags
            .push(Tag::new(Group::Pdf, "Encryption", Value::Text(name)));
        if filter != "Standard" {
            return Err(format!(
                "Encryption filter {filter} currently not supported"
            ));
        }
        if encrypt
            .get("R")
            .is_none_or(|value| matches!(value, Object::Undef))
        {
            return Err("Standard security handler missing revision".into());
        }
        if !(encrypt.truthy("O") && encrypt.truthy("P") && encrypt.truthy("U")) {
            return Err("Incomplete Encrypt specification".into());
        }
        let (v, r) = (
            object::number(version.as_bytes()),
            object::number(revision.as_bytes()),
        );
        if object::number(format!("{version}.{revision}").as_bytes()) >= 5.6 {
            self.warn("[minor] Decryption is very slow for encryption V5.6 or higher".into());
        }
        let permissions = encrypt.number("P") as i64;
        let mut tag = Tag::new(
            Group::Pdf,
            "UserAccess",
            Value::Text((permissions & 0x0f3c).to_string()),
        );
        tag.display = Some(user_access(permissions & 0x0f3c));
        self.output.tags.push(tag);
        let (mut aes_v2, mut aes_v3) = (false, false);
        let (mut owner_key, mut user_key) = (None, None);
        if v == 1.0 || v == 2.0 {
            self.crypt_string = true;
            self.crypt_stream = true;
        } else if v == 4.0 || v == 5.0 {
            for key in ["StrF", "StmF"] {
                let value = encrypt
                    .raw(key)
                    .filter(|raw| object::truthy(raw) && *raw != b"/Identity");
                if let Some(value) = value
                    && value != b"/StdCF"
                {
                    return Err(format!("Unsupported {key} encryption {}", latin1(value)));
                }
                if key == "StrF" {
                    self.crypt_string = value.is_some();
                } else {
                    self.crypt_stream = value.is_some();
                }
            }
            if self.crypt_string || self.crypt_stream {
                let method = encrypt
                    .get("CF")
                    .and_then(Object::dict)
                    .and_then(|cf| cf.get("StdCF"))
                    .and_then(Object::dict)
                    .and_then(|std| std.get("CFM"))
                    .filter(|value| value.truthy())
                    .ok_or("Missing or invalid Encrypt StdCF entry")?;
                match method.raw().unwrap_or_default() {
                    b"/V2" => {}
                    b"/AESV2" => aes_v2 = true,
                    b"/AESV3" => aes_v3 = true,
                    _ => return Err(format!("Unsupported encryption method {}", method.text())),
                }
            }
            if v == 5.0 {
                let mut keys = Vec::new();
                for key in ["OE", "UE"] {
                    let Some(value) = encrypt.get(key).filter(|value| value.truthy()).cloned()
                    else {
                        return Err(format!("Missing Encrypt {key} entry"));
                    };
                    let value = self.read_value(&value).scalar();
                    if value.len() != 32 {
                        return Err(format!("Invalid Encrypt {key} entry"));
                    }
                    keys.push(value);
                }
                user_key = keys.pop();
                owner_key = keys.pop();
            }
        } else {
            return Err(format!(
                "Encryption version {version} currently not supported"
            ));
        }
        if !object::truthy(id) {
            return Err("Can't decrypt (no document ID)".into());
        }
        let owner = encrypt.get("O").cloned().unwrap_or(Object::Undef);
        let owner = self.read_value(&owner).scalar();
        let user = encrypt.get("U").cloned().unwrap_or(Object::Undef);
        let user = self.read_value(&user).scalar();
        let meta = v < 4.0
            || !encrypt.truthy("EncryptMetadata")
            || !encrypt
                .get("EncryptMetadata")
                .map(Object::text)
                .unwrap_or_default()
                .to_ascii_lowercase()
                .contains("false");
        let settings = crypt::Encrypt {
            version: v as u32,
            revision: r as u32,
            length: if encrypt.truthy("Length") {
                encrypt.number("Length")
            } else {
                40.0
            },
            permissions,
            owner: &owner,
            user: &user,
            owner_key: owner_key.as_deref(),
            user_key: user_key.as_deref(),
            aes_v2,
            aes_v3,
            meta,
        };
        self.crypt = Some(crypt::init(&settings, id)?);
        Ok(())
    }

    /// Port of `ProcessDict` without the verbose and embedded paths.
    fn process_dict(&mut self, table: Table, dict: &mut Dict, nesting: usize, kind: Option<&str>) {
        let nesting = nesting + 1;
        if nesting > 50 {
            self.warn("Nesting too deep (directory ignored)".into());
            return;
        }
        let slot = self.capture.as_ref().and_then(|capture| {
            let names: &[&str] = match table {
                Table::Main => &["Main", "Prev"],
                Table::Info => &["Info"],
                Table::Root => &["Root"],
                _ => &[],
            };
            names.iter().copied().find(|&name| {
                let taken = match name {
                    "Main" => capture.main.is_some(),
                    "Prev" => capture.prev.is_some(),
                    "Info" => capture.info.is_some(),
                    _ => capture.root.is_some(),
                };
                !taken && kind.is_none_or(|kind| kind == name)
            })
        });
        // reserve the slot now, as the reference stores the hash first
        if let Some(name) = slot {
            self.store_capture(name, Dict::default());
        }
        for id in dict.order.clone() {
            let value = dict.entries.get(&id).cloned().unwrap_or(Object::Undef);
            let entry = match entry(table, &id) {
                Some(Entry::Skip) => None,
                Some(found) => Some(found),
                None if table == Table::Info => Some(Entry::Tag(TagDef {
                    name: "",
                    list: false,
                    date: false,
                    conv: Conv::None,
                })),
                None => None,
            };
            let Some(entry) = entry else {
                continue;
            };
            match entry {
                Entry::Sub {
                    table: sub_table,
                    ignore_duplicates,
                    convert_to_dict,
                } => self.process_sub(
                    &id,
                    value,
                    sub_table,
                    ignore_duplicates,
                    convert_to_dict,
                    nesting,
                ),
                Entry::Tag(def) => {
                    let name = if def.name.is_empty() {
                        new_tag_name(&id)
                    } else {
                        def.name.to_owned()
                    };
                    self.process_value(table, dict, &id, &name, def, value);
                }
                Entry::Skip => {}
            }
        }
        if let Some(name) = slot {
            self.store_capture(name, dict.clone());
        }
        self.process_stream(table, dict);
    }

    fn store_capture(&mut self, name: &str, dict: Dict) {
        if let Some(capture) = &mut self.capture {
            let slot = match name {
                "Main" => &mut capture.main,
                "Prev" => &mut capture.prev,
                "Info" => &mut capture.info,
                _ => &mut capture.root,
            };
            *slot = Some(dict);
        }
    }

    fn process_sub(
        &mut self,
        id: &str,
        value: Object,
        table: Table,
        ignore_duplicates: bool,
        convert_to_dict: bool,
        nesting: usize,
    ) {
        if table == Table::Illustrator {
            // the reference's condition makes this an Illustrator file
            self.illustrator();
        }
        let subs = match value {
            Object::Array(items)
                if convert_to_dict
                    && items.len() == 2
                    && matches!(items[0], Object::Raw(_) | Object::Undef) =>
            {
                let key = items[0].text();
                let key = key.strip_prefix('/').unwrap_or(&key).to_owned();
                let mut dict = Dict::default();
                dict.order.push(key.clone());
                dict.entries.insert(key, items[1].clone());
                vec![Object::Dict(Box::new(dict))]
            }
            Object::Array(items) => items,
            other => vec![other],
        };
        for sub in subs {
            if !sub.truthy() {
                break;
            }
            let previous = self.last_fetched.clone();
            let sub = match sub {
                Object::Ref(reference) => {
                    if self.fetched.contains(&reference) {
                        continue;
                    }
                    if ignore_duplicates {
                        if self.processed_info {
                            self.warn(format!("[Minor] Ignored duplicate {id} dictionary"));
                            continue;
                        }
                        self.processed_info = true;
                    }
                    self.fetched.insert(reference.clone());
                    match self.fetch_object(&reference, id) {
                        Some(found) => found,
                        None => {
                            if self.last_offset.is_none() {
                                self.warn(format!("Error reading {id} object ({reference})"));
                            }
                            continue;
                        }
                    }
                }
                other => other,
            };
            let mut sub = match sub {
                Object::Array(mut items) => {
                    if items.len() < 2 {
                        continue;
                    }
                    let mut dict = Dict::default();
                    while items.len() >= 2 {
                        let key = items.remove(0).text();
                        let key = key.strip_prefix('/').unwrap_or(&key).to_owned();
                        let value = items.remove(0);
                        dict.order.push(key.clone());
                        dict.entries.insert(key, value);
                    }
                    dict
                }
                Object::Dict(dict) => *dict,
                _ => continue,
            };
            if self.last_fetched.is_none() {
                sub.need_crypt
                    .get_or_insert_with(BTreeMap::new)
                    .insert("*".into(), true);
            }
            match table {
                Table::AcroForm => {
                    let xfa = if sub.truthy("XFA") { "true" } else { "false" };
                    let mut tag = Tag::new(Group::Pdf, "HasXFA", Value::Text(xfa.into()));
                    tag.display = print(Conv::YesNo, xfa);
                    self.output.tags.push(tag);
                }
                Table::Af => {
                    self.af_relationship = sub
                        .get("AFRelationship")
                        .filter(|value| value.truthy())
                        .map(|value| object::unlatin1(&value.text()))
                        .unwrap_or_default();
                    if self.af_relationship == b"/C2PA_Manifest" {
                        self.process_dict(table, &mut sub, nesting, None);
                    }
                }
                _ => self.process_dict(table, &mut sub, nesting, None),
            }
            self.last_fetched = previous;
        }
    }

    fn illustrator(&mut self) {
        if self
            .output
            .tags
            .first()
            .is_some_and(|tag| tag.value() != &Value::from("AI"))
        {
            let file = super::blocks::file("AI", "AI", "application/vnd.adobe.illustrator");
            self.output.tags.splice(0..3, file.tags);
        }
    }

    fn process_value(
        &mut self,
        table: Table,
        dict: &mut Dict,
        id: &str,
        name: &str,
        def: TagDef,
        value: Object,
    ) {
        let value = match value {
            Object::Ref(reference) => {
                let previous = self.last_fetched.clone();
                let Some(found) = self.fetch_object(&reference, id) else {
                    return;
                };
                let found = self.read_value(&found);
                if self.crypt_string {
                    let need = self.last_fetched.is_none();
                    dict.need_crypt
                        .get_or_insert_with(BTreeMap::new)
                        .insert(id.to_owned(), need);
                }
                self.last_fetched = previous;
                found
            }
            other => self.read_value(&other),
        };
        match value {
            PdfValue::Array(items) => {
                let mut fresh = true;
                for item in items {
                    if let PdfValue::Scalar(item) = item {
                        self.found(table, id, name, def, latin1(&item), fresh);
                        fresh = false;
                    }
                }
            }
            PdfValue::Scalar(raw) => {
                let mut text = latin1(&raw);
                if def.date {
                    text = convert_date(&text);
                }
                let text = if text
                    .chars()
                    .any(|ch| ('\u{18}'..='\u{1f}').contains(&ch) || ch >= '\u{80}')
                {
                    decode_text(&object::unlatin1(&text))
                } else {
                    text
                };
                if def.list {
                    for item in split_list(&text) {
                        self.found(table, id, name, def, item, false);
                    }
                } else {
                    self.found(table, id, name, def, text, false);
                }
            }
            PdfValue::Undef | PdfValue::Other => {}
        }
    }

    fn process_stream(&mut self, table: Table, dict: &mut Dict) {
        if !dict.stream_truthy() {
            return;
        }
        let mut id = "_stream".to_owned();
        if let Some(subtype) = dict.get("Subtype").filter(|value| value.truthy()) {
            let text = subtype.text() + &id;
            id = text.strip_prefix('/').unwrap_or(&text).to_owned();
        }
        let Some(kind) = stream_entry(table, &id) else {
            return;
        };
        if kind == StreamKind::Jumbf && self.af_relationship != b"/C2PA_Manifest" {
            return;
        }
        if self.capture.is_none()
            && let Some(crypt) = &self.crypt
            && (crypt.aes_v2()
                || (crypt.aes_v3 && dict.truthy("Length") && dict.number("Length") > 10000.0))
            && dict.decrypted != Some(true)
            && (!dict.raw_is("Type", b"/Metadata") || dict.number("Length") > 100000.0)
        {
            self.warn(format!(
                "[Minor] Skipping large AES-encrypted {}",
                kind.name()
            ));
            return;
        }
        if !self.decode_stream(dict) {
            return;
        }
        let data = dict.stream.clone().unwrap_or_default();
        let messages = match kind {
            StreamKind::Xmp => {
                if let Some(capture) = &mut self.capture {
                    capture.xmp.push(data.clone());
                }
                crate::xmp::extract(&data, &mut self.output)
            }
            StreamKind::Icc => {
                crate::icc::extract(&data, &mut self.output, self.options.unknown_tags)
            }
            StreamKind::Photoshop => {
                crate::photoshop::extract(&data, false, &mut self.output, self.options)
            }
            StreamKind::PostScript => {
                if super::postscript::extract(&data, &mut self.output, self.options) {
                    Vec::new()
                } else {
                    vec![format!("Error processing {} information", kind.name())]
                }
            }
            StreamKind::Jumbf => {
                let mut documents = 0;
                super::jumbf::extract(&data, 0, &mut documents, &mut self.output, self.options);
                Vec::new()
            }
        };
        for message in messages {
            self.warn(message);
        }
    }
}

impl PdfValue {
    fn scalar(self) -> Vec<u8> {
        match self {
            Self::Scalar(raw) => raw,
            _ => Vec::new(),
        }
    }
}

/// Perl's `split ' ', $text, $limit`.
fn awk_split(data: &[u8], limit: usize) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < data.len() && object::is_space(data[at]) {
        at += 1;
    }
    while at < data.len() {
        if out.len() + 1 == limit {
            out.push(data[at..].to_vec());
            return out;
        }
        let end = data[at..]
            .iter()
            .position(|&byte| object::is_space(byte))
            .map_or(data.len(), |offset| at + offset);
        out.push(data[at..end].to_vec());
        at = end;
        while at < data.len() && object::is_space(data[at]) {
            at += 1;
        }
    }
    out
}

/// Reads a PDF for writing, like `WritePDF`'s capture of the reference.
fn capture(
    input: &mut dyn Source,
    options: &ReadOptions,
) -> (Metadata, Capture, f64, Option<Crypt>, XRef) {
    let mut reader = Reader::run(input, options, true);
    let capture = reader.capture.take().unwrap_or_default();
    (
        reader.output,
        capture,
        reader.doc_version.0,
        reader.crypt,
        reader.xref,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_unknown_info_entries() {
        assert_eq!(new_tag_name("company"), "Company");
        assert_eq!(new_tag_name("my#20key"), "MyKey");
        assert_eq!(new_tag_name("AAPL:Other"), "AAPL_Other");
    }

    #[test]
    fn converts_dates() {
        assert_eq!(
            convert_date("D:20050718143045-04'00'"),
            "2005:07:18 14:30:45-04:00"
        );
        assert_eq!(convert_date("D:2005"), "2005:01:01 00:00:00");
        assert_eq!(convert_date("D:20050718143045Z"), "2005:07:18 14:30:45Z");
    }

    #[test]
    fn splits_lists_like_the_reference() {
        assert_eq!(split_list("a, b,c"), ["a", "b", "c"]);
        assert_eq!(split_list("a;b, c;"), ["a", "b, c"]);
        assert_eq!(split_list(" a  b "), ["a", "b"]);
    }
}
