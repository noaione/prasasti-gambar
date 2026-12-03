mod catalog;
mod field;
mod interpret;
mod write;

use std::borrow::Cow;
use std::collections::HashSet;

use crate::{ByteOrder, Error, Group, Metadata, ReadOptions, Tag, TagId, Value};

use self::field::Entry;

pub(crate) use field::Kind;
pub(crate) use interpret::composites;
pub(crate) use write::{apply, apply_embedded, apply_file, writes};

const MAX_IFDS: usize = 32;
const MAX_FIELD_BYTES: usize = 4 * u16::MAX as usize;

struct Directory<'a> {
    group: Group,
    location: Option<Box<str>>,
    entries: Vec<Entry<'a>>,
    next: Option<Box<Directory<'a>>>,
    thumbnail: Option<&'a [u8]>,
}

impl<'a> Directory<'a> {
    fn new(group: Group) -> Self {
        Self {
            group,
            location: None,
            entries: Vec::new(),
            next: None,
            thumbnail: None,
        }
    }

    fn entry(&self, id: u16) -> Option<&Entry<'a>> {
        self.entries.iter().find(|entry| entry.id == id)
    }
}

struct Exif<'a> {
    order: ByteOrder,
    /// BigTIFF, with 64-bit counts and offsets.
    big: bool,
    root: Directory<'a>,
}

struct Parser<'a> {
    order: ByteOrder,
    big: bool,
    bytes: &'a [u8],
    visited: HashSet<u32>,
    field_bytes: usize,
    sub_ifd_count: usize,
}

fn subdirectory(group: Group, id: u16) -> Option<Group> {
    match (group, id) {
        (Group::Ifd0, 0x8769) => Some(Group::ExifIfd),
        (Group::Ifd0, 0x8825) => Some(Group::Gps),
        (Group::ExifIfd, 0xa005) => Some(Group::InteropIfd),
        _ => None,
    }
}

fn byte_range(bytes: &[u8], offset: u32, size: usize) -> Result<&[u8], Error> {
    let offset = usize::try_from(offset).map_err(|_| Error::InvalidExif("offset is too large"))?;
    let end = offset
        .checked_add(size)
        .ok_or(Error::InvalidExif("range is too large"))?;
    bytes
        .get(offset..end)
        .ok_or(Error::InvalidExif("offset outside the TIFF block"))
}

impl<'a> Parser<'a> {
    /// An offset field: four bytes, or eight in BigTIFF.
    fn link(&self, bytes: &[u8]) -> Result<u32, Error> {
        if self.big {
            u32::try_from(self.order.u64(bytes))
                .map_err(|_| Error::InvalidExif("offset is too large"))
        } else {
            Ok(self.order.u32(bytes))
        }
    }

    fn directory(&mut self, group: Group, offset: u32) -> Result<Directory<'a>, Error> {
        if offset < 8 || self.visited.len() >= MAX_IFDS || !self.visited.insert(offset) {
            return Err(Error::InvalidExif("invalid or repeated directory offset"));
        }
        // classic TIFF: a 2-byte count, 12-byte entries and a 4-byte link;
        // BigTIFF: 8, 20 and 8 bytes
        let (head, width, link) = if self.big { (8, 20, 8) } else { (2, 12, 4) };
        let count = if self.big {
            usize::try_from(self.order.u64(byte_range(self.bytes, offset, 8)?))
                .ok()
                .filter(|count| *count <= usize::from(u16::MAX))
                .ok_or(Error::InvalidExif("too many directory entries"))?
        } else {
            usize::from(self.order.u16(byte_range(self.bytes, offset, 2)?))
        };
        let fields = byte_range(self.bytes, offset, head + width * count + link)?;
        let mut directory = Directory::new(group);
        for raw in fields[head..head + width * count].chunks_exact(width) {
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
                .filter(|size| *size <= MAX_FIELD_BYTES)
                .ok_or(Error::InvalidExif("too much referenced field data"))?;
            let data = if size <= link {
                &value[..size]
            } else {
                byte_range(self.bytes, self.link(value)?, size)?
            };
            let mut entry = Entry {
                id,
                kind,
                count,
                data: Cow::Borrowed(data),
                child: None,
                sub_ifds: Vec::new(),
            };
            if let Some(child_group) = subdirectory(group, id) {
                let child_offset = entry
                    .integer(self.order)
                    .ok_or(Error::InvalidExif("invalid subdirectory pointer"))?;
                if child_offset != 0 {
                    entry.child = Some(Box::new(self.directory(child_group, child_offset)?));
                }
            }
            if id == 0x014a && matches!(group, Group::Ifd0 | Group::Ifd1 | Group::SubIfd) {
                let width = match kind {
                    Kind::Long | Kind::Ifd => 4,
                    Kind::Long8 | Kind::Ifd8 => 8,
                    _ => return Err(Error::InvalidExif("invalid SubIFD offset type")),
                };
                for (index, value) in data.chunks_exact(width).enumerate() {
                    let offset = if width == 4 {
                        self.order.u32(value)
                    } else {
                        u32::try_from(self.order.u64(value))
                            .map_err(|_| Error::InvalidExif("SubIFD offset is too large"))?
                    };
                    if offset != 0 {
                        let number = self.sub_ifd_count;
                        self.sub_ifd_count += 1;
                        let mut child = self.directory(Group::SubIfd, offset)?;
                        if number != 0 {
                            child.location = Some(format!("SubIFD{number}").into());
                        }
                        entry.sub_ifds.push((index, child));
                    }
                }
            }
            directory.entries.push(entry);
        }

        if group == Group::Ifd1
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
            directory.thumbnail = Some(byte_range(self.bytes, offset, size)?);
        }

        let next = self.link(&fields[head + width * count..])?;
        if next != 0 {
            if !matches!(group, Group::Ifd0 | Group::Ifd1) {
                return Err(Error::InvalidExif(
                    "unexpected next IFD in an EXIF subdirectory",
                ));
            }
            directory.next = Some(Box::new(self.directory(Group::Ifd1, next)?));
        }
        Ok(directory)
    }
}

impl<'a> Exif<'a> {
    fn parse(bytes: &'a [u8]) -> Result<Self, Error> {
        let header = bytes
            .get(..8)
            .ok_or(Error::InvalidExif("truncated TIFF header"))?;
        let (order, big) = match &header[..4] {
            b"II\x2a\0" => (ByteOrder::Little, false),
            b"MM\0\x2a" => (ByteOrder::Big, false),
            b"II\x2b\0" => (ByteOrder::Little, true),
            b"MM\0\x2b" => (ByteOrder::Big, true),
            _ => return Err(Error::InvalidExif("invalid TIFF signature")),
        };
        let mut parser = Parser {
            order,
            big,
            bytes,
            visited: HashSet::new(),
            field_bytes: 0,
            sub_ifd_count: 0,
        };
        let root_offset = if big {
            // the offset size, always 8, then a reserved zero
            if order.u16(&header[4..]) != 8 || order.u16(&header[6..]) != 0 {
                return Err(Error::InvalidExif("invalid BigTIFF header"));
            }
            parser.link(byte_range(bytes, 8, 8)?)?
        } else {
            order.u32(&header[4..])
        };
        let root = parser.directory(Group::Ifd0, root_offset)?;
        Ok(Self { order, big, root })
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
    let exif = Exif::parse(bytes)?;
    let (code, description) = match exif.order {
        ByteOrder::Little => ("II", "Little-endian (Intel, II)"),
        ByteOrder::Big => ("MM", "Big-endian (Motorola, MM)"),
    };
    // the reference reports no byte order for BigTIFF
    if !exif.big {
        let mut order = Tag::new(Group::File, "ExifByteOrder", code.into());
        order.display = Some(description.into());
        output.tags.push(order);
    }
    let mut embedded = Vec::new();
    collect_tags(&exif.root, exif.order, base, output, options, &mut embedded);
    Ok(embedded)
}

/// The data of an IFD0 entry.
pub(crate) fn ifd0_entry(bytes: &[u8], id: u16) -> Option<Vec<u8>> {
    let exif = Exif::parse(bytes).ok()?;
    exif.root.entry(id).map(|entry| entry.data.to_vec())
}

/// Whether the EXIF block has a maker note, whose own offsets may point
/// anywhere in the file.
pub(crate) fn has_maker_note(bytes: &[u8]) -> bool {
    Exif::parse(bytes).is_ok_and(|exif| {
        exif.root
            .entry(0x8769)
            .and_then(|entry| entry.child.as_ref())
            .is_some_and(|child| child.entry(0x927c).is_some())
    })
}

fn collect_tags(
    directory: &Directory<'_>,
    order: ByteOrder,
    base: u64,
    output: &mut Metadata,
    options: &ReadOptions,
    embedded: &mut Vec<Embedded>,
) {
    for entry in &directory.entries {
        if entry.id == 0x014a
            && matches!(directory.group, Group::Ifd0 | Group::Ifd1 | Group::SubIfd)
        {
            for (_, child) in &entry.sub_ifds {
                collect_tags(child, order, base, output, options, embedded);
            }
            continue;
        }
        if subdirectory(directory.group, entry.id).is_some() {
            if let Some(child) = &entry.child {
                collect_tags(child, order, base, output, options, embedded);
            }
            continue;
        }
        if directory.group == Group::Ifd0 && matches!(entry.id, 0x02bc | 0x83bb | 0x8649 | 0x8773) {
            embedded.push((entry.id, output.tags.len(), entry.data.to_vec()));
            continue;
        }
        let name = match catalog::by_id(directory.group, entry.id) {
            Some("MakerNote") if !options.unknown_tags => continue,
            Some(name) => name.to_owned(),
            None if options.unknown_tags => format!("Unknown_0x{:04x}", entry.id),
            None => continue,
        };
        let mut tag = Tag::new(directory.group, name, entry.kind.decode(&entry.data, order));
        tag.id = TagId::Tiff(entry.id);
        tag.location = directory.location.clone();
        tag.stored = Some(entry.data.to_vec());
        if directory.group == Group::Ifd1
            && entry.id == 0x0201
            && let Some(offset) = tag.raw_value().as_u64()
        {
            tag.converted = base.checked_add(offset).map(Value::Unsigned);
        }
        interpret::convert(&mut tag, order);
        output.tags.push(tag);
    }
    if let Some(image) = directory.thumbnail.filter(|data| !data.is_empty()) {
        output.tags.push(Tag::new(
            Group::Ifd1,
            "ThumbnailImage",
            Value::Bytes(image.to_vec()),
        ));
    }
    if let Some(next) = &directory.next {
        collect_tags(next, order, base, output, options, embedded);
    }
}
