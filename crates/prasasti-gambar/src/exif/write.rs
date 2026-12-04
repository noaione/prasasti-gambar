use crate::jpeg::Density;
use crate::{
    ByteOrder, Edit, EditOutcome, Error, Group, TagSelector, Value, WriteOptions, WriteReport,
};

use super::field::{Entry, Kind};
use super::{Directory, Exif, catalog};

type EditResult = (Option<Vec<u8>>, WriteReport);

pub(crate) fn apply(
    existing: Option<&[u8]>,
    edits: &[Edit],
    options: &WriteOptions,
    density: Option<Density>,
) -> Result<EditResult, Error> {
    // larger EXIF is written over several segments, as the reference does
    apply_block(existing, edits, options, density, true, false)
}

pub(crate) fn apply_embedded(
    existing: Option<&[u8]>,
    edits: &[Edit],
    options: &WriteOptions,
    webp: bool,
) -> Result<EditResult, Error> {
    apply_block(existing, edits, options, None, false, webp)
}

fn apply_block(
    existing: Option<&[u8]>,
    edits: &[Edit],
    options: &WriteOptions,
    density: Option<Density>,
    jpeg: bool,
    webp: bool,
) -> Result<EditResult, Error> {
    if edits.is_empty() {
        let report = WriteReport {
            outcomes: Vec::new(),
            warnings: Vec::new(),
        };
        return Ok((None, report));
    }
    let mut tiff = existing
        .map(|bytes| Exif::parse(bytes, Group::Ifd0))
        .transpose()?;
    let rule = Mandatory::new(tiff.as_ref(), edits, density);
    let report = edit(&mut tiff, edits, options, density, jpeg, false)?;
    let replacement = if report.changed()
        && let Some(mut tiff) = tiff
        && !prune_empty(&mut tiff.root, Some(&rule), tiff.order)
    {
        let mut layout = Layout::segment(tiff.order);
        layout.webp = webp;
        Some(serialize(tiff, &mut layout)?)
    } else {
        None
    };
    Ok((replacement, report))
}

/// Where an IFD0 offset array goes in the output, its field type, and the
/// original offsets and byte counts of the image data it points at.
pub(crate) type ImageData = (usize, Kind, Vec<u64>, Vec<u64>);

/// A rewritten TIFF file: the directories and values, and where each page's
/// strip or tile offset goes, for the caller that appends the image data.
pub(crate) struct TiffFile {
    pub bytes: Vec<u8>,
    pub order: ByteOrder,
    /// (position of the offset array, its field type, the data id's
    /// offsets and byte counts as stored in the original file)
    pub image: Vec<ImageData>,
}

/// Applies EXIF edits to a whole TIFF file's directories. `None` when
/// nothing changed.
/// An IFD0 entry another codec rewrote whole: its id, field type and new
/// data, or `None` to remove it.
pub(crate) type RawEntry = (u16, Kind, Option<Vec<u8>>);

pub(crate) fn apply_file(
    tiff: Exif<'static>,
    edits: &[Edit],
    raw: &[RawEntry],
    options: &WriteOptions,
) -> Result<(Option<TiffFile>, WriteReport), Error> {
    if (tiff.tiff_type != Some("TIFF")
        || tiff.big
        || tiff.hdp_version.is_some()
        || tiff.root.entry(0xc612).is_some())
        && edits.iter().any(|edit| matches!(edit, Edit::ClearExif))
    {
        return Err(Error::UnsafeRewrite("clearing EXIF in a TIFF file"));
    }
    let rule = Mandatory::new(Some(&tiff), edits, None);
    let mut tiff = Some(tiff);
    let report = edit(&mut tiff, edits, options, None, false, true)?;
    if !report.changed() && raw.is_empty() {
        return Ok((None, report));
    }
    let mut tiff = tiff.expect("TIFF stays parsed");
    if tiff.root.entry(0xc612).is_some()
        && tiff
            .root
            .entry(0xc634)
            .is_some_and(|entry| !super::dng::self_contained_private_data(&entry.data))
    {
        return Err(Error::UnsafeRewrite("unsupported DNG private data layout"));
    }
    for (id, kind, data) in raw {
        tiff.root.entries.retain(|entry| entry.id != *id);
        if let Some(data) = data {
            tiff.root
                .entries
                .push(Entry::owned(*id, *kind, data.clone()));
        }
    }
    if tiff.big {
        return Err(Error::UnsafeRewrite("BigTIFF writes"));
    }
    if prune_empty(&mut tiff.root, Some(&rule), tiff.order) {
        return Err(Error::UnsafeRewrite(
            "deleting all metadata from a TIFF file",
        ));
    }
    let order = tiff.order;
    let mut layout = Layout {
        order,
        make: String::new(),
        model: String::new(),
        limit: u32::MAX as usize,
        image: Some(Vec::new()),
        webp: false,
        last_ifd: 0,
    };
    let bytes = serialize(tiff, &mut layout)?;
    Ok((
        Some(TiffFile {
            bytes,
            order,
            image: layout.image.unwrap_or_default(),
        }),
        report,
    ))
}

fn edit(
    tiff: &mut Option<Exif<'_>>,
    edits: &[Edit],
    options: &WriteOptions,
    density: Option<Density>,
    jpeg: bool,
    whole_file: bool,
) -> Result<WriteReport, Error> {
    let mut report = WriteReport {
        outcomes: Vec::with_capacity(edits.len()),
        warnings: Vec::new(),
    };
    for edit in edits {
        let applied = match edit {
            Edit::ClearExif if whole_file => tiff
                .as_mut()
                .is_some_and(|tiff| clear_exif_ifds(&mut tiff.root)),
            Edit::ClearExif => tiff.take().is_some(),
            Edit::Set(selector, value) => {
                let (group, id, kind) = resolve(selector)?;
                // both avoided names are IFD0 tags
                if avoided(selector)
                    && !tiff
                        .as_ref()
                        .is_some_and(|tiff| tiff.root.entry(id).is_some())
                {
                    // the reference creates the XMP tag instead
                    report.outcomes.push(EditOutcome::Absent);
                    continue;
                }
                let tiff = tiff.get_or_insert_with(|| fresh(options.new_exif_byte_order, density));
                let bytes = if matches!(id, 0x87af..=0x87b1)
                    && let Value::Bytes(bytes) = value
                {
                    let (data, source) = match (id, bytes.as_slice()) {
                        (0x87af | 0x87b0, [data @ .., b'I', b'I']) => (data, ByteOrder::Little),
                        (0x87af | 0x87b0, [data @ .., b'M', b'M']) => (data, ByteOrder::Big),
                        _ => (bytes.as_slice(), tiff.order),
                    };
                    if !data.len().is_multiple_of(kind.width()) {
                        return Err(invalid_value(selector, "invalid GeoTIFF field width"));
                    }
                    let mut data = data.to_vec();
                    if source != tiff.order {
                        for item in data.chunks_exact_mut(kind.width()) {
                            item.reverse();
                        }
                    }
                    data
                } else {
                    kind.encode(value, tiff.order).ok_or_else(|| {
                        invalid_value(selector, "value does not fit the TIFF field type")
                    })?
                };
                if bytes.len() > u32::MAX as usize {
                    return Err(Error::ExifTooLarge);
                }
                // the reference's size for a value that cannot share a JPEG
                // segment with the smallest EXIF around it
                if jpeg && bytes.len() > 65436 {
                    let name = catalog::by_id(group, id).unwrap_or(&selector.name);
                    report
                        .warnings
                        .push(format!("[minor] Writing large value for {name}"));
                }
                validate_value(selector, group, id, kind, &bytes, tiff.order)?;
                let byte_order = tiff.order;
                let target = directory_mut(&mut tiff.root, group, byte_order, true)
                    .expect("write target is a TIFF directory");
                target.entries.retain(|entry| entry.id != id);
                target.entries.push(Entry::owned(id, kind, bytes));
                true
            }
            Edit::AddItems(selector, _) | Edit::RemoveItems(selector, _) => {
                return Err(Error::UnsupportedTag(selector.clone()));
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

    Ok(report)
}

// In a TIFF image the reference deletes ExifIFD and keeps the image IFDs and GPS.
fn clear_exif_ifds(directory: &mut Directory<'_>) -> bool {
    let before = directory.entries.len();
    if matches!(directory.group, Group::Ifd0 | Group::Ifd1 | Group::SubIfd) {
        directory.entries.retain(|entry| entry.id != 0x8769);
    }
    let mut changed = directory.entries.len() != before;
    for child in directory
        .entries
        .iter_mut()
        .filter_map(|entry| entry.child.as_mut())
    {
        changed |= clear_exif_ifds(child);
    }
    if let Some(next) = &mut directory.next {
        changed |= clear_exif_ifds(next);
    }
    changed
}

/// The reference's rule for directories left with only mandatory tags
/// (`WriteExif.pl` `$allMandatory`): such a directory goes when it lost an
/// entry or is new, has no next IFD and no edit set one of those tags.
struct Mandatory {
    /// each directory's entry count and whether a next IFD followed it
    before: Vec<(Group, usize, bool)>,
    /// tags an edit sets, with their value before it; one written with a
    /// new value keeps its directory, one set to the same value does not
    explicit: Vec<(Group, u16, Option<Vec<u8>>)>,
    density: Option<Density>,
}

impl Mandatory {
    fn new(tiff: Option<&Exif<'_>>, edits: &[Edit], density: Option<Density>) -> Self {
        fn walk(directory: &Directory<'_>, out: &mut Vec<(Group, usize, bool)>) {
            out.push((
                directory.group,
                directory.entries.len(),
                directory.next.is_some(),
            ));
            for child in directory
                .entries
                .iter()
                .filter_map(|entry| entry.child.as_deref())
            {
                walk(child, out);
            }
            if let Some(next) = &directory.next {
                walk(next, out);
            }
        }
        let mut before = Vec::new();
        if let Some(tiff) = tiff {
            walk(&tiff.root, &mut before);
        }
        let old = |group: Group, id: u16| {
            let root = &tiff?.root;
            let directory = match group {
                Group::Ifd0 => Some(root),
                Group::Ifd1 => root.next.as_deref(),
                Group::ExifIfd => root.entry(0x8769)?.child.as_deref(),
                Group::Gps => root.entry(0x8825)?.child.as_deref(),
                Group::InteropIfd => root
                    .entry(0x8769)?
                    .child
                    .as_deref()?
                    .entry(0xa005)?
                    .child
                    .as_deref(),
                _ => None,
            }?;
            directory.entry(id).map(|entry| entry.data.to_vec())
        };
        let explicit = edits
            .iter()
            .filter_map(|edit| match edit {
                Edit::Set(selector, _) => resolve(selector)
                    .ok()
                    .map(|(group, id, _)| (group, id, old(group, id))),
                _ => None,
            })
            .collect();
        Self {
            before,
            explicit,
            density,
        }
    }

    /// The mandatory tags of a directory with the values the reference
    /// writes; IFD0 takes its resolution from JFIF when there is one.
    fn defaults(&self, group: Group, order: ByteOrder) -> Vec<Entry<'static>> {
        match group {
            Group::Ifd0 => {
                let mut entries = vec![short(0x0213, 1, order)];
                if let Some(density) = self.density {
                    entries.extend([
                        resolution(0x011a, density.x, order),
                        resolution(0x011b, density.y, order),
                        short(0x0128, u16::from(density.unit) + 1, order),
                    ]);
                }
                entries
            }
            Group::Ifd1 => vec![
                short(0x0103, 6, order),
                resolution(0x011a, 72, order),
                resolution(0x011b, 72, order),
                short(0x0128, 2, order),
            ],
            Group::ExifIfd => vec![
                data(0x9000, Kind::Undefined, b"0232"),
                data(0x9101, Kind::Undefined, &[1, 2, 3, 0]),
                short(0xa001, 65535, order),
            ],
            Group::Gps => vec![data(0, Kind::Byte, &[2, 3, 0, 0])],
            Group::InteropIfd => vec![data(0x0002, Kind::Undefined, b"0100")],
            _ => Vec::new(),
        }
    }

    fn only_mandatory(&self, directory: &Directory<'_>, order: ByteOrder) -> bool {
        let group = directory.group;
        let (count, had_next) = self
            .before
            .iter()
            .find(|(seen, ..)| *seen == group)
            .map_or((0, false), |(_, count, next)| (*count, *next));
        let defaults = self.defaults(group, order);
        !defaults.is_empty()
            && !had_next
            && directory.next.is_none()
            && (directory.entries.len() < count || count == 0)
            && directory.entries.iter().all(|entry| {
                !self.explicit.iter().any(|(seen, id, old)| {
                    *seen == group && *id == entry.id && old.as_deref() != Some(&entry.data[..])
                }) && defaults.iter().any(|default| {
                    default.id == entry.id
                        && default.kind == entry.kind
                        && default.data == entry.data
                })
            })
    }
}

fn prune_empty(directory: &mut Directory<'_>, rule: Option<&Mandatory>, order: ByteOrder) -> bool {
    if let Some(next) = &mut directory.next
        && prune_empty(next, rule, order)
    {
        directory.next = None;
    }
    directory.entries.retain_mut(|entry| {
        entry
            .child
            .as_mut()
            .is_none_or(|child| !prune_empty(child, rule, order))
    });
    if rule.is_some_and(|rule| rule.only_mandatory(directory, order)) {
        directory.entries.clear();
    }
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

/// Names whose EXIF tags the reference marks `Avoid`: without a group it
/// creates them in XMP and only edits an EXIF copy that already exists.
pub(crate) fn avoided(selector: &TagSelector) -> bool {
    selector.group.is_none()
        && ["Rating", "RatingPercent"]
            .iter()
            .any(|name| selector.name.eq_ignore_ascii_case(name))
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
        hdp_version: None,
        root,
        block: None,
        tiff_type: None,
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

/// How a TIFF structure is laid out: in a JPEG segment, or as a file whose
/// IFD0 image data the caller appends.
struct Layout {
    order: ByteOrder,
    /// IFD0 Make and Model, which say how the maker note moves.
    make: String,
    model: String,
    limit: usize,
    image: Option<Vec<ImageData>>,
    webp: bool,
    /// Where the last IFD of the main chain was written.
    last_ifd: u32,
}

impl Layout {
    fn segment(order: ByteOrder) -> Self {
        Self {
            order,
            make: String::new(),
            model: String::new(),
            limit: u32::MAX as usize,
            image: None,
            webp: false,
            last_ifd: 0,
        }
    }
}

fn append(bytes: &mut Vec<u8>, data: &[u8], limit: usize) -> Result<u32, Error> {
    let offset = bytes.len();
    let end = offset
        .checked_add(data.len().next_multiple_of(2))
        .filter(|end| *end <= limit)
        .ok_or(Error::ExifTooLarge)?;
    bytes.extend(data);
    bytes.resize(end, 0);
    Ok(offset as u32)
}

fn serialize(mut tiff: Exif<'_>, layout: &mut Layout) -> Result<Vec<u8>, Error> {
    let mut bytes = match tiff.order {
        ByteOrder::Little => b"II\x2a\0\x08\0\0\0".to_vec(),
        ByteOrder::Big => b"MM\0\x2a\0\0\0\x08".to_vec(),
    };
    if let Some(version) = tiff.hdp_version {
        bytes[2..4].copy_from_slice(&[0xbc, version]);
    }
    if layout.webp {
        bytes[4..8].copy_from_slice(&tiff.order.put32(16));
        bytes.extend(b"ExifMeta");
    }
    // a CR2 keeps Canon's signature and its pointer to the last (raw) IFD
    let cr2 = tiff.tiff_type == Some("CR2");
    if cr2 {
        bytes[4..8].copy_from_slice(&tiff.order.put32(16));
        bytes.extend(b"CR\x02\0\0\0\0\0");
    }
    layout.make = tiff
        .root
        .entries
        .iter()
        .find(|entry| entry.id == 0x010f)
        .map(|entry| String::from_utf8_lossy(&entry.data).into_owned())
        .unwrap_or_default();
    layout.model = tiff
        .root
        .entries
        .iter()
        .find(|entry| entry.id == 0x0110)
        .map(|entry| super::field::text(&entry.data))
        .unwrap_or_default();
    write_directory(&mut tiff.root, layout, &mut bytes)?;
    if cr2 {
        bytes[12..16].copy_from_slice(&tiff.order.put32(layout.last_ifd));
    }
    Ok(bytes)
}

fn write_directory(
    directory: &mut Directory<'_>,
    layout: &mut Layout,
    bytes: &mut Vec<u8>,
) -> Result<u32, Error> {
    let order = layout.order;
    // The caller appends strips and tiles after writing the TIFF directories.
    let image_ids: &[(u16, u16)] = if layout.image.is_some()
        && matches!(directory.group, Group::Ifd0 | Group::Ifd1 | Group::SubIfd)
    {
        &[
            (0x0111, 0x0117),
            (0x0144, 0x0145),
            (0xbcc0, 0xbcc1),
            (0xbcc2, 0xbcc3),
        ]
    } else {
        &[]
    };
    for entry in &directory.entries {
        if image_ids.iter().any(|(offsets, _)| *offsets == entry.id) {
            continue;
        }
        if entry.id == 0x014a
            && layout.image.is_some()
            && matches!(directory.group, Group::Ifd0 | Group::Ifd1 | Group::SubIfd)
            && matches!(entry.kind, Kind::Long | Kind::Ifd)
        {
            continue;
        }
        if matches!(
            (directory.group, entry.id),
            (Group::Ifd0 | Group::SubIfd, 0x0201)
                | (
                    Group::Ifd0 | Group::Ifd1 | Group::SubIfd,
                    0x0111 | 0x0120 | 0x0144 | 0x014a | 0x0207..=0x0209 | 0xbcc0 | 0xbcc2
                )
                | (Group::Ifd0 | Group::Ifd1 | Group::SubIfd, 0xc6f5)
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
    if header_end > layout.limit {
        return Err(Error::ExifTooLarge);
    }
    bytes.resize(header_end, 0);
    bytes[start..start + 2].copy_from_slice(&order.put16(count as u16));

    let mut thumbnail_pointer = None;
    let mut image = Vec::new();
    for (index, entry) in directory.entries.iter().enumerate() {
        let position = start + 2 + 12 * index;
        bytes[position..position + 2].copy_from_slice(&order.put16(entry.id));
        bytes[position + 2..position + 4].copy_from_slice(&order.put16(entry.kind as u16));
        bytes[position + 4..position + 8].copy_from_slice(&order.put32(entry.count));
        let at = if entry.data.len() > 4 {
            let relocated;
            let data = if (directory.group, entry.id) == (Group::ExifIfd, 0x927c) {
                relocated = crate::makernotes::relocate(
                    &entry.data,
                    entry.offset,
                    bytes.len() as u64,
                    order,
                    &layout.make,
                    &layout.model,
                )
                .ok_or(Error::UnsafeRewrite(
                    "EXIF contains offsets in an unsupported image or MakerNote block",
                ))?;
                let count = u32::try_from(relocated.len() / entry.kind.width())
                    .map_err(|_| Error::ExifTooLarge)?;
                bytes[position + 4..position + 8].copy_from_slice(&order.put32(count));
                &relocated[..]
            } else {
                &entry.data[..]
            };
            let offset = append(bytes, data, layout.limit)?;
            bytes[position + 8..position + 12].copy_from_slice(&order.put32(offset));
            offset as usize
        } else {
            bytes[position + 8..position + 8 + entry.data.len()].copy_from_slice(&entry.data);
            position + 8
        };
        if let Some((_, counts)) = image_ids.iter().find(|(offsets, _)| *offsets == entry.id) {
            let values = |entry: &Entry<'_>| -> Option<Vec<u64>> {
                match entry.kind.decode(&entry.data, order) {
                    Value::List(items) => items.iter().map(Value::as_u64).collect(),
                    Value::Bytes(_) => None,
                    item => Some(vec![item.as_u64()?]),
                }
            };
            let sizes = directory
                .entries
                .iter()
                .find(|other| other.id == *counts)
                .and_then(values)
                .ok_or(Error::UnsafeRewrite("image data without byte counts"))?;
            let starts = values(entry).ok_or(Error::UnsafeRewrite("invalid image data offsets"))?;
            if starts.len() != sizes.len() || !matches!(entry.kind, Kind::Short | Kind::Long) {
                return Err(Error::UnsafeRewrite("invalid image data offsets"));
            }
            image.push((at, entry.kind, starts, sizes));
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
            let offset = write_directory(child, layout, bytes)?;
            let position = start + 2 + 12 * index + 8;
            bytes[position..position + 4].copy_from_slice(&order.put32(offset));
        }
        if entry.sub_ifds.is_empty() {
            continue;
        }
        let field = start + 2 + 12 * index + 8;
        let at = if entry.data.len() > 4 {
            order.u32(&bytes[field..]) as usize
        } else {
            field
        };
        for (index, child) in &mut entry.sub_ifds {
            let offset = write_directory(child, layout, bytes)?;
            let position = at + 4 * *index;
            bytes[position..position + 4].copy_from_slice(&order.put32(offset));
        }
    }
    if let Some(next) = &mut directory.next {
        let offset = write_directory(next, layout, bytes)?;
        bytes[header_end - 4..header_end].copy_from_slice(&order.put32(offset));
    } else if matches!(directory.group, Group::Ifd0 | Group::Ifd1) {
        layout.last_ifd = start as u32;
    }
    // the reference writes offset data after every IFD of the chain
    if let Some(pointer) = thumbnail_pointer {
        let offset = append(
            bytes,
            directory
                .thumbnail
                .as_deref()
                .expect("validated thumbnail range"),
            layout.limit,
        )?;
        bytes[pointer..pointer + 4].copy_from_slice(&order.put32(offset));
    }
    // ExifTool queues pages innermost first and each page's offsets in reverse tag order.
    if let Some(blocks) = &mut layout.image {
        blocks.extend(image.into_iter().rev());
    }
    Ok(start as u32)
}
