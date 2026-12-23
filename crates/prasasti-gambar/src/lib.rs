//! Native still-image and sidecar metadata reading and editing.

#[cfg(test)]
/// Reads a file when the test runs, so that it is not built into the program.
/// The path is relative to the crate.
macro_rules! fixture {
    ($path:literal) => {
        &*std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/", $path))
            .unwrap()
            .leak()
    };
}

mod exif;
mod filesystem;
mod formats;
mod geolocation;
mod icc;
mod iptc;
mod makernotes;
mod metadata;
mod number;
mod photoshop;
mod shift;
mod xmp;

use formats::{
    flif, gif, heif, indesign, jpeg, jpeg2000, mie, mrw, netpbm, pdf, png, postscript, psd, raster,
    sidecar, tiff, webp,
};
use std::fmt;
use std::fs::File;
use std::io::{self, Cursor, Read, Seek, Write};
use std::path::{Path, PathBuf};

pub use filesystem::{
    BackupPolicy, BatchItem, DestinationPolicy, PathOptions, SymlinkPolicy, read_batch,
    rewrite_batch, rewrite_batch_with, rewrite_path, rewrite_path_options, rewrite_path_with,
    rewrite_path_with_options,
};
pub use geolocation::{GeolocationDatabase, GeolocationMatch};
pub use metadata::{
    ByteOrder, Diagnostic, Group, Metadata, Rational, Tag, TagId, TagSelector, Value,
};

/// An input, metadata, or output failure.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    Io(io::Error),
    UnsupportedFormat,
    InvalidContainer(&'static str),
    InvalidJpeg(&'static str),
    InvalidExif(&'static str),
    UnsupportedTag(TagSelector),
    InvalidValue {
        tag: TagSelector,
        reason: &'static str,
    },
    LimitExceeded(&'static str),
    UnsafeRewrite(&'static str),
    ExifTooLarge,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => error.fmt(f),
            Self::UnsupportedFormat => f.write_str("unsupported file format"),
            Self::InvalidContainer(reason) => write!(f, "invalid container: {reason}"),
            Self::InvalidJpeg(reason) => write!(f, "invalid JPEG: {reason}"),
            Self::InvalidExif(reason) => write!(f, "invalid EXIF: {reason}"),
            Self::UnsupportedTag(tag) => write!(f, "unsupported metadata edit for {tag}"),
            Self::InvalidValue { tag, reason } => write!(f, "invalid value for {tag}: {reason}"),
            Self::LimitExceeded(resource) => write!(f, "limit exceeded for {resource}"),
            Self::UnsafeRewrite(reason) => write!(f, "cannot safely rewrite file: {reason}"),
            Self::ExifTooLarge => f.write_str("EXIF exceeds the 4 GiB TIFF offset limit"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct ReadOptions {
    /// Expose unrecognized tags and extract previews from PICT opcodes.
    pub unknown_tags: bool,
    /// Include filesystem pseudo-tags when reading from a path.
    pub filesystem_tags: bool,
    /// Return complete XML boxes in JPEG 2000 metadata.
    pub extract_xml_blocks: bool,
    /// Include the raw JUMBF box from JPEG, GIF, PNG and WebP.
    pub extract_jumbf_blocks: bool,
    /// Include the original GeoTIFF directory and parameter blocks.
    pub extract_geo_tiff_blocks: bool,
    /// Include metadata from every part of a multipart OpenEXR image.
    pub extract_exr_parts: bool,
    /// Read extended metadata for every frame in an MRC image.
    pub extract_mrc_frames: bool,
    /// Include structured XISF tags alongside their flattened properties.
    pub extract_xisf_structures: bool,
    /// Optional path to an ExifTool `Geolocation.dat` database for GPS lookup.
    pub geolocation_database: Option<PathBuf>,
    /// Maximum metadata bytes read, including decoded compressed metadata.
    pub max_metadata_bytes: u64,
}

impl Default for ReadOptions {
    fn default() -> Self {
        Self {
            unknown_tags: false,
            filesystem_tags: false,
            extract_xml_blocks: false,
            extract_jumbf_blocks: false,
            extract_geo_tiff_blocks: false,
            extract_exr_parts: false,
            extract_mrc_frames: false,
            extract_xisf_structures: false,
            geolocation_database: None,
            max_metadata_bytes: 16 * 1024 * 1024,
        }
    }
}

/// The first bytes of the input, to tell the formats apart.
fn head(input: &mut (impl Read + Seek)) -> Result<[u8; 40], Error> {
    input.rewind()?;
    let mut head = [0; 40];
    let mut read = 0;
    while read < head.len() {
        let count = input.read(&mut head[read..])?;
        if count == 0 {
            break;
        }
        read += count;
    }
    input.rewind()?;
    Ok(head)
}

/// Reads metadata from the start of a seekable still image or sidecar.
pub fn read(input: &mut (impl Read + Seek), options: &ReadOptions) -> Result<Metadata, Error> {
    read_with_extension(input, options, None)
}

fn read_with_extension(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
    extension: Option<&str>,
) -> Result<Metadata, Error> {
    let mut metadata = read_format(input, options, extension)?;
    makernotes::original_decision_data(input, &mut metadata)?;
    if let Some(db_path) = &options.geolocation_database {
        let database = GeolocationDatabase::from_path(db_path)?;
        geolocation::enrich(&mut metadata, &database);
    }
    fold_warnings(&mut metadata);
    Ok(metadata)
}

/// Keeps each warning once, counted as the reference does: " [x3]".
fn fold_warnings(metadata: &mut Metadata) {
    let mut counts = std::collections::HashMap::<String, usize>::new();
    metadata.diagnostics.retain(|diagnostic| {
        let count = counts.entry(diagnostic.message.clone()).or_default();
        *count += 1;
        *count == 1
    });
    for diagnostic in &mut metadata.diagnostics {
        let count = counts[&diagnostic.message];
        if count > 1 {
            diagnostic.message = format!("{} [x{count}]", diagnostic.message);
        }
    }
}

fn read_format(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
    extension: Option<&str>,
) -> Result<Metadata, Error> {
    let head = head(input)?;
    if jpeg::detect(&head) {
        jpeg::read(input, options)
    } else if sidecar::detect_exif(&head) {
        sidecar::read_exif(input, options)
    } else if sidecar::detect_icc(&head) {
        sidecar::read_icc(input, options)
    } else if tiff::detect(&head) {
        tiff::read(input, options, extension)
    } else if heif::detect(&head) {
        heif::read(input, options)
    } else if jpeg2000::detect(&head) {
        jpeg2000::read(input, options)
    } else if gif::detect(&head) {
        gif::read(input, options)
    } else if png::detect(&head) {
        png::read(input, options)
    } else if webp::detect(&head) {
        webp::read(input, options)
    } else if netpbm::detect(&head) {
        netpbm::read(input, options)
    } else if flif::detect(&head) {
        flif::read(input, options)
    } else if psd::detect(&head) {
        psd::read(input, options)
    } else if mie::detect(&head) {
        mie::read(input, options)
    } else if indesign::detect(&head) {
        indesign::read(input, options)
    } else if pdf::detect(&head) {
        pdf::read(input, options)
    } else if postscript::detect(&head) {
        postscript::read(input, options)
    } else if let Some(format) = raster::detect(input, &head)? {
        raster::read(format, input, options, extension)
    } else {
        sidecar::read(input, options, extension)
    }
}

pub fn read_bytes(bytes: &[u8], options: &ReadOptions) -> Result<Metadata, Error> {
    read(&mut Cursor::new(bytes), options)
}

pub fn read_path(path: impl AsRef<Path>, options: &ReadOptions) -> Result<Metadata, Error> {
    let path = path.as_ref();
    let extension = path.extension().and_then(|extension| extension.to_str());
    let mut file = File::open(path)?;
    let stat = options
        .filesystem_tags
        .then(|| file.metadata())
        .transpose()?;
    let mut metadata = read_with_extension(&mut file, options, extension)?;
    if let Some(extension) = extension {
        tiff::photo_alias(&mut metadata, extension);
        jpeg::photo_alias(&mut metadata, extension);
        psd::template_alias(&mut metadata, extension);
        sidecar::nikon_alias(&mut metadata, extension);
        pdf::illustrator_alias(&mut metadata, extension);
    }
    if let Some(stat) = stat {
        filesystem::add_tags(&mut metadata, path, &stat);
    }
    Ok(metadata)
}

#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Edit {
    Set(TagSelector, Value),
    Remove(TagSelector),
    /// Appends items to a list, keeping the existing ones (the reference's
    /// `-TAG+=VALUE`). For a single value, adds a number or shifts a date or
    /// time.
    AddItems(TagSelector, Value),
    /// Removes the existing items equal to the value, or a single-value tag
    /// holding it (`-TAG-=VALUE`). A `Set` of the same tag then fills the
    /// place of the first removed item; it creates a missing XMP tag but not
    /// a missing IPTC one. For a
    /// single date or time, subtracts the shift instead.
    RemoveItems(TagSelector, Value),
    /// Removes EXIF. In a standalone classic TIFF image, only ExifIFD directories
    /// are removed because the image itself is stored in the other IFDs.
    ClearExif,
    /// Removes all writable metadata from the file (like `exiftool -all=`).
    ClearAll,
    /// Removes all writable metadata except the selected blocks or tags
    /// (like `exiftool -all= -tagsfromfile @ -<TAG>`).
    ClearExcept(Vec<TagSelector>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum KeepBlock {
    Iptc,
    Icc,
    Xmp,
    Photoshop,
    Jfif,
    Mpf,
    Jumbf,
    Trailer,
    Mie,
    Soft,
    PngText,
    GifComment,
    Jp2Xml,
}

pub(crate) fn keep_block_for(selector: &TagSelector) -> Option<KeepBlock> {
    if icc::writes(selector)
        || (selector.name.eq_ignore_ascii_case("All")
            && selector
                .group
                .is_some_and(|group| group.family() == "ICC_Profile"))
    {
        return Some(KeepBlock::Icc);
    }
    if !selector.name.eq_ignore_ascii_case("All") {
        return None;
    }
    match selector.group? {
        Group::Xmp => Some(KeepBlock::Xmp),
        Group::Iptc => Some(KeepBlock::Iptc),
        Group::Photoshop => Some(KeepBlock::Photoshop),
        Group::Jfif | Group::Jfxx => Some(KeepBlock::Jfif),
        Group::Mpf => Some(KeepBlock::Mpf),
        Group::Jumbf => Some(KeepBlock::Jumbf),
        Group::Trailer => Some(KeepBlock::Trailer),
        Group::Mie => Some(KeepBlock::Mie),
        Group::Afcp | Group::FotoStation | Group::PhotoMechanic | Group::Vivo => {
            Some(KeepBlock::Soft)
        }
        Group::Png => Some(KeepBlock::PngText),
        Group::Gif => Some(KeepBlock::GifComment),
        Group::Jpeg2000 => Some(KeepBlock::Jp2Xml),
        _ => None,
    }
}

impl Edit {
    pub fn set(tag: TagSelector, value: impl Into<Value>) -> Self {
        Self::Set(tag, value.into())
    }

    pub fn remove(tag: TagSelector) -> Self {
        Self::Remove(tag)
    }

    /// `SEAL:All`, which reaches every carrier of a SEAL signature.
    pub(crate) fn removes_seal(&self) -> bool {
        matches!(self, Self::Remove(tag)
            if tag.group == Some(Group::Seal) && tag.name.eq_ignore_ascii_case("All"))
    }

    pub fn add_items(tag: TagSelector, value: impl Into<Value>) -> Self {
        Self::AddItems(tag, value.into())
    }

    pub fn remove_items(tag: TagSelector, value: impl Into<Value>) -> Self {
        Self::RemoveItems(tag, value.into())
    }

    /// Removes EXIF metadata from the file.
    pub fn clear_exif() -> Self {
        Self::ClearExif
    }

    /// Removes all writable metadata from the file.
    pub fn clear_all() -> Self {
        Self::ClearAll
    }

    /// Removes all writable metadata except the selected blocks or tags.
    pub fn clear_except(keep: impl IntoIterator<Item = TagSelector>) -> Self {
        Self::ClearExcept(keep.into_iter().collect())
    }

    /// The tag an edit names; `None` for whole-block clears.
    pub(crate) fn selector(&self) -> Option<&TagSelector> {
        match self {
            Self::Set(selector, _)
            | Self::Remove(selector)
            | Self::AddItems(selector, _)
            | Self::RemoveItems(selector, _) => Some(selector),
            Self::ClearExif | Self::ClearAll | Self::ClearExcept(_) => None,
        }
    }

    /// Whether the edit clears all writable metadata (with optional exceptions).
    pub(crate) fn is_clear_all(&self) -> bool {
        match self {
            Self::ClearAll | Self::ClearExcept(_) => true,
            Self::Remove(selector) => {
                selector.group.is_none() && selector.name.eq_ignore_ascii_case("All")
            }
            _ => false,
        }
    }

    /// Whether a clear-all edit preserves the given metadata block verbatim.
    pub(crate) fn keeps_block(&self, block: KeepBlock) -> bool {
        match self {
            Self::ClearExcept(selectors) => selectors
                .iter()
                .any(|selector| keep_block_for(selector) == Some(block)),
            _ => false,
        }
    }

    /// Whether a clear-all edit preserves the existing ICC color profile.
    pub(crate) fn keeps_icc(&self) -> bool {
        self.keeps_block(KeepBlock::Icc)
    }

    /// Whether the edit adds or removes single list items.
    pub(crate) fn on_items(&self) -> bool {
        matches!(self, Self::AddItems(..) | Self::RemoveItems(..))
    }

    /// Copies the selected tag's decoded storage value into a new edit.
    pub fn copy(tag: &Tag, target: TagSelector) -> Self {
        Self::Set(target, tag.raw_value().clone())
    }
}

#[derive(Clone, Debug, Default)]
pub struct EditPlan(Vec<Edit>);

impl EditPlan {
    pub fn push(&mut self, edit: Edit) {
        self.0.push(edit);
    }
}

impl<const N: usize> From<[Edit; N]> for EditPlan {
    fn from(edits: [Edit; N]) -> Self {
        Self(Vec::from(edits))
    }
}

impl FromIterator<Edit> for EditPlan {
    fn from_iter<T: IntoIterator<Item = Edit>>(iter: T) -> Self {
        Self(iter.into_iter().collect())
    }
}

#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct WriteOptions {
    /// Byte order for newly created EXIF. Existing EXIF retains its byte order.
    pub new_exif_byte_order: ByteOrder,
    /// The `x:xmptk` toolkit written into rewritten XMP; `None` names this
    /// crate and its version.
    pub xmp_toolkit: Option<String>,
    /// Allow metadata edits to wrap a bare JPEG XL codestream in a container.
    pub wrap_jxl_codestream: bool,
    /// Fixed offset east of UTC, in minutes (-1439 to 1439), for IPTC times
    /// written without an explicit zone. `None` uses the system's local zone
    /// on the supplied date, or the current local offset for a time alone.
    pub iptc_time_offset_minutes: Option<i16>,
    /// Lets clearing remove HDR gain maps too: the Ultra HDR, ISO 21496-1 or
    /// Apple image after a JPEG, JPEG-HDR's ratio image and the `jhgm` box of
    /// JPEG XL. They are kept otherwise.
    pub remove_gain_maps: bool,
    /// Leaves JPEG XMP unpadded, for a packet that will be compressed.
    pub(crate) compact_xmp: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EditOutcome {
    Applied,
    Absent,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WriteReport {
    outcomes: Vec<EditOutcome>,
    warnings: Vec<String>,
}

impl WriteReport {
    pub fn outcomes(&self) -> &[EditOutcome] {
        &self.outcomes
    }

    /// Warnings for a successful write, worded like the reference's.
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// Reports an applied edit, including reassignment of an existing value.
    pub fn changed(&self) -> bool {
        self.outcomes.contains(&EditOutcome::Applied)
    }
}

/// Writes the edited still image or sidecar from the start of `input`.
/// When no edit applies, the original is copied verbatim. A tag's explicit
/// group, or the carrier's preferred write group, determines where it is stored.
/// An output I/O error may leave a partial destination.
pub fn rewrite(
    input: &mut (impl Read + Seek),
    output: &mut impl Write,
    plan: &EditPlan,
    options: &WriteOptions,
) -> Result<WriteReport, Error> {
    if let Some(selector) = plan
        .0
        .iter()
        .filter_map(Edit::selector)
        .find(|selector| filesystem::is_pseudo(selector))
    {
        return Err(Error::UnsupportedTag(selector.clone()));
    }
    let expanded;
    let edits: &[Edit] = if has_tag_exceptions(&plan.0) {
        let metadata = read(input, &ReadOptions::default())?;
        input.rewind()?;
        expanded = expand_clear_except(&plan.0, &metadata);
        &expanded.edits
    } else {
        expanded = ExpandedPlan::default();
        &plan.0
    };
    // the reference deletes XMP-seal along with the SEAL group
    let mut seal_edits = Vec::new();
    let mut added = Vec::new();
    for edit in edits {
        if edit
            .selector()
            .is_some_and(|tag| tag.group == Some(Group::Seal))
            && !edit.removes_seal()
        {
            return Err(Error::UnsupportedTag(edit.selector().unwrap().clone()));
        }
        seal_edits.push(edit.clone());
        if edit.removes_seal() {
            added.push(seal_edits.len());
            seal_edits.push(Edit::remove(TagSelector::qualified(Group::Xmp, "Seal")));
        }
    }
    let edits: &[Edit] = &seal_edits;
    let head = head(input)?;
    let report = if jpeg::detect(&head) {
        jpeg::rewrite(input, output, edits, options)
    } else if mrw::detect(&head) {
        mrw::rewrite(input, output, edits, options)
    } else if sidecar::detect_exif(&head) {
        sidecar::rewrite_exif(Some(input), output, edits, options)
    } else if sidecar::detect_icc(&head) {
        sidecar::rewrite_icc(Some(input), output, edits)
    } else if tiff::detect(&head) {
        tiff::rewrite(input, output, edits, options)
    } else if heif::detect(&head) {
        heif::rewrite(input, output, edits, options)
    } else if jpeg2000::detect(&head) {
        jpeg2000::rewrite(input, output, edits, options)
    } else if gif::detect(&head) {
        gif::rewrite(input, output, edits, options)
    } else if png::detect(&head) {
        png::rewrite(input, output, edits, options)
    } else if webp::detect(&head) {
        webp::rewrite(input, output, edits, options)
    } else if netpbm::detect(&head) {
        netpbm::rewrite(input, output, edits)
    } else if flif::detect(&head) {
        flif::rewrite(input, output, edits, options)
    } else if psd::detect(&head) {
        psd::rewrite(input, output, edits, options)
    } else if mie::detect(&head) {
        mie::rewrite(Some(input), output, edits, options)
    } else if indesign::detect(&head) {
        indesign::rewrite(input, output, edits, options)
    } else if pdf::detect(&head) {
        pdf::rewrite(input, output, edits, options)
    } else if postscript::detect(&head) {
        postscript::rewrite(input, output, edits, options)
    } else if raster::detect(input, &head)?.is_some() {
        Err(Error::UnsafeRewrite("read-only raster image"))
    } else {
        sidecar::rewrite(Some(input), output, edits, options)
    }?;
    let mut report = report;
    for &index in added.iter().rev() {
        if report.outcomes.remove(index) == EditOutcome::Applied {
            report.outcomes[index - 1] = EditOutcome::Applied;
        }
    }
    if expanded.map.is_empty() {
        Ok(report)
    } else {
        Ok(collapse_expanded_report(report, &expanded))
    }
}

#[derive(Default)]
struct ExpandedPlan {
    edits: Vec<Edit>,
    /// Expanded edit indices for each input edit.
    map: Vec<Vec<usize>>,
}

fn has_tag_exceptions(edits: &[Edit]) -> bool {
    edits.iter().any(|edit| {
        matches!(edit, Edit::ClearExcept(selectors) if selectors.iter().any(|sel| keep_block_for(sel).is_none()))
    })
}

fn is_preserved_writable(tag: &Tag) -> bool {
    if !tag.document_path().is_empty() {
        return false;
    }
    let selector = TagSelector::qualified(tag.group, tag.name());
    match tag.group {
        Group::Ifd0
        | Group::Ifd1
        | Group::SubIfd
        | Group::ExifIfd
        | Group::Gps
        | Group::InteropIfd => exif::writes(&selector),
        Group::Iptc => iptc::writes(&selector),
        Group::Xmp => xmp::writes(&selector),
        Group::Png => png::writes_tag(&selector),
        Group::Gif => selector.name.eq_ignore_ascii_case("Comment"),
        _ => false,
    }
}

fn expand_clear_except(edits: &[Edit], metadata: &Metadata) -> ExpandedPlan {
    let mut plan = ExpandedPlan::default();
    for edit in edits {
        let Edit::ClearExcept(selectors) = edit else {
            let idx = plan.edits.len();
            plan.edits.push(edit.clone());
            plan.map.push(vec![idx]);
            continue;
        };
        let mut indices = Vec::new();
        let block_selectors: Vec<TagSelector> = selectors
            .iter()
            .filter(|sel| keep_block_for(sel).is_some())
            .cloned()
            .collect();
        let tag_selectors: Vec<&TagSelector> = selectors
            .iter()
            .filter(|sel| keep_block_for(sel).is_none())
            .collect();
        indices.push(plan.edits.len());
        plan.edits.push(if block_selectors.is_empty() {
            Edit::ClearAll
        } else {
            Edit::ClearExcept(block_selectors)
        });
        let mut seen = Vec::new();
        for sel in tag_selectors {
            for tag in &metadata.tags {
                let matched = if sel.name.eq_ignore_ascii_case("All") {
                    sel.group.is_some_and(|group| {
                        group == tag.group || group.name() == tag.group.family()
                    })
                } else {
                    sel.matches(tag)
                };
                if !matched || !is_preserved_writable(tag) {
                    continue;
                }
                let key = (tag.group, tag.name().to_ascii_lowercase());
                if seen.contains(&key) {
                    continue;
                }
                seen.push(key);
                indices.push(plan.edits.len());
                plan.edits.push(Edit::copy(
                    tag,
                    TagSelector::qualified(tag.group, tag.name()),
                ));
            }
        }
        plan.map.push(indices);
    }
    plan
}

fn collapse_expanded_report(report: WriteReport, expanded: &ExpandedPlan) -> WriteReport {
    let outcomes = expanded
        .map
        .iter()
        .map(|indices| {
            if indices.len() > 1 {
                report.outcomes[indices[0]]
            } else if indices
                .iter()
                .any(|&idx| report.outcomes[idx] == EditOutcome::Applied)
            {
                EditOutcome::Applied
            } else {
                EditOutcome::Absent
            }
        })
        .collect();
    WriteReport {
        outcomes,
        warnings: report.warnings,
    }
}

/// A metadata-only output format.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum SidecarFormat {
    Xmp,
    Exif,
    Exv,
    Icc,
    /// A standalone MIE file: MIE tags, with EXIF, IPTC, ICC and XMP in its
    /// `Meta` group.
    Mie,
}

/// Creates a metadata-only file. The edit plan must contain tags writable
/// by the chosen format. If nothing applies, the destination is left empty.
pub fn create_sidecar_as(
    format: SidecarFormat,
    output: &mut impl Write,
    plan: &EditPlan,
    options: &WriteOptions,
) -> Result<WriteReport, Error> {
    match format {
        SidecarFormat::Xmp => {
            sidecar::rewrite(None::<&mut Cursor<&[u8]>>, output, &plan.0, options)
        }
        SidecarFormat::Exif => {
            sidecar::rewrite_exif(None::<&mut Cursor<&[u8]>>, output, &plan.0, options)
        }
        SidecarFormat::Exv => jpeg::create_sidecar(output, &plan.0, options),
        SidecarFormat::Icc => sidecar::rewrite_icc(None::<&mut Cursor<&[u8]>>, output, &plan.0),
        SidecarFormat::Mie => mie::rewrite(None::<&mut Cursor<&[u8]>>, output, &plan.0, options),
    }
}

/// Creates an XMP sidecar file holding the plan's tags. Every edit writes
/// XMP; an empty plan writes nothing.
pub fn create_sidecar(
    output: &mut impl Write,
    plan: &EditPlan,
    options: &WriteOptions,
) -> Result<WriteReport, Error> {
    create_sidecar_as(SidecarFormat::Xmp, output, plan, options)
}
