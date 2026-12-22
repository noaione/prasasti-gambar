mod catalog;
mod composite_specs;
mod dng;
mod field;
mod geotiff;
mod geotiff_catalog;
mod interpret;
pub(crate) use print::zone_string;
mod jis;
mod kodak;
mod panasonic_raw;
mod print;
mod rebuild;
mod reference;
mod schedule;

/// The tags the reference's Exif table marks IsOffset: file offsets, counted
/// from the start of the TIFF header in the file.
const OFFSET_TAGS: &[u16] = &[
    0x0111, 0x0120, 0x0144, 0x0201, 0x0207, 0x0208, 0x0209, 0x8781, 0xa010, 0xbcc0, 0xbcc2,
];
mod write;

use std::borrow::Cow;
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};

use crate::makernotes::Parent;
use crate::{ByteOrder, Error, Group, Metadata, ReadOptions, Tag, TagId, Value};

use self::field::Entry;

pub(crate) use field::Kind;
pub(crate) use interpret::{bitrate, composites, dms, fix_utf8, lens_info};
pub(crate) use panasonic_raw::outranks_xmp;
pub(crate) use write::{
    apply, apply_embedded, apply_file, avoided, has_directory, reserialize, to_dms, writes,
};

const MAX_IFDS: usize = 32;
const MAX_FIELD_BYTES: usize = 4 * u16::MAX as usize;
/// Offset and byte-count fields for image data copied separately on a rewrite.
const IMAGE_FIELDS: &[(u16, u16)] = &[
    (0x0111, 0x0117),
    (0x0144, 0x0145),
    (0xbcc0, 0xbcc1),
    (0xbcc2, 0xbcc3),
];

fn image_values(entry: &Entry<'_>, order: ByteOrder) -> Option<Vec<u64>> {
    match entry.kind.decode(&entry.data, order) {
        Value::List(items) => items.iter().map(Value::as_u64).collect(),
        Value::Bytes(_) => None,
        item => Some(vec![item.as_u64()?]),
    }
}

struct Directory<'a> {
    group: Group,
    location: Option<Box<str>>,
    entries: Vec<Entry<'a>>,
    next: Option<Box<Directory<'a>>>,
    thumbnail: Option<Cow<'a, [u8]>>,
    /// In a TIFF file, a reduced-resolution JPEG image the reference names
    /// as a preview: its offset, size, offset tag and metadata name.
    preview: Option<(u64, usize, u16, &'static str)>,
    preview_data: Option<Cow<'a, [u8]>>,
    /// The name of strips that hold a JPEG XL image (DNG 1.7): `EmbeddedJXL`
    /// for the full image, else `PreviewJXL`.
    jxl: Option<&'static str>,
    /// An uncompressed reduced-resolution image rebuilt as a TIFF file, and
    /// its name (ThumbnailTIFF or PreviewTIFF).
    rebuilt: Option<(&'static str, Vec<u8>)>,
    /// IFD0 of a Panasonic RAW file, read with the PanasonicRaw table.
    panasonic: bool,
}

impl<'a> Directory<'a> {
    fn new(group: Group) -> Self {
        Self {
            group,
            location: None,
            entries: Vec::new(),
            next: None,
            thumbnail: None,
            preview: None,
            preview_data: None,
            jxl: None,
            rebuilt: None,
            panasonic: false,
        }
    }

    /// The reference's name for this directory's JPEG or JXL image.
    fn preview_name(&self) -> Option<&'static str> {
        self.jxl.or(self.preview.map(|(_, _, _, name)| name))
    }

    /// The offset and length tags of the preview.
    fn preview_tags(&self) -> Option<(u16, u16)> {
        if self.jxl.is_some() {
            return Some((0x0111, 0x0117));
        }
        let (_, _, tag, _) = self.preview?;
        Some(if tag == 0x0111 {
            (0x0111, 0x0117)
        } else {
            (0x0201, 0x0202)
        })
    }

    fn load_previews<F: FnMut(u64, usize) -> Result<Cow<'a, [u8]>, Error>>(
        &mut self,
        bytes: &mut F,
        order: ByteOrder,
        thumbnail: &mut bool,
    ) {
        if let Some((offset, size, _, _)) = self.preview {
            // a preview that does not fit the budget is skipped, not an error
            self.preview_data = bytes(offset, size).ok();
        }
        if let Some((strips, fields, width)) = rebuild::plan(&self.entries, order) {
            let mut image = Vec::new();
            let loaded = strips.iter().all(|&(offset, size)| {
                bytes(offset, size)
                    .map(|strip| image.extend_from_slice(&strip))
                    .is_ok()
            });
            if loaded {
                // the first small one is the thumbnail, any other a preview
                let name = if *thumbnail || width > 256 {
                    "PreviewTIFF"
                } else {
                    *thumbnail = true;
                    "ThumbnailTIFF"
                };
                self.rebuilt = Some((name, rebuild::generate(&fields, &image, order)));
            }
        }
        for entry in &mut self.entries {
            if let Some(child) = &mut entry.child {
                child.load_previews(bytes, order, thumbnail);
            }
            for (_, child) in &mut entry.sub_ifds {
                child.load_previews(bytes, order, thumbnail);
            }
        }
        if let Some(next) = &mut self.next {
            next.load_previews(bytes, order, thumbnail);
        }
    }

    fn entry(&self, id: u16) -> Option<&Entry<'a>> {
        self.entries.iter().find(|entry| entry.id == id)
    }
}

pub(crate) struct Exif<'a> {
    pub(crate) order: ByteOrder,
    /// BigTIFF, with 64-bit counts and offsets.
    pub(crate) big: bool,
    pub(crate) hdp_version: Option<u8>,
    root: Directory<'a>,
    /// The whole TIFF block when it was parsed from memory, where maker
    /// notes may keep values outside themselves.
    pub(crate) block: Option<&'a [u8]>,
    /// The TIFF type of a TIFF file, as `Parser::tiff_type`.
    pub(crate) tiff_type: Option<&'static str>,
    /// What a tolerant read skipped, in the reference's words.
    pub(crate) warnings: Vec<String>,
    /// As `Parser::truncated_xml`.
    pub(crate) truncated_xml: Option<(u64, usize)>,
}

/// Where an entry sits: its directory's group, name and extent, its index
/// and where its inline value starts in the directory's bytes.
struct Place<'n> {
    group: Group,
    name: &'n str,
    start: u64,
    end: u64,
    index: usize,
    value_at: usize,
}

/// What a directory does with one entry.
enum Step<'a> {
    Keep(Entry<'a>),
    Skip,
    /// The rest of the directory is not read.
    Stop,
}

/// Directory addresses already visited in the containing metadata stream.
#[derive(Default)]
pub(crate) struct DirectoryAddresses(HashMap<u128, Box<str>>);

impl DirectoryAddresses {
    pub(crate) fn visit(&mut self, address: u128, name: &str) -> Option<Box<str>> {
        match self.0.entry(address) {
            std::collections::hash_map::Entry::Occupied(entry) => Some(entry.get().clone()),
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(name.into());
                None
            }
        }
    }
}

pub(crate) type DirectoryTracking<'a> = (&'a mut DirectoryAddresses, u128);

struct Parser<'r, F> {
    order: ByteOrder,
    big: bool,
    bytes: F,
    /// Directories read so far, by offset, with their names.
    visited: HashMap<u64, Box<str>>,
    tracking: Option<DirectoryTracking<'r>>,
    /// When reading, the reference's warnings: a damaged entry or
    /// subdirectory is skipped with one, where a write refuses the block.
    warnings: Option<Vec<String>>,
    /// Where a HasselbladXML value that runs past the file starts, and the
    /// size it states.
    truncated_xml: Option<(u64, usize)>,
    field_bytes: usize,
    field_limit: usize,
    offset_base: u64,
    sub_ifd_count: usize,
    /// The reference's TIFF_TYPE for a TIFF file, such as `TIFF`, `DNG` or
    /// `CR2`; `None` for an EXIF block. Some tag names depend on it.
    tiff_type: Option<&'static str>,
    /// IFDs read so far in the main chain after IFD0.
    chain: usize,
}

fn subdirectory(group: Group, id: u16) -> Option<Group> {
    match (group, id) {
        (Group::Ifd0, 0x8769) => Some(Group::ExifIfd),
        (Group::Ifd0, 0x8825) => Some(Group::Gps),
        // the reference reads every IFD with one table, so an interop pointer
        // works wherever a camera puts it
        (Group::Ifd0 | Group::Ifd1 | Group::ExifIfd, 0xa005) => Some(Group::InteropIfd),
        (Group::Ifd0 | Group::Ifd1 | Group::SubIfd | Group::ExifIfd, 0x8290) => {
            Some(Group::MakerNotes)
        }
        (Group::Raf, 0xf000) => Some(Group::Raf),
        _ => None,
    }
}

fn byte_range(bytes: &[u8], offset: u64, size: usize) -> Result<&[u8], Error> {
    let offset = usize::try_from(offset).map_err(|_| Error::InvalidExif("offset is too large"))?;
    let end = offset
        .checked_add(size)
        .ok_or(Error::InvalidExif("range is too large"))?;
    bytes
        .get(offset..end)
        .ok_or(Error::InvalidExif("offset outside the TIFF block"))
}

impl<'a, F: FnMut(u64, usize) -> Result<Cow<'a, [u8]>, Error>> Parser<'_, F> {
    fn sub_ifd(&mut self, offset: u64) -> Result<Directory<'a>, Error> {
        let number = self.sub_ifd_count;
        self.sub_ifd_count += 1;
        let location = (number != 0).then(|| format!("SubIFD{number}").into());
        self.directory(Group::SubIfd, offset, location)
    }

    /// An offset field: four bytes, or eight in BigTIFF.
    fn link(&self, bytes: &[u8]) -> u64 {
        if self.big {
            self.order.u64(bytes)
        } else {
            let offset = u64::from(self.order.u32(bytes));
            if offset == 0 {
                offset
            } else {
                offset + self.offset_base
            }
        }
    }

    /// Reads one directory entry, with its subdirectories.
    fn entry(
        &mut self,
        place: &Place<'_>,
        raw: &[u8],
        fields: &Cow<'a, [u8]>,
        link: usize,
    ) -> Result<Step<'a>, Error> {
        let Place {
            group, name, index, ..
        } = *place;
        let id = self.order.u16(raw);
        let tag_name = || catalog::by_id(group, id);
        let format = self.order.u16(&raw[2..]);
        let kind = Kind::from_id(format).filter(|kind| {
            self.big || !matches!(kind, Kind::Long8 | Kind::SignedLong8 | Kind::Ifd8)
        });
        let Some(mut kind) = kind else {
            if format != 0 {
                self.tolerate(
                    || format!("Bad format ({format}) for {name} entry {index}"),
                    Error::InvalidExif("unsupported TIFF field type"),
                )?;
            } else if self.warnings.is_none() {
                return Err(Error::InvalidExif("unsupported TIFF field type"));
            }
            if index != 0 {
                return Ok(Step::Skip);
            }
            self.tolerate(
                || format!("First entry for {name} has an invalid format. Ignoring possibly corrupted IFD"),
                Error::InvalidExif("unsupported TIFF field type"),
            )?;
            return Ok(Step::Stop);
        };
        let count = if group == Group::SubIfd && self.tiff_type == Some("SRW") && id == 0xa101 {
            // Samsung declares this four-byte field as a one-character string.
            kind = Kind::Undefined;
            4
        } else if self.big {
            u32::try_from(self.order.u64(&raw[4..]))
                .map_err(|_| Error::InvalidExif("field size overflow"))?
        } else {
            self.order.u32(&raw[4..])
        };
        let value = &raw[raw.len() - link..];
        let size = u64::from(count) * kind.width() as u64;
        if size > 0x7fff_ffff {
            let described = match tag_name() {
                Some(tag) => format!("tag 0x{id:04x} {tag}"),
                None => format!("tag 0x{id:04x}"),
            };
            self.tolerate(
                || format!("Invalid size ({size}) for {name} {described}"),
                Error::InvalidExif("field size overflow"),
            )?;
            return Ok(Step::Skip);
        }
        let size = size as usize;
        let mut offset = 0;
        let data = if size <= link {
            let start = place.value_at;
            match fields {
                Cow::Borrowed(fields) => Cow::Borrowed(&fields[start..start + size]),
                Cow::Owned(_) => Cow::Owned(value[..size].to_vec()),
            }
        } else {
            let pointer = self.order.u32(value);
            offset = self.link(value);
            let shown = || tag_name().map_or_else(|| format!("tag 0x{id:04x}"), str::to_owned);
            let data = match (self.bytes)(offset, size) {
                Ok(data) => data,
                // the reference's TruncateOK: the Hasselblad X2D writes a
                // wrong HasselbladXML size, so a short value is only minor,
                // and the file reader takes what is there
                Err(_) if self.tiff_type.is_some() && id == 0xc519 => {
                    let message = format!(
                        "[minor] Error reading value for {name} entry {index}, ID 0x{id:04x} HasselbladXML"
                    );
                    self.tolerate(
                        || message,
                        Error::InvalidExif("offset outside the TIFF file"),
                    )?;
                    self.truncated_xml = Some((offset, size));
                    // the entry keeps its place among the tags, with no value
                    Cow::Borrowed(&[][..])
                }
                // a TIFF file stops the directory at a value it cannot read
                Err(_) if self.tiff_type.is_some() => {
                    let message = format!(
                        "Error reading value for {name} entry {index}, ID 0x{id:04x}{}",
                        tag_name().map(|tag| format!(" {tag}")).unwrap_or_default()
                    );
                    self.tolerate(
                        || message,
                        Error::InvalidExif("offset outside the TIFF file"),
                    )?;
                    return Ok(Step::Stop);
                }
                Err(_) => {
                    let message = format!("Bad offset for {name} {}", shown());
                    self.tolerate(
                        || message,
                        Error::InvalidExif("offset outside the TIFF block"),
                    )?;
                    return Ok(Step::Skip);
                }
            };
            // an offset into the header or the directory itself is suspect,
            // once the value has been read without another warning
            let overlaps = offset < place.end && offset + size as u64 > place.start;
            if self.warnings.is_some() && !self.big && (pointer < 8 || overlaps) {
                let message = format!("Suspicious {name} offset for {}", shown());
                self.tolerate(|| message, Error::InvalidExif("suspicious offset"))?;
                return Ok(Step::Skip);
            }
            data
        };
        self.field_bytes = self
            .field_bytes
            .checked_add(size)
            .filter(|size| *size <= self.field_limit)
            .ok_or(Error::InvalidExif("too much referenced field data"))?;
        let mut entry = Entry {
            id,
            kind,
            count,
            data,
            child: None,
            sub_ifds: Vec::new(),
            offset,
        };
        if let Some(child_group) = subdirectory(group, id) {
            let child_offset = entry
                .integer(self.order)
                .ok_or(Error::InvalidExif("invalid subdirectory pointer"))?;
            if child_offset != 0 {
                if child_offset < 8 || (self.bytes)(child_offset, 2).is_err() {
                    let tag = tag_name().unwrap_or_default();
                    self.tolerate(
                        || format!("Bad {tag} SubDirectory start"),
                        Error::InvalidExif("offset outside the TIFF block"),
                    )?;
                } else {
                    let location = (child_group == Group::MakerNotes).then(|| "KodakIFD".into());
                    entry.child = Some(Box::new(self.directory(
                        child_group,
                        child_offset,
                        location,
                    )?));
                }
            }
        }
        if id == 0x014a && matches!(group, Group::Ifd0 | Group::Ifd1 | Group::SubIfd) {
            let width = match kind {
                Kind::Long | Kind::Ifd => 4,
                Kind::Long8 | Kind::Ifd8 => 8,
                _ => return Err(Error::InvalidExif("invalid SubIFD offset type")),
            };
            for (index, value) in entry.data.chunks_exact(width).enumerate() {
                let offset = if width == 4 {
                    self.order.u32(value).into()
                } else {
                    self.order.u64(value)
                };
                if offset != 0 {
                    let child = if self.tiff_type == Some("SRW") && group == Group::Ifd1 {
                        // Samsung duplicates the primary SubIFD group when the
                        // secondary thumbnail is attached to IFD1.
                        let mut child = self.directory(Group::SubIfd, offset, None)?;
                        if let Some((_, _, 0x0201, name)) = &mut child.preview {
                            *name = "ThumbnailImage";
                        }
                        child
                    } else {
                        self.sub_ifd(offset)?
                    };
                    entry.sub_ifds.push((index, child));
                }
            }
        }
        Ok(Step::Keep(entry))
    }

    /// Records a warning when reading; `Err(error)` when writing.
    fn tolerate(&mut self, message: impl FnOnce() -> String, error: Error) -> Result<(), Error> {
        match &mut self.warnings {
            Some(warnings) => {
                warnings.push(message());
                Ok(())
            }
            None => Err(error),
        }
    }

    fn directory(
        &mut self,
        group: Group,
        offset: u64,
        location: Option<Box<str>>,
    ) -> Result<Directory<'a>, Error> {
        let name: Box<str> = location.clone().unwrap_or_else(|| group.name().into());
        let mut directory = Directory::new(group);
        directory.location = location;
        if offset < 8 || self.visited.len() >= MAX_IFDS {
            return Err(Error::InvalidExif("invalid or repeated directory offset"));
        }
        if let Some(previous) = self.visited.get(&offset) {
            let message = format!("{name} pointer references previous {previous} directory");
            self.tolerate(
                || message,
                Error::InvalidExif("invalid or repeated directory offset"),
            )?;
            return Ok(directory);
        }
        if let Some((addresses, base)) = &mut self.tracking
            && let Some(previous) = addresses.visit(*base + u128::from(offset), &name)
        {
            self.tolerate(
                || format!("{name} pointer references previous {previous} directory"),
                Error::InvalidExif("invalid or repeated directory offset"),
            )?;
            return Ok(directory);
        }
        self.visited.insert(offset, name.clone());
        // classic TIFF: a 2-byte count, 12-byte entries and a 4-byte link;
        // BigTIFF: 8, 20 and 8 bytes
        let (head, width, link) = if self.big { (8, 20, 8) } else { (2, 12, 4) };
        let count = if self.big {
            (self.bytes)(offset, 8).ok().and_then(|bytes| {
                usize::try_from(self.order.u64(&bytes))
                    .ok()
                    .filter(|count| *count <= usize::from(u16::MAX))
            })
        } else {
            (self.bytes)(offset, 2)
                .ok()
                .map(|bytes| usize::from(self.order.u16(&bytes)))
        };
        let fields = count.and_then(|count| {
            // without its link the directory ends the data, as some writers do
            (self.bytes)(offset, head + width * count + link)
                .map(|fields| (fields, true))
                .or_else(|_| {
                    (self.bytes)(offset, head + width * count).map(|fields| (fields, false))
                })
                .ok()
        });
        let (Some(count), Some((fields, linked))) = (count, fields) else {
            self.tolerate(
                || format!("Bad {name} directory"),
                Error::InvalidExif("offset outside the TIFF block"),
            )?;
            return Ok(directory);
        };
        if !linked {
            // the reference accepts a directory that ends the data, or is
            // followed by two bytes of padding, without a link
            let end = offset + (head + width * count) as u64;
            let padding = (self.bytes)(end, 2).is_ok();
            let odd = if padding {
                (self.bytes)(end, 3).is_ok()
            } else {
                (self.bytes)(end, 1).is_ok()
            };
            if odd || self.warnings.is_none() {
                self.tolerate(
                    || format!("Illegal {name} directory size ({count} entries)"),
                    Error::InvalidExif("offset outside the TIFF block"),
                )?;
                return Ok(directory);
            }
        }
        directory.panasonic =
            group == Group::Ifd0 && matches!(self.tiff_type, Some("RW2" | "RWL" | "RAW"));
        let mut warned = 0;
        for (index, raw) in fields[head..head + width * count]
            .chunks_exact(width)
            .enumerate()
        {
            if self.warnings.is_some() && warned > 10 {
                self.tolerate(
                    || format!("[Minor] Too many warnings -- {name} parsing aborted"),
                    Error::InvalidExif("too many warnings"),
                )?;
                return Ok(directory);
            }
            let before = self.warnings.as_ref().map_or(0, Vec::len);
            let place = Place {
                group,
                name: &name,
                start: offset,
                end: offset + (head + width * count) as u64,
                index,
                value_at: head + width * (index + 1) - link,
            };
            let step = self.entry(&place, raw, &fields, link)?;
            warned += self.warnings.as_ref().map_or(0, Vec::len) - before;
            match step {
                Step::Keep(entry) => directory.entries.push(entry),
                Step::Skip => {}
                Step::Stop => return Ok(directory),
            }
        }
        if group == Group::Ifd1
            && directory.location.is_none()
            && let (Some(offset), Some(size)) = (
                directory
                    .entry(0x0201)
                    .and_then(|entry| entry.integer(self.order)),
                directory
                    .entry(0x0202)
                    .and_then(|entry| entry.integer(self.order)),
            )
        {
            let size =
                usize::try_from(size).map_err(|_| Error::InvalidExif("thumbnail is too large"))?;
            // a plain read of the reference lists a thumbnail outside the
            // data without a warning; it is left out here
            match (self.bytes)(offset, size) {
                Ok(image) => directory.thumbnail = Some(image),
                Err(_) if self.warnings.is_some() => {}
                Err(error) => return Err(error),
            }
        }

        let integer = |id| {
            directory
                .entry(id)
                .and_then(|entry| entry.integer(self.order))
        };
        // the reference's conditions on StripOffsets: IFD0 of a CR2, or JPEG
        // compression in an image that is not the full-resolution one
        let preview = match self.tiff_type {
            Some("CR2") => group == Group::Ifd0,
            Some("TIFF" | "DNG") => integer(0x0103) == Some(7) && integer(0x00fe) != Some(0),
            _ => false,
        };
        // and the JPEG pointer of the first SubIFD, IFD2, or IFD0 of a Sony RAW
        let pointer = self.tiff_type.is_some()
            && match group {
                Group::SubIfd => directory.location.is_none(),
                Group::Ifd1 => directory.location.as_deref() == Some("IFD2"),
                Group::Ifd0 => matches!(self.tiff_type, Some("ARW" | "SR2")),
                _ => false,
            };
        // strips of JPEG XL data are named whatever the file type
        let jxl =
            (integer(0x0103) == Some(52546) && directory.entry(0x0111).is_some()).then(|| {
                if integer(0x00fe) == Some(0) {
                    "EmbeddedJXL"
                } else {
                    "PreviewJXL"
                }
            });
        let location = directory.location.as_deref();
        let pair = match (preview, self.tiff_type, group, location) {
            (true, _, _, Some("SubIFD2")) => Some((0x0111, 0x0117, "JpgFromRaw")),
            (true, _, _, _) => Some((0x0111, 0x0117, "PreviewImage")),
            (false, Some("NRW"), Group::Ifd0, _) => Some((0x0201, 0x0202, "ThumbnailImage")),
            (false, Some("NRW"), Group::SubIfd, Some("SubIFD1" | "SubIFD2")) => {
                Some((0x0201, 0x0202, "OtherImage"))
            }
            (false, _, Group::SubIfd, _) | (false, _, _, Some("IFD2")) if pointer => {
                Some((0x0201, 0x0202, "JpgFromRaw"))
            }
            _ => pointer.then_some((0x0201, 0x0202, "PreviewImage")),
        };
        // the reference extracts a JXL preview but not the full image
        let pair = match jxl {
            Some(name) => (name == "PreviewJXL").then_some((0x0111, 0x0117, name)),
            None => pair,
        };
        if let Some((start, length, name)) = pair
            && let (Some(offset), Some(size)) = (integer(start), integer(length))
            && let Ok(size) = usize::try_from(size)
        {
            directory.preview = Some((offset, size, start, name));
        }
        directory.jxl = jxl;

        let next = if linked {
            self.link(&fields[head + width * count..])
        } else {
            0
        };
        // the reference ignores the link of an EXIF subdirectory when reading
        let chained = matches!(
            group,
            Group::Ifd0 | Group::Ifd1 | Group::SubIfd | Group::Raf
        );
        if next != 0 && (chained || self.warnings.is_none()) {
            directory.next = Some(Box::new(match group {
                Group::Ifd0 | Group::Ifd1 => {
                    self.chain += 1;
                    let number = self.chain;
                    // the reference numbers the IFDs after IFD1 in its group
                    let location = (number > 1).then(|| format!("IFD{number}").into());
                    self.directory(Group::Ifd1, next, location)?
                }
                Group::SubIfd => self.sub_ifd(next)?,
                Group::Raf => self.directory(Group::Raf, next, None)?,
                _ => {
                    return Err(Error::InvalidExif(
                        "unexpected next IFD in an EXIF subdirectory",
                    ));
                }
            }));
        }
        Ok(directory)
    }
}

/// Reads the TIFF-based FujiIFD without loading the raw image strips.
pub(crate) fn fuji_ifd(
    bytes: impl FnMut(u64, usize) -> Result<Vec<u8>, Error>,
    base: u64,
    field_limit: usize,
    location: &str,
    options: &ReadOptions,
    output: &mut Metadata,
) -> Result<(), Error> {
    let mut bytes = bytes;
    let exif = Exif::parse_source(
        |offset, size| bytes(offset, size).map(Cow::Owned),
        field_limit,
        0,
        None,
        Group::Raf,
        true,
        None,
    )?;
    fuji_tags(&exif.root, exif.order, base, location, options, output);
    output
        .diagnostics
        .extend(exif.warnings.into_iter().map(|message| crate::Diagnostic {
            location: None,
            offset: base,
            message,
        }));
    Ok(())
}

fn fuji_tags(
    directory: &Directory<'_>,
    order: ByteOrder,
    base: u64,
    location: &str,
    options: &ReadOptions,
    output: &mut Metadata,
) {
    for entry in &directory.entries {
        if entry.id == 0xf000 {
            if let Some(child) = &entry.child {
                fuji_tags(child, order, base, location, options, output);
            }
            continue;
        }
        let name = match entry.id {
            0xf001 => "RawImageFullWidth",
            0xf002 => "RawImageFullHeight",
            0xf003 => "BitsPerSample",
            0xf007 => "StripOffsets",
            0xf008 => "StripByteCounts",
            0xf00a => "BlackLevel",
            0xf00b => "GeometricDistortionParams",
            0xf00c => "WB_GRBLevelsStandard",
            0xf00d => "WB_GRBLevelsAuto",
            0xf00e => "WB_GRBLevels",
            0xf00f => "ChromaticAberrationParams",
            0xf010 => "VignettingParams",
            _ if options.unknown_tags => {
                let name = format!("FujiFilm_IFD_0x{:04x}", entry.id);
                output
                    .tags
                    .push(fuji_tag(entry, order, base, location, &name));
                continue;
            }
            _ => continue,
        };
        output
            .tags
            .push(fuji_tag(entry, order, base, location, name));
    }
    if let Some(next) = &directory.next {
        fuji_tags(next, order, base, location, options, output);
    }
}

fn fuji_tag(entry: &Entry<'_>, order: ByteOrder, base: u64, location: &str, name: &str) -> Tag {
    let mut tag = Tag::new(Group::Raf, name, entry.kind.decode(&entry.data, order));
    tag.id = TagId::Tiff(entry.id);
    tag.location = Some(location.into());
    tag.stored = Some(entry.data.to_vec());
    if entry.id == 0xf007 {
        tag.converted = image_values(entry, order).and_then(|offsets| {
            let absolute = |offset| base.checked_add(offset).map(Value::Unsigned);
            Some(match offsets.as_slice() {
                [offset] => absolute(*offset)?,
                _ => Value::List(offsets.into_iter().map(absolute).collect::<Option<_>>()?),
            })
        });
    } else {
        interpret::convert(&mut tag, order);
    }
    tag
}

impl<'a> Exif<'a> {
    fn parse(bytes: &'a [u8], root: Group) -> Result<Self, Error> {
        Self::parse_as(bytes, root, false, None)
    }

    /// Parses a block to read it: damaged entries are skipped with a warning.
    fn parse_as(
        bytes: &'a [u8],
        root: Group,
        tolerant: bool,
        tracking: Option<DirectoryTracking<'_>>,
    ) -> Result<Self, Error> {
        if bytes.len() < 8 {
            return Err(Error::InvalidExif("truncated TIFF header"));
        }
        let mut exif = Self::parse_source(
            |offset, size| byte_range(bytes, offset, size).map(Cow::Borrowed),
            MAX_FIELD_BYTES,
            0,
            None,
            root,
            tolerant,
            tracking,
        )?;
        exif.block = Some(bytes);
        Ok(exif)
    }

    fn parse_source(
        mut bytes: impl FnMut(u64, usize) -> Result<Cow<'a, [u8]>, Error>,
        field_limit: usize,
        offset_base: u64,
        tiff_type: Option<&'static str>,
        root: Group,
        tolerant: bool,
        tracking: Option<DirectoryTracking<'_>>,
    ) -> Result<Self, Error> {
        let header = bytes(0, 8)?;
        let (order, big, hdp_version) = match &header[..4] {
            b"II\x2a\0" => (ByteOrder::Little, false, None),
            b"MM\0\x2a" => (ByteOrder::Big, false, None),
            b"II\x2b\0" => (ByteOrder::Little, true, None),
            b"MM\0\x2b" => (ByteOrder::Big, true, None),
            // Panasonic RAW, Olympus ORF and DNG camera profiles: a TIFF with
            // its own identifier, only as a file
            b"IIU\0" | b"IIRO" | b"IIRS" | b"IIRC" if tiff_type.is_some() => {
                (ByteOrder::Little, false, None)
            }
            b"MMOR" | b"MMSR" | b"MMCR" if tiff_type.is_some() => (ByteOrder::Big, false, None),
            [b'I', b'I', 0xbc, version @ (0 | 1)] => (ByteOrder::Little, false, Some(*version)),
            _ => return Err(Error::InvalidExif("invalid TIFF signature")),
        };
        // the reference's DoProcessTIFF: the identifier and the signature
        // after the header name the file type
        const RW2_MAGIC: &[u8; 16] =
            b"\x88\xe7\x74\xd8\xf8\x25\x1d\x4d\x94\x7a\x6e\x77\x82\x2b\x5d\x6a";
        let first = order.u32(&header[4..]);
        let tiff_type = match tiff_type {
            Some(kind) if &header[..4] == b"IIU\0" => Some(
                if first >= 0x18 && bytes(8, 16).is_ok_and(|magic| &magic[..] == RW2_MAGIC) {
                    if kind == "RWL" { "RWL" } else { "RW2" }
                } else {
                    "RAW"
                },
            ),
            Some("TIFF") if matches!(&header[2..4], b"RO" | b"RS" | b"OR" | b"SR") => Some("ORF"),
            Some("TIFF") if matches!(&header[2..4], b"RC" | b"CR") => Some("DCP"),
            Some(_) if !big && hdp_version.is_none() && first >= 16 => {
                match bytes(8, 4).as_deref() {
                    Ok(b"CR\x02\0") => Some("CR2"),
                    Ok(b"\xba\xb0\xac\xbb") => Some("Canon 1D RAW"),
                    _ => tiff_type,
                }
            }
            other => other,
        };
        let mut parser = Parser {
            order,
            big,
            bytes,
            visited: HashMap::new(),
            tracking,
            warnings: tolerant.then(Vec::new),
            truncated_xml: None,
            field_bytes: 0,
            field_limit,
            offset_base,
            sub_ifd_count: 0,
            tiff_type,
            chain: 0,
        };
        let root_offset = if big {
            // the offset size, always 8, then a reserved zero
            if order.u16(&header[4..]) != 8 || order.u16(&header[6..]) != 0 {
                return Err(Error::InvalidExif("invalid BigTIFF header"));
            }
            order.u64(&(parser.bytes)(8, 8)?)
        } else {
            order.u32(&header[4..]).into()
        };
        let mut root = parser.directory(root, root_offset, None)?;
        // after the directories, so previews never starve them of the budget
        root.load_previews(&mut parser.bytes, order, &mut false);
        Ok(Self {
            order,
            big,
            hdp_version,
            root,
            block: None,
            tiff_type,
            warnings: parser.warnings.unwrap_or_default(),
            truncated_xml: parser.truncated_xml,
        })
    }
}

/// Opens a TIFF directory tree using bounded random reads. `tiff_type` is
/// the type the file's extension gives, `TIFF` unless it names a RAW format.
/// Returns the file length and the end of the furthest structure read.
pub(crate) fn open_tiff(
    input: &mut (impl Read + Seek),
    budget: &mut u64,
    tiff_type: &'static str,
    tolerant: bool,
) -> Result<(Exif<'static>, u64, u64), Error> {
    let len = input.seek(SeekFrom::End(0))?;
    let mut end = 0;
    let field_limit = usize::try_from(*budget).unwrap_or(usize::MAX);
    let source = |offset: u64, size: usize| {
        if offset.checked_add(size as u64).is_none_or(|end| end > len) {
            return Err(Error::InvalidExif("offset outside the TIFF file"));
        }
        *budget = budget
            .checked_sub(size as u64)
            .ok_or(Error::LimitExceeded("TIFF metadata bytes"))?;
        end = end.max(offset + size as u64);
        input.seek(SeekFrom::Start(offset))?;
        let mut bytes = vec![0; size];
        input.read_exact(&mut bytes)?;
        Ok(Cow::Owned(bytes))
    };
    let mut source = source;
    let mut exif = Exif::parse_source(
        &mut source,
        field_limit,
        0,
        Some(tiff_type),
        Group::Ifd0,
        tolerant,
        None,
    )?;
    // shortcut: the reference switches the type mid-walk; here the whole
    // tree is read again with it, which differs only for directories read
    // before the deciding tag
    if exif.tiff_type == Some("TIFF")
        && let Some(kind) = exif.raw_type()
    {
        exif = Exif::parse_source(
            &mut source,
            field_limit,
            0,
            Some(kind),
            Group::Ifd0,
            tolerant,
            None,
        )?;
    }
    Ok((exif, len, end))
}

/// The RAW types the reference names from a Compression value.
const RAW_COMPRESSIONS: &[(u64, &str)] = &[
    (32767, "ARW"),
    (32770, "SRW"),
    (32867, "KDC"),
    (34713, "NEF"),
    (65000, "DCR"),
    (65535, "PEF"),
];

impl Exif<'_> {
    /// Bounds trailer discovery by every strip, tile and JPEG image in the TIFF.
    pub(crate) fn image_end(&self, start: u64) -> Option<u64> {
        fn end(directory: &Directory<'_>, order: ByteOrder, mut at: u64) -> Option<u64> {
            if matches!(directory.group, Group::Ifd0 | Group::Ifd1 | Group::SubIfd) {
                for &(offsets, counts) in IMAGE_FIELDS.iter().chain(&[(0x0201, 0x0202)]) {
                    let Some(offsets) = directory.entry(offsets) else {
                        continue;
                    };
                    let starts = image_values(offsets, order)?;
                    let sizes = image_values(directory.entry(counts)?, order)?;
                    if starts.len() != sizes.len() {
                        return None;
                    }
                    for (offset, size) in starts.into_iter().zip(sizes) {
                        at = at.max(offset.checked_add(size)?);
                    }
                }
            }
            for entry in &directory.entries {
                if let Some(child) = &entry.child {
                    at = end(child, order, at)?;
                }
                for (_, child) in &entry.sub_ifds {
                    at = end(child, order, at)?;
                }
            }
            if let Some(next) = &directory.next {
                at = end(next, order, at)?;
            }
            Some(at)
        }
        end(&self.root, self.order, start)
    }
}

/// Reports what a tolerant read skipped.
pub(crate) fn warn(exif: &Exif<'_>, offset: u64, output: &mut Metadata) {
    output.diagnostics.extend(
        exif.warnings
            .iter()
            .map(|message| crate::metadata::Diagnostic {
                location: None,
                offset,
                message: message.clone(),
            }),
    );
}

/// The tag ID, directory group, insertion position and bytes of an IFD
/// entry holding XMP, IPTC, Photoshop resources or ICC.
pub(crate) type Embedded = (u16, Group, usize, Vec<u8>);

/// Reads the EXIF tags. Returns the entries that hold other metadata,
/// which a TIFF file reads in their place.
pub(crate) fn extract(
    bytes: &[u8],
    base: u64,
    output: &mut Metadata,
    options: &ReadOptions,
) -> Result<Vec<Embedded>, Error> {
    extract_as(bytes, Group::Ifd0, base, output, options)
}

/// Reads EXIF tags from a TIFF block whose first IFD is `root`, as a CR3
/// file stores ExifIFD and GPS in TIFF blocks of their own.
pub(crate) fn extract_as(
    bytes: &[u8],
    root: Group,
    base: u64,
    output: &mut Metadata,
    options: &ReadOptions,
) -> Result<Vec<Embedded>, Error> {
    extract_with_tracking(bytes, root, base, output, options, None)
}

pub(crate) fn extract_with_tracking(
    bytes: &[u8],
    root: Group,
    base: u64,
    output: &mut Metadata,
    options: &ReadOptions,
    tracking: Option<DirectoryTracking<'_>>,
) -> Result<Vec<Embedded>, Error> {
    let exif = Exif::parse_as(bytes, root, true, tracking)?;
    warn(&exif, base, output);
    Ok(exif.tags(base, output, options, None))
}

pub(crate) fn extract_psp(
    bytes: &[u8],
    base: u64,
    output: &mut Metadata,
    options: &ReadOptions,
) -> Result<(), Error> {
    // Paint Shop Pro stores field offsets relative to the first IFD.
    let exif = Exif::parse_source(
        |offset, size| byte_range(bytes, offset, size).map(Cow::Borrowed),
        MAX_FIELD_BYTES,
        8,
        None,
        Group::Ifd0,
        true,
        None,
    )?;
    warn(&exif, base, output);
    collect_tags(
        &exif.root,
        exif.order,
        base,
        &parent(&exif.root, exif.order, None, exif.tiff_type),
        output,
        options,
        (&mut Vec::new(), false),
    );
    Ok(())
}

impl Exif<'_> {
    /// The data of an IFD0 entry.
    /// The RAW type the reference gives a file read as TIFF: SetARW's
    /// Sony IFD0 with a JPEG SubfileType 1 image and SubIFDs, or
    /// IdentifyRawFile's first Compression that names a RAW format.
    pub(crate) fn raw_type(&self) -> Option<&'static str> {
        let int = |entry: &Entry<'_>| image_values(entry, self.order)?.first().copied();
        let root = &self.root;
        let sony = root
            .entry(0x010f)
            .is_some_and(|entry| field::text(&entry.data).starts_with("SONY"));
        if sony
            && root.entry(0x00fe).and_then(int) == Some(1)
            && root.entry(0x0103).and_then(int) == Some(6)
            && root.entry(0x014a).is_some()
        {
            return Some("ARW");
        }
        fn first(
            directory: &Directory<'_>,
            int: &dyn Fn(&Entry<'_>) -> Option<u64>,
        ) -> Option<&'static str> {
            for entry in &directory.entries {
                if entry.id == 0x0103
                    && let Some(compression) = int(entry)
                    && let Some(&(_, kind)) =
                        RAW_COMPRESSIONS.iter().find(|(id, _)| *id == compression)
                {
                    return Some(kind);
                }
                let children = entry.child.iter().map(|child| &**child);
                let subs = entry.sub_ifds.iter().map(|(_, child)| child);
                if let Some(kind) = children.chain(subs).find_map(|child| first(child, int)) {
                    return Some(kind);
                }
            }
            first(directory.next.as_deref()?, int)
        }
        first(root, &int)
    }

    pub(crate) fn ifd0_entry(&self, id: u16) -> Option<&[u8]> {
        self.root.entry(id).map(|entry| entry.data.as_ref())
    }

    pub(crate) fn ifd0_kind(&self, id: u16) -> Option<Kind> {
        self.root.entry(id).map(|entry| entry.kind)
    }

    pub(crate) fn has_nested_tiff_blocks(&self) -> bool {
        self.tiff_type == Some("TIFF")
            && !self.big
            && self.hdp_version.is_none()
            && self.ifd0_entry(0xc612).is_none()
    }

    /// The tags of the directory tree. `pieces` stands in for the TIFF block
    /// of a TIFF file read from a stream.
    pub(crate) fn tags(
        &self,
        base: u64,
        output: &mut Metadata,
        options: &ReadOptions,
        pieces: Option<&crate::makernotes::Pieces>,
    ) -> Vec<Embedded> {
        let (code, description) = match self.order {
            ByteOrder::Little => ("II", "Little-endian (Intel, II)"),
            ByteOrder::Big => ("MM", "Big-endian (Motorola, MM)"),
        };
        // the reference reports no byte order for BigTIFF
        if !self.big {
            let mut order = Tag::new(Group::File, "ExifByteOrder", code.into());
            order.display = Some(description.into());
            output.tags.push(order);
        }
        let mut embedded = Vec::new();
        let nested = self.has_nested_tiff_blocks();
        let block = match (self.block, pieces) {
            (Some(block), _) => Some(crate::makernotes::TiffBytes::Whole(block)),
            (None, pieces) => pieces.map(crate::makernotes::TiffBytes::Pieces),
        };
        let parent = parent(&self.root, self.order, block, self.tiff_type);
        collect_tags(
            &self.root,
            self.order,
            base,
            &parent,
            output,
            options,
            (&mut embedded, nested),
        );
        if self.tiff_type == Some("SRW") {
            // SRW's two SubIFDs share a group, and the reference adds their
            // binary images after it has read the fields of both.
            let images: Vec<_> = output
                .tags
                .extract_if(.., |tag| {
                    tag.group == Group::SubIfd
                        && tag.location() == "SubIFD"
                        && matches!(tag.name(), "JpgFromRaw" | "ThumbnailImage")
                })
                .collect();
            output.tags.extend(images);
        }
        embedded
    }
}

/// Whether the EXIF block has a maker note, whose own offsets may point
/// anywhere in the file.
/// The Exif::Main tags the reference reads at priority zero outside its
/// priority directory (IFD0), so a later copy does not replace IFD0's.
const LOW_PRIORITY_TAGS: [u16; 19] = [
    0x0100, 0x0101, 0x0102, 0x0103, 0x0106, 0x010e, 0x0112, 0x0115, 0x0116, 0x011a, 0x011b, 0x011c,
    0x0128, 0x013f, 0x0211, 0x0212, 0x0213, 0x0214, 0xa403,
];

/// An entry of an IFD another reader walks, named and converted as the IFD0
/// tag with its id under `location`; `None` when IFD0 has no such tag.
// shortcut: unknown ids are dropped even with unknown tags asked for, list
// them once a file needs it
pub(crate) fn ifd0_tag(
    id: u16,
    kind: Kind,
    data: &[u8],
    order: ByteOrder,
    location: &str,
) -> Option<Tag> {
    let name = catalog::by_id(Group::Ifd0, id)?;
    let mut tag = Tag::new(Group::Ifd0, name, kind.decode(data, order));
    tag.id = TagId::Tiff(id);
    tag.location = Some(location.into());
    tag.stored = Some(data.to_vec());
    if LOW_PRIORITY_TAGS.contains(&id) {
        tag.priority = 0;
    }
    interpret::convert(&mut tag, order);
    Some(tag)
}

/// The reference's ProcessPrintIM: a `PrintIM` header, the version, then
/// numbered 32-bit values, in the EXIF byte order or, when the count does
/// not fit, the other one.
pub(crate) fn print_im(
    data: &[u8],
    offset: u64,
    order: ByteOrder,
    output: &mut Metadata,
    unknown: bool,
) {
    let mut warn = |message: &str| {
        output.diagnostics.push(crate::Diagnostic {
            location: None,
            offset,
            message: message.into(),
        })
    };
    if data.is_empty() {
        return warn("[minor] Empty PrintIM data");
    }
    if data.len() <= 15 {
        return warn("Bad PrintIM data");
    }
    if !data.starts_with(b"PrintIM") {
        return warn("Invalid PrintIM header");
    }
    let fits = |order: ByteOrder| {
        let count = usize::from(order.u16(&data[14..16]));
        (data.len() >= 16 + count * 6).then_some((order, count))
    };
    let other = match order {
        ByteOrder::Little => ByteOrder::Big,
        ByteOrder::Big => ByteOrder::Little,
    };
    let Some((order, count)) = fits(order).or_else(|| fits(other)) else {
        return warn("Bad PrintIM size");
    };
    let version = String::from_utf8_lossy(&data[8..12]).into_owned();
    output.tags.push(Tag::new(
        Group::PrintIm,
        "PrintIMVersion",
        Value::Text(version),
    ));
    // the numbered values have no known meaning, so they are unknown tags
    if !unknown {
        return;
    }
    for item in data[16..16 + count * 6].as_chunks::<6>().0 {
        let value = order.u32(&item[2..]);
        let mut tag = Tag::new(
            Group::PrintIm,
            format!("PrintIM_0x{:04x}", order.u16(item)),
            Value::Unsigned(value.into()),
        );
        tag.display = Some(format!("0x{value:08x}"));
        output.tags.push(tag);
    }
}

/// The reference's print conversion of an EXIF tag, for the tables of
/// other formats that borrow it.
pub(crate) fn print_as(id: u16, name: &str, value: &Value) -> Option<String> {
    print::display(false, id, name, value, ByteOrder::Big)
}

pub(crate) fn has_maker_note(bytes: &[u8]) -> bool {
    Exif::parse(bytes, Group::Ifd0).is_ok_and(|exif| {
        exif.root
            .entry(0x8769)
            .and_then(|entry| entry.child.as_ref())
            .is_some_and(|child| child.entry(0x927c).is_some())
    })
}

/// What a maker note reads beyond itself: IFD0 Make and Model, and the TIFF
/// block when there is one in memory.
fn parent<'a>(
    root: &Directory<'_>,
    order: ByteOrder,
    block: Option<crate::makernotes::TiffBytes<'a>>,
    tiff_type: Option<&'static str>,
) -> Parent<'a> {
    let [make, model, software] = [0x010f, 0x0110, 0x0131].map(|id| {
        root.entry(id)
            .map(|entry| field::text(&entry.data))
            .unwrap_or_default()
    });
    Parent {
        make,
        model,
        block,
        tiff_type: tiff_type.unwrap_or_default(),
        software,
        exif_order: order,
    }
}

fn collect_tags(
    directory: &Directory<'_>,
    order: ByteOrder,
    base: u64,
    parent: &Parent<'_>,
    output: &mut Metadata,
    options: &ReadOptions,
    (embedded, nested): (&mut Vec<Embedded>, bool),
) {
    for entry in &directory.entries {
        if entry.id == 0x014a
            && matches!(directory.group, Group::Ifd0 | Group::Ifd1 | Group::SubIfd)
        {
            for (_, child) in &entry.sub_ifds {
                collect_tags(
                    child,
                    order,
                    base,
                    parent,
                    output,
                    options,
                    (embedded, nested),
                );
            }
            continue;
        }
        if subdirectory(directory.group, entry.id).is_some() {
            if let Some(child) = &entry.child {
                if child.group == Group::MakerNotes {
                    kodak::collect(child, order, output, options);
                } else {
                    collect_tags(
                        child,
                        order,
                        base,
                        parent,
                        output,
                        options,
                        (embedded, nested),
                    );
                }
            }
            continue;
        }
        if directory.group == Group::Ifd0 && entry.id == 0xcea1 {
            crate::xmp::extract_seal(&entry.data, output);
            continue;
        }
        if (directory.group == Group::Ifd0 || nested)
            && matches!(
                entry.id,
                0x02bc | 0x83bb | 0x8568 | 0x8606 | 0x8649 | 0x8773 | 0xc519 | 0xcd41
            )
        {
            embedded.push((
                entry.id,
                directory.group,
                output.tags.len(),
                entry.data.to_vec(),
            ));
            continue;
        }
        if matches!(entry.id, 0x87af..=0x87b1) {
            continue;
        }
        // the reference lists the maker note where its entry is, so its
        // group comes before InteropIFD's
        // shortcut: only Adobe MakN records are read; the CRW, MRW, SR2 and RAF
        // records and the Pentax and Ricoh notes stored here are skipped, add
        // them with fixtures that hold them
        if directory.group == Group::Ifd0
            && entry.id == 0xc634
            && matches!(parent.tiff_type, "ARW" | "SR2")
        {
            if let Some(offset) = entry.data.get(..4) {
                crate::makernotes::sony_sr2(order.u32(offset), order, parent, output, options);
            }
            continue;
        }
        if directory.group == Group::Ifd0 && entry.id == 0xc634 {
            if let Some(note) = dng::maker_note(&entry.data) {
                // the note is read where it was in the original file, with no
                // access to the values the converter left behind
                let at = base + entry.offset + note.offset as u64;
                let original = Parent {
                    block: None,
                    ..parent.clone()
                };
                crate::makernotes::extract(
                    note.data,
                    note.original.into(),
                    at as i64 - i64::from(note.original),
                    note.order,
                    &original,
                    output,
                    options,
                );
            }
            continue;
        }
        if entry.id == 0xc7d5 && entry.data.starts_with(b"Nikon\0") {
            crate::makernotes::nikon_nef_info(&entry.data, parent, output, options);
            continue;
        }
        if entry.id == 0xc4a5
            && matches!(
                directory.group,
                Group::Ifd0 | Group::Ifd1 | Group::SubIfd | Group::ExifIfd
            )
        {
            print_im(
                &entry.data,
                base + entry.offset,
                order,
                output,
                options.unknown_tags,
            );
            continue;
        }
        if directory.group == Group::ExifIfd && entry.id == 0x927c {
            crate::makernotes::extract(
                &entry.data,
                entry.offset,
                base as i64,
                order,
                parent,
                output,
                options,
            );
        }
        if directory.panasonic
            && let Some(tags) = panasonic_raw::subdirectory(entry.id, &entry.data, order)
        {
            output.tags.extend(tags);
            continue;
        }
        let tags = directory.preview_tags();
        let name = match (directory.preview_name(), tags) {
            (Some("ThumbnailImage"), Some((start, _))) if entry.id == start => {
                Some("ThumbnailOffset".to_owned())
            }
            (Some("ThumbnailImage"), Some((_, length))) if entry.id == length => {
                Some("ThumbnailLength".to_owned())
            }
            (Some(preview), Some((start, _))) if entry.id == start => {
                Some(format!("{preview}Start"))
            }
            (Some(preview), Some((_, length))) if entry.id == length => {
                Some(format!("{preview}Length"))
            }
            _ if directory.panasonic => panasonic_raw::name(entry.id).map(str::to_owned),
            // the JPEG pointer is a thumbnail only in IFD1
            _ if matches!(entry.id, 0x0201 | 0x0202)
                && matches!(
                    directory.group,
                    Group::Ifd0 | Group::ExifIfd | Group::InteropIfd
                ) =>
            {
                Some(
                    if entry.id == 0x0201 {
                        "OtherImageStart"
                    } else {
                        "OtherImageLength"
                    }
                    .into(),
                )
            }
            _ => catalog::by_id(directory.group, entry.id)
                .or_else(|| {
                    let gps = match directory.group {
                        Group::Gps => true,
                        Group::Ifd0
                        | Group::Ifd1
                        | Group::SubIfd
                        | Group::ExifIfd
                        | Group::InteropIfd => false,
                        _ => return None,
                    };
                    print::named(gps, entry.id)
                        .filter(|(_, flags, _)| flags & print::UNKNOWN == 0 || options.unknown_tags)
                        .map(|(name, _, _)| name)
                })
                .map(str::to_owned),
        };
        let name = match name {
            Some(name) if name == "MakerNote" && !options.unknown_tags => continue,
            Some(name) => name,
            None if options.unknown_tags => format!("Unknown_0x{:04x}", entry.id),
            None => continue,
        };
        // the reference reads some tags in its own format, whatever the file says
        let forced = match directory.group {
            Group::Ifd0 | Group::Ifd1 | Group::SubIfd | Group::ExifIfd | Group::InteropIfd => {
                print::named(false, entry.id)
            }
            Group::Gps => print::named(true, entry.id),
            _ => None,
        }
        .and_then(|(_, _, kind)| Kind::from_id(kind));
        let value = forced.unwrap_or(entry.kind).decode(&entry.data, order);
        // the reference's RawConv drops an empty PanasonicTitle
        if matches!(entry.id, 0xc6d2 | 0xc6d3) && value == Value::Text(String::new()) {
            continue;
        }
        let mut tag = Tag::new(directory.group, name, value);
        tag.id = TagId::Tiff(entry.id);
        tag.location = directory.location.clone();
        tag.stored = Some(entry.data.to_vec());
        // the reference reads IFD1 at priority zero: the first of a repeated tag wins
        if directory.group == Group::Ifd1 {
            tag.priority = 0;
        }
        // the reference's IsOffset tags count from the start of the file
        let offsets = matches!(
            directory.group,
            Group::Ifd0 | Group::Ifd1 | Group::SubIfd | Group::ExifIfd | Group::InteropIfd
        ) && OFFSET_TAGS.contains(&entry.id);
        if offsets || tags.is_some_and(|(start, _)| entry.id == start) {
            let absolute =
                |value: &Value| value.as_u64().and_then(|offset| base.checked_add(offset));
            tag.converted = match tag.raw_value() {
                Value::List(items) => items
                    .iter()
                    .map(|item| absolute(item).map(Value::Unsigned))
                    .collect::<Option<Vec<_>>>()
                    .map(Value::List),
                value => absolute(value).map(Value::Unsigned),
            };
        }
        if directory.panasonic && panasonic_raw::own(entry.id) {
            panasonic_raw::convert(&mut tag, entry.id, order);
        } else {
            if let Some(message) = interpret::convert(&mut tag, order) {
                output.diagnostics.push(crate::Diagnostic {
                    location: None,
                    offset: base + entry.offset,
                    message,
                });
            }
        }
        // the JPEG preview of a Panasonic RAW file holds its full EXIF, read
        // as a second document before the preview itself is stored
        if directory.panasonic && entry.id == 0x002e {
            output.tags.extend(
                embedded_jpeg(&entry.data, base + entry.offset, options).unwrap_or_default(),
            );
        }
        output.tags.push(tag);
    }
    geotiff::extract(
        directory,
        order,
        base,
        output,
        options.extract_geo_tiff_blocks,
    );
    if let (Some(name), Some(image)) = (directory.preview_name(), &directory.preview_data)
        && !image.is_empty()
        && &image[..] != b"none"
    {
        if name == "PreviewJXL" && !is_jxl(image) {
            output.diagnostics.push(crate::Diagnostic {
                location: None,
                offset: base,
                message: "[minor] PreviewJXL is not a valid JXL image".into(),
            });
        } else {
            let mut image = image.to_vec();
            if image.get(1..4) == Some(&[0xd8, 0xff, 0xdb]) {
                // the reference repairs a damaged first SOI byte
                image[0] = 0xff;
            }
            let mut tag = Tag::new(directory.group, name, Value::Bytes(image));
            tag.location = directory.location.clone();
            output.tags.push(tag);
        }
    }
    if let Some((name, image)) = &directory.rebuilt {
        let mut tag = Tag::new(directory.group, *name, Value::Bytes(image.clone()));
        tag.location = directory.location.clone();
        output.tags.push(tag);
    }
    if let Some(image) = directory
        .thumbnail
        .as_deref()
        .filter(|data| !data.is_empty())
    {
        output.tags.push(Tag::new(
            Group::Ifd1,
            "ThumbnailImage",
            Value::Bytes(image.to_vec()),
        ));
    }
    if let Some(next) = &directory.next {
        collect_tags(
            next,
            order,
            base,
            parent,
            output,
            options,
            (embedded, nested),
        );
    }
}

/// A bare codestream or a JXL container.
fn is_jxl(data: &[u8]) -> bool {
    data.starts_with(b"\xff\x0a")
        || data.starts_with(b"\0\0\0\x0cJXL \r\n") && data.get(16..24) == Some(b"ftypjxl ")
}

/// The metadata of a JPEG preview inside a RAW file at `offset`, or None
/// when it is not a JPEG. Its file type and composites are not its own: the
/// reference makes composites once. A RW2 preview is the reference's
/// document 1, whose groups merge with the file's in its output.
pub(crate) fn embedded_jpeg(data: &[u8], offset: u64, options: &ReadOptions) -> Option<Vec<Tag>> {
    let jpeg = crate::formats::jpeg::read(&mut std::io::Cursor::new(data), options).ok()?;
    let tags = jpeg
        .tags
        .into_iter()
        .filter(|tag| {
            !matches!(tag.group, Group::Composite | Group::ExifTool)
                && !(tag.group == Group::File
                    && matches!(tag.name(), "FileType" | "FileTypeExtension" | "MIMEType"))
        })
        .map(|mut tag| {
            // the reference reads the document with the file's offsets
            // shortcut: only the thumbnail and maker-note preview offsets
            // move, add others when a fixture shows them
            if matches!(tag.name(), "ThumbnailOffset" | "PreviewImageStart")
                && let Some(start) = tag
                    .value()
                    .as_u64()
                    .and_then(|start| start.checked_add(offset))
            {
                tag.converted = Some(Value::Unsigned(start));
            }
            tag
        })
        .collect();
    Some(tags)
}
