mod catalog;
mod dng;
mod field;
mod geotiff;
mod geotiff_catalog;
mod interpret;
mod jis;
mod panasonic_raw;
mod rebuild;
mod write;

use std::borrow::Cow;
use std::collections::HashSet;
use std::io::{Read, Seek, SeekFrom};

use crate::makernotes::Parent;
use crate::{ByteOrder, Error, Group, Metadata, ReadOptions, Tag, TagId, Value};

use self::field::Entry;

pub(crate) use field::Kind;
pub(crate) use interpret::{composites, dms, lens_info};
pub(crate) use write::{apply, apply_embedded, apply_file, avoided, writes};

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
    /// as a preview: its offset, size and offset tag (0x0111 for a strip,
    /// 0x0201 for a JPEG pointer), and its bytes once loaded.
    preview: Option<(u64, usize, u16)>,
    preview_data: Option<Cow<'a, [u8]>>,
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
            rebuilt: None,
            panasonic: false,
        }
    }

    /// The reference's name for this directory's JPEG preview.
    fn preview_name(&self) -> Option<&'static str> {
        let (_, _, tag) = self.preview?;
        let raw = match tag {
            0x0111 => self.location.as_deref() == Some("SubIFD2"),
            _ => self.group == Group::SubIfd || self.location.as_deref() == Some("IFD2"),
        };
        Some(if raw { "JpgFromRaw" } else { "PreviewImage" })
    }

    /// The offset and length tags of the preview.
    fn preview_tags(&self) -> Option<(u16, u16)> {
        let (_, _, tag) = self.preview?;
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
        if let Some((offset, size, _)) = self.preview {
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
    order: ByteOrder,
    /// BigTIFF, with 64-bit counts and offsets.
    pub(crate) big: bool,
    pub(crate) hdp_version: Option<u8>,
    root: Directory<'a>,
    /// The whole TIFF block when it was parsed from memory, where maker
    /// notes may keep values outside themselves.
    pub(crate) block: Option<&'a [u8]>,
    /// The TIFF type of a TIFF file, as `Parser::tiff_type`.
    pub(crate) tiff_type: Option<&'static str>,
}

struct Parser<F> {
    order: ByteOrder,
    big: bool,
    bytes: F,
    visited: HashSet<u64>,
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
        (Group::ExifIfd, 0xa005) => Some(Group::InteropIfd),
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

impl<'a, F: FnMut(u64, usize) -> Result<Cow<'a, [u8]>, Error>> Parser<F> {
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

    fn directory(
        &mut self,
        group: Group,
        offset: u64,
        location: Option<Box<str>>,
    ) -> Result<Directory<'a>, Error> {
        if offset < 8 || self.visited.len() >= MAX_IFDS || !self.visited.insert(offset) {
            return Err(Error::InvalidExif("invalid or repeated directory offset"));
        }
        // classic TIFF: a 2-byte count, 12-byte entries and a 4-byte link;
        // BigTIFF: 8, 20 and 8 bytes
        let (head, width, link) = if self.big { (8, 20, 8) } else { (2, 12, 4) };
        let count = if self.big {
            usize::try_from(self.order.u64(&(self.bytes)(offset, 8)?))
                .ok()
                .filter(|count| *count <= usize::from(u16::MAX))
                .ok_or(Error::InvalidExif("too many directory entries"))?
        } else {
            usize::from(self.order.u16(&(self.bytes)(offset, 2)?))
        };
        let fields = (self.bytes)(offset, head + width * count + link)?;
        let mut directory = Directory::new(group);
        directory.location = location;
        directory.panasonic = group == Group::Ifd0 && matches!(self.tiff_type, Some("RW2" | "RWL"));
        for (index, raw) in fields[head..head + width * count]
            .chunks_exact(width)
            .enumerate()
        {
            let id = self.order.u16(raw);
            let kind = Kind::from_id(self.order.u16(&raw[2..]))
                .ok_or(Error::InvalidExif("unsupported TIFF field type"))?;
            let count = if self.big {
                u32::try_from(self.order.u64(&raw[4..]))
                    .map_err(|_| Error::InvalidExif("field size overflow"))?
            } else {
                self.order.u32(&raw[4..])
            };
            let value = &raw[width - link..];
            let size = usize::try_from(count)
                .ok()
                .and_then(|count| count.checked_mul(kind.width()))
                .ok_or(Error::InvalidExif("field size overflow"))?;
            self.field_bytes = self
                .field_bytes
                .checked_add(size)
                .filter(|size| *size <= self.field_limit)
                .ok_or(Error::InvalidExif("too much referenced field data"))?;
            let mut offset = 0;
            let data = if size <= link {
                let start = head + width * (index + 1) - link;
                match &fields {
                    Cow::Borrowed(fields) => Cow::Borrowed(&fields[start..start + size]),
                    Cow::Owned(_) => Cow::Owned(value[..size].to_vec()),
                }
            } else {
                offset = self.link(value);
                (self.bytes)(offset, size)?
            };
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
                    entry.child =
                        Some(Box::new(self.directory(child_group, child_offset, None)?));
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
                        entry.sub_ifds.push((index, self.sub_ifd(offset)?));
                    }
                }
            }
            directory.entries.push(entry);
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
            directory.thumbnail = Some((self.bytes)(offset, size)?);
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
        let pair = if preview {
            Some((0x0111, 0x0117))
        } else {
            pointer.then_some((0x0201, 0x0202))
        };
        if let Some((start, length)) = pair
            && let (Some(offset), Some(size)) = (integer(start), integer(length))
            && let Ok(size) = usize::try_from(size)
        {
            directory.preview = Some((offset, size, start));
        }

        let next = self.link(&fields[head + width * count..]);
        if next != 0 {
            directory.next = Some(Box::new(match group {
                Group::Ifd0 | Group::Ifd1 => {
                    self.chain += 1;
                    let number = self.chain;
                    // the reference numbers the IFDs after IFD1 in its group
                    let location = (number > 1).then(|| format!("IFD{number}").into());
                    self.directory(Group::Ifd1, next, location)?
                }
                Group::SubIfd => self.sub_ifd(next)?,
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

impl<'a> Exif<'a> {
    fn parse(bytes: &'a [u8], root: Group) -> Result<Self, Error> {
        if bytes.len() < 8 {
            return Err(Error::InvalidExif("truncated TIFF header"));
        }
        let mut exif = Self::parse_source(
            |offset, size| byte_range(bytes, offset, size).map(Cow::Borrowed),
            MAX_FIELD_BYTES,
            0,
            None,
            root,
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
    ) -> Result<Self, Error> {
        let header = bytes(0, 8)?;
        let (order, big, hdp_version) = match &header[..4] {
            b"II\x2a\0" => (ByteOrder::Little, false, None),
            b"MM\0\x2a" => (ByteOrder::Big, false, None),
            b"II\x2b\0" => (ByteOrder::Little, true, None),
            b"MM\0\x2b" => (ByteOrder::Big, true, None),
            // Panasonic RAW: a TIFF with its own identifier, only as a file
            b"IIU\0" if tiff_type.is_some() => (ByteOrder::Little, false, None),
            [b'I', b'I', 0xbc, version @ (0 | 1)] => (ByteOrder::Little, false, Some(*version)),
            _ => return Err(Error::InvalidExif("invalid TIFF signature")),
        };
        // Canon's signature after the header makes a TIFF file a CR2
        let tiff_type = match tiff_type {
            Some(kind) if &header[..4] == b"IIU\0" => {
                Some(if kind == "RWL" { "RWL" } else { "RW2" })
            }
            Some(_)
                if !big
                    && hdp_version.is_none()
                    && order.u32(&header[4..]) >= 16
                    && bytes(8, 4).is_ok_and(|sig| &sig[..] == b"CR\x02\0") =>
            {
                Some("CR2")
            }
            other => other,
        };
        let mut parser = Parser {
            order,
            big,
            bytes,
            visited: HashSet::new(),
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
    let exif = Exif::parse_source(source, field_limit, 0, Some(tiff_type), Group::Ifd0)?;
    Ok((exif, len, end))
}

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

/// An IFD0 entry holding another metadata block (XMP, IPTC, Photoshop
/// resources, ICC), the number of tags read before it, and its data.
pub(crate) type Embedded = (u16, usize, Vec<u8>);

/// Reads the EXIF tags. Returns the IFD0 entries that hold other metadata,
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
    let exif = Exif::parse(bytes, root)?;
    Ok(exif.tags(base, output, options))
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
    )?;
    collect_tags(
        &exif.root,
        exif.order,
        base,
        &parent(&exif.root, exif.order, None),
        output,
        options,
        &mut Vec::new(),
    );
    Ok(())
}

impl Exif<'_> {
    /// The data of an IFD0 entry.
    pub(crate) fn ifd0_entry(&self, id: u16) -> Option<&[u8]> {
        self.root.entry(id).map(|entry| entry.data.as_ref())
    }

    pub(crate) fn ifd0_kind(&self, id: u16) -> Option<Kind> {
        self.root.entry(id).map(|entry| entry.kind)
    }

    pub(crate) fn tags(
        &self,
        base: u64,
        output: &mut Metadata,
        options: &ReadOptions,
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
        let parent = parent(&self.root, self.order, self.block);
        collect_tags(
            &self.root,
            self.order,
            base,
            &parent,
            output,
            options,
            &mut embedded,
        );
        embedded
    }
}

/// Whether the EXIF block has a maker note, whose own offsets may point
/// anywhere in the file.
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
fn parent<'a>(root: &Directory<'_>, order: ByteOrder, block: Option<&'a [u8]>) -> Parent<'a> {
    let [make, model] = [0x010f, 0x0110].map(|id| {
        root.entry(id)
            .map(|entry| field::text(&entry.data))
            .unwrap_or_default()
    });
    Parent {
        make,
        model,
        block,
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
    embedded: &mut Vec<Embedded>,
) {
    for entry in &directory.entries {
        if entry.id == 0x014a
            && matches!(directory.group, Group::Ifd0 | Group::Ifd1 | Group::SubIfd)
        {
            for (_, child) in &entry.sub_ifds {
                collect_tags(child, order, base, parent, output, options, embedded);
            }
            continue;
        }
        if subdirectory(directory.group, entry.id).is_some() {
            if let Some(child) = &entry.child {
                collect_tags(child, order, base, parent, output, options, embedded);
            }
            continue;
        }
        if directory.group == Group::Ifd0 && matches!(entry.id, 0x02bc | 0x83bb | 0x8649 | 0x8773) {
            embedded.push((entry.id, output.tags.len(), entry.data.to_vec()));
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
            (Some(preview), Some((start, _))) if entry.id == start => {
                Some(format!("{preview}Start"))
            }
            (Some(preview), Some((_, length))) if entry.id == length => {
                Some(format!("{preview}Length"))
            }
            _ if directory.panasonic => panasonic_raw::name(entry.id).map(str::to_owned),
            _ => catalog::by_id(directory.group, entry.id).map(str::to_owned),
        };
        let name = match name {
            Some(name) if name == "MakerNote" && !options.unknown_tags => continue,
            Some(name) => name,
            None if options.unknown_tags => format!("Unknown_0x{:04x}", entry.id),
            None => continue,
        };
        let mut tag = Tag::new(directory.group, name, entry.kind.decode(&entry.data, order));
        tag.id = TagId::Tiff(entry.id);
        tag.location = directory.location.clone();
        tag.stored = Some(entry.data.to_vec());
        if (directory.group == Group::Ifd1 && entry.id == 0x0201
            || tags.is_some_and(|(start, _)| entry.id == start))
            && let Some(offset) = tag.raw_value().as_u64()
        {
            tag.converted = base.checked_add(offset).map(Value::Unsigned);
        }
        if directory.panasonic && panasonic_raw::own(entry.id) {
            panasonic_raw::convert(&mut tag, entry.id, order);
        } else {
            if let Some(message) = interpret::convert(&mut tag, order) {
                output.diagnostics.push(crate::Diagnostic {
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
        let mut image = image.to_vec();
        if image.get(1..4) == Some(&[0xd8, 0xff, 0xdb]) {
            // the reference repairs a damaged first SOI byte
            image[0] = 0xff;
        }
        let mut tag = Tag::new(directory.group, name, Value::Bytes(image));
        tag.location = directory.location.clone();
        output.tags.push(tag);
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
        collect_tags(next, order, base, parent, output, options, embedded);
    }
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
