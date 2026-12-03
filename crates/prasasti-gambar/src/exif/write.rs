use crate::jpeg::Density;
use crate::{ByteOrder, Edit, EditOutcome, Error, Group, TagSelector, WriteOptions, WriteReport};

use super::field::{Entry, Kind};
use super::{Directory, Exif, catalog};

const MAX_TIFF_LENGTH: usize = u16::MAX as usize - 8;

type EditResult = (Option<Vec<u8>>, WriteReport);

pub(crate) fn apply(
    existing: Option<&[u8]>,
    edits: &[Edit],
    options: &WriteOptions,
    density: Option<Density>,
) -> Result<EditResult, Error> {
    let mut report = WriteReport {
        outcomes: Vec::with_capacity(edits.len()),
        warnings: Vec::new(),
    };
    if edits.is_empty() {
        return Ok((None, report));
    }
    let mut tiff = existing.map(Exif::parse).transpose()?;
    for edit in edits {
        let applied = match edit {
            Edit::ClearExif => tiff.take().is_some(),
            Edit::Set(selector, value) => {
                let (group, id, kind) = resolve(selector)?;
                let tiff = tiff.get_or_insert_with(|| fresh(options.new_exif_byte_order, density));
                let bytes = kind.encode(value, tiff.order).ok_or_else(|| {
                    invalid_value(selector, "value does not fit the TIFF field type")
                })?;
                if bytes.len() > MAX_TIFF_LENGTH {
                    return Err(Error::ExifTooLarge);
                }
                validate_value(selector, group, id, kind, &bytes, tiff.order)?;
                let byte_order = tiff.order;
                let target = directory_mut(&mut tiff.root, group, byte_order, true)
                    .expect("write target is a TIFF directory");
                target.entries.retain(|entry| entry.id != id);
                target.entries.push(Entry::owned(id, kind, bytes));
                true
            }
            Edit::Remove(selector) => {
                let (group, id, _) = resolve(selector)?;
                tiff.as_mut()
                    .and_then(|tiff| directory_mut(&mut tiff.root, group, tiff.order, false))
                    .is_some_and(|target| {
                        let before = target.entries.len();
                        target.entries.retain(|entry| entry.id != id);
                        target.entries.len() != before
                    })
            }
        };
        report.outcomes.push(if applied {
            EditOutcome::Applied
        } else {
            EditOutcome::Absent
        });
    }

    let replacement = if report.changed()
        && let Some(mut tiff) = tiff
        && !prune_empty(&mut tiff.root)
    {
        Some(serialize(tiff)?)
    } else {
        None
    };
    Ok((replacement, report))
}

fn prune_empty(directory: &mut Directory<'_>) -> bool {
    if let Some(next) = &mut directory.next
        && prune_empty(next)
    {
        directory.next = None;
    }
    directory
        .entries
        .retain_mut(|entry| entry.child.as_mut().is_none_or(|child| !prune_empty(child)));
    directory.entries.is_empty() && directory.next.is_none()
}

fn invalid_value(tag: &TagSelector, reason: &'static str) -> Error {
    Error::InvalidValue {
        tag: tag.clone(),
        reason,
    }
}

fn validate_value(
    tag: &TagSelector,
    group: Group,
    id: u16,
    kind: Kind,
    bytes: &[u8],
    order: ByteOrder,
) -> Result<(), Error> {
    if matches!(group, Group::Ifd0 | Group::Ifd1)
        && id == 0x0112
        && (bytes.len() != 2 || !(1..=8).contains(&order.u16(bytes)))
    {
        return Err(invalid_value(
            tag,
            "orientation must be an integer from 1 to 8",
        ));
    }
    if group == Group::Gps {
        if matches!(id, 1 | 3 | 19 | 21) {
            let choices: &[&[u8]] = if matches!(id, 1 | 19) {
                &[b"N\0", b"S\0"]
            } else {
                &[b"E\0", b"W\0"]
            };
            if !choices.contains(&bytes) {
                return Err(invalid_value(tag, "invalid GPS hemisphere reference"));
            }
        }
        if matches!(id, 2 | 4 | 7 | 20 | 22) && bytes.len() != kind.width() * 3 {
            return Err(invalid_value(tag, "expected three unsigned rationals"));
        }
        if id == 0 && bytes.len() != 4 {
            return Err(invalid_value(tag, "expected four version bytes"));
        }
    }
    Ok(())
}

/// Whether the selector names an EXIF tag this writer can store.
pub(crate) fn writes(selector: &TagSelector) -> bool {
    resolve(selector).is_ok()
}

fn resolve(selector: &TagSelector) -> Result<(Group, u16, Kind), Error> {
    for group in [
        Group::Ifd0,
        Group::ExifIfd,
        Group::Gps,
        Group::InteropIfd,
        Group::Ifd1,
    ] {
        if selector.group.is_none_or(|requested| requested == group)
            && let Some((id, kind)) = catalog::for_edit(group, &selector.name)
        {
            return Ok((group, id, kind));
        }
    }
    Err(Error::UnsupportedTag(selector.clone()))
}

fn short(id: u16, value: u16, order: ByteOrder) -> Entry<'static> {
    Entry::owned(id, Kind::Short, order.put16(value).to_vec())
}

fn data(id: u16, kind: Kind, bytes: &[u8]) -> Entry<'static> {
    Entry::owned(id, kind, bytes.to_vec())
}

fn resolution(id: u16, value: u16, order: ByteOrder) -> Entry<'static> {
    Entry::owned(
        id,
        Kind::Rational,
        [order.put32(value.into()), order.put32(1)].concat(),
    )
}

fn fresh(order: ByteOrder, density: Option<Density>) -> Exif<'static> {
    let mut root = Directory::new(Group::Ifd0);
    if let Some(density) =
        density.filter(|density| density.unit <= 2 && density.x != 0 && density.y != 0)
    {
        root.entries.extend([
            resolution(0x011a, density.x, order),
            resolution(0x011b, density.y, order),
            short(0x0128, u16::from(density.unit) + 1, order),
        ]);
    }
    root.entries.push(short(0x0213, 1, order));
    Exif {
        order,
        big: false,
        root,
    }
}

fn child<'d, 'a>(
    directory: &'d mut Directory<'a>,
    group: Group,
    id: u16,
    order: ByteOrder,
    create: bool,
) -> Option<&'d mut Directory<'a>> {
    let index = match directory.entries.iter().position(|entry| entry.id == id) {
        Some(index) => index,
        None if !create => return None,
        None => {
            directory
                .entries
                .push(Entry::owned(id, Kind::Long, vec![0; 4]));
            directory.entries.len() - 1
        }
    };
    let entry = &mut directory.entries[index];
    if entry.child.is_none() && create {
        let mut new = Directory::new(group);
        match group {
            Group::ExifIfd => new.entries.extend([
                data(0x9000, Kind::Undefined, b"0232"),
                data(0x9101, Kind::Undefined, &[1, 2, 3, 0]),
                short(0xa001, 65535, order),
            ]),
            Group::Gps => new.entries.push(data(0, Kind::Byte, &[2, 3, 0, 0])),
            _ => {}
        }
        entry.child = Some(Box::new(new));
    }
    entry.child.as_deref_mut()
}

fn directory_mut<'d, 'a>(
    root: &'d mut Directory<'a>,
    group: Group,
    order: ByteOrder,
    create: bool,
) -> Option<&'d mut Directory<'a>> {
    match group {
        Group::Ifd0 => Some(root),
        Group::Ifd1 => {
            if root.next.is_none() && create {
                root.next = Some(Box::new(Directory::new(Group::Ifd1)));
            }
            root.next.as_deref_mut()
        }
        Group::ExifIfd => child(root, group, 0x8769, order, create),
        Group::Gps => child(root, group, 0x8825, order, create),
        Group::InteropIfd => {
            let exif = child(root, Group::ExifIfd, 0x8769, order, create)?;
            child(exif, group, 0xa005, order, create)
        }
        _ => None,
    }
}

fn append(bytes: &mut Vec<u8>, data: &[u8]) -> Result<u32, Error> {
    let offset = bytes.len();
    let end = offset
        .checked_add(data.len().next_multiple_of(2))
        .filter(|end| *end <= MAX_TIFF_LENGTH)
        .ok_or(Error::ExifTooLarge)?;
    bytes.extend(data);
    bytes.resize(end, 0);
    Ok(offset as u32)
}

fn serialize(mut tiff: Exif<'_>) -> Result<Vec<u8>, Error> {
    let mut bytes = match tiff.order {
        ByteOrder::Little => b"II\x2a\0\x08\0\0\0".to_vec(),
        ByteOrder::Big => b"MM\0\x2a\0\0\0\x08".to_vec(),
    };
    write_directory(&mut tiff.root, tiff.order, &mut bytes)?;
    Ok(bytes)
}

fn write_directory(
    directory: &mut Directory<'_>,
    order: ByteOrder,
    bytes: &mut Vec<u8>,
) -> Result<u32, Error> {
    for entry in &directory.entries {
        if matches!(
            (directory.group, entry.id),
            (Group::ExifIfd, 0x927c)
                | (Group::Ifd0, 0x0201)
                | (
                    Group::Ifd0 | Group::Ifd1,
                    0x0111 | 0x0120 | 0x0144 | 0x014a | 0x0207..=0x0209
                )
        ) || (matches!(entry.kind, Kind::Ifd) && entry.child.is_none())
        {
            return Err(Error::UnsafeRewrite(
                "EXIF contains offsets in an unsupported image or MakerNote block",
            ));
        }
    }

    directory.entries.sort_by_key(|entry| entry.id);
    let count = directory.entries.len();
    let start = bytes.len();
    let header_end = start + 6 + count * 12;
    if header_end > MAX_TIFF_LENGTH {
        return Err(Error::ExifTooLarge);
    }
    bytes.resize(header_end, 0);
    bytes[start..start + 2].copy_from_slice(&order.put16(count as u16));

    let mut thumbnail_pointer = None;
    for (index, entry) in directory.entries.iter().enumerate() {
        let position = start + 2 + 12 * index;
        bytes[position..position + 2].copy_from_slice(&order.put16(entry.id));
        bytes[position + 2..position + 4].copy_from_slice(&order.put16(entry.kind as u16));
        bytes[position + 4..position + 8].copy_from_slice(&order.put32(entry.count));
        if entry.data.len() > 4 {
            let offset = append(bytes, &entry.data)?;
            bytes[position + 8..position + 12].copy_from_slice(&order.put32(offset));
        } else {
            bytes[position + 8..position + 8 + entry.data.len()].copy_from_slice(&entry.data);
        }
        if directory.group == Group::Ifd1 && entry.id == 0x0201 {
            if directory.thumbnail.is_none()
                || !matches!(entry.kind, Kind::Long)
                || entry.count != 1
            {
                return Err(Error::UnsafeRewrite("unsupported IFD1 thumbnail offset"));
            }
            thumbnail_pointer = Some(position + 8);
        }
    }

    for (index, entry) in directory.entries.iter_mut().enumerate() {
        if let Some(child) = &mut entry.child {
            let offset = write_directory(child, order, bytes)?;
            let position = start + 2 + 12 * index + 8;
            bytes[position..position + 4].copy_from_slice(&order.put32(offset));
        }
    }
    if let Some(pointer) = thumbnail_pointer {
        let offset = append(
            bytes,
            directory.thumbnail.expect("validated thumbnail range"),
        )?;
        bytes[pointer..pointer + 4].copy_from_slice(&order.put32(offset));
    }
    if let Some(next) = &mut directory.next {
        let offset = write_directory(next, order, bytes)?;
        bytes[header_end - 4..header_end].copy_from_slice(&order.put32(offset));
    }
    Ok(start as u32)
}
