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
pub(crate) use write::{apply, writes};

const MAX_IFDS: usize = 32;
const MAX_FIELD_BYTES: usize = 4 * u16::MAX as usize;

struct Directory<'a> {
    group: Group,
    entries: Vec<Entry<'a>>,
    next: Option<Box<Directory<'a>>>,
    thumbnail: Option<&'a [u8]>,
}

impl<'a> Directory<'a> {
    fn new(group: Group) -> Self {
        Self {
            group,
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
    root: Directory<'a>,
}

struct Parser<'a> {
    order: ByteOrder,
    bytes: &'a [u8],
    visited: HashSet<u32>,
    field_bytes: usize,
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
    fn directory(&mut self, group: Group, offset: u32) -> Result<Directory<'a>, Error> {
        if offset < 8 || self.visited.len() >= MAX_IFDS || !self.visited.insert(offset) {
            return Err(Error::InvalidExif("invalid or repeated directory offset"));
        }
        let count = usize::from(self.order.u16(byte_range(self.bytes, offset, 2)?));
        let fields = byte_range(self.bytes, offset, 6 + 12 * count)?;
        let mut directory = Directory::new(group);
        for raw in fields[2..2 + 12 * count].as_chunks::<12>().0 {
            let id = self.order.u16(raw);
            let kind = Kind::from_id(self.order.u16(&raw[2..]))
                .ok_or(Error::InvalidExif("unsupported TIFF field type"))?;
            let count = self.order.u32(&raw[4..]);
            let size = usize::try_from(count)
                .ok()
                .and_then(|count| count.checked_mul(kind.width()))
                .ok_or(Error::InvalidExif("field size overflow"))?;
            self.field_bytes = self
                .field_bytes
                .checked_add(size)
                .filter(|size| *size <= MAX_FIELD_BYTES)
                .ok_or(Error::InvalidExif("too much referenced field data"))?;
            let data = if size <= 4 {
                &raw[8..8 + size]
            } else {
                byte_range(self.bytes, self.order.u32(&raw[8..]), size)?
            };
            let mut entry = Entry {
                id,
                kind,
                count,
                data: Cow::Borrowed(data),
                child: None,
            };
            if let Some(child_group) = subdirectory(group, id) {
                let child_offset = entry
                    .integer(self.order)
                    .ok_or(Error::InvalidExif("invalid subdirectory pointer"))?;
                if child_offset != 0 {
                    entry.child = Some(Box::new(self.directory(child_group, child_offset)?));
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

        let next = self.order.u32(&fields[2 + 12 * count..]);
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
        let order = match &header[..4] {
            b"II\x2a\0" => ByteOrder::Little,
            b"MM\0\x2a" => ByteOrder::Big,
            _ => return Err(Error::InvalidExif("invalid TIFF signature")),
        };
        let root_offset = order.u32(&header[4..]);
        let mut parser = Parser {
            order,
            bytes,
            visited: HashSet::new(),
            field_bytes: 0,
        };
        let root = parser.directory(Group::Ifd0, root_offset)?;
        Ok(Self { order, root })
    }
}

pub(crate) fn extract(
    bytes: &[u8],
    base: u64,
    output: &mut Metadata,
    options: &ReadOptions,
) -> Result<(), Error> {
    let exif = Exif::parse(bytes)?;
    let (code, description) = match exif.order {
        ByteOrder::Little => ("II", "Little-endian (Intel, II)"),
        ByteOrder::Big => ("MM", "Big-endian (Motorola, MM)"),
    };
    let mut order = Tag::new(Group::File, "ExifByteOrder", code.into());
    order.display = Some(description.into());
    output.tags.push(order);
    collect_tags(&exif.root, exif.order, base, output, options);
    Ok(())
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
) {
    for entry in &directory.entries {
        if subdirectory(directory.group, entry.id).is_some() {
            if let Some(child) = &entry.child {
                collect_tags(child, order, base, output, options);
            }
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
        collect_tags(next, order, base, output, options);
    }
}
