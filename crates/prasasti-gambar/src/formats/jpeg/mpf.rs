//! The CIPA multi-picture format index in JPEG APP2 (`MPF\0`): a TIFF
//! structure whose image list points at images stored after the JPEG.

use crate::exif::Kind;
use crate::{ByteOrder, Group, Metadata, Tag, Value};

const MAX_ENTRIES: usize = 256;

fn name(id: u16) -> Option<&'static str> {
    Some(match id {
        0xb000 => "MPFVersion",
        0xb001 => "NumberOfImages",
        0xb003 => "ImageUIDList",
        0xb004 => "TotalFrames",
        0xb101 => "MPIndividualNum",
        0xb201 => "PanOrientation",
        0xb202 => "PanOverlapH",
        0xb203 => "PanOverlapV",
        0xb204 => "BaseViewpointNum",
        0xb205 => "ConvergenceAngle",
        0xb206 => "BaselineLength",
        0xb207 => "VerticalDivergence",
        0xb208 => "AxisDistanceX",
        0xb209 => "AxisDistanceY",
        0xb20a => "AxisDistanceZ",
        0xb20b => "YawAngle",
        0xb20c => "PitchAngle",
        0xb20d => "RollAngle",
        _ => return None,
    })
}

fn image_type(value: u32) -> String {
    match value {
        0x000000 => "Undefined",
        0x010001 => "Large Thumbnail (VGA equivalent)",
        0x010002 => "Large Thumbnail (full HD equivalent)",
        0x010003 => "Large Thumbnail (4K equivalent)",
        0x010004 => "Large Thumbnail (8K equivalent)",
        0x010005 => "Large Thumbnail (16K equivalent)",
        0x020001 => "Multi-frame Panorama",
        0x020002 => "Multi-frame Disparity",
        0x020003 => "Multi-angle",
        0x030000 => "Baseline MP Primary Image",
        0x040000 => "Original Preservation Image",
        0x050000 => "Gain Map Image",
        _ => return format!("Unknown (0x{value:x})"),
    }
    .to_owned()
}

fn flags(value: u32) -> String {
    let names = [
        (2, "Representative image"),
        (3, "Dependent child image"),
        (4, "Dependent parent image"),
    ];
    if value == 0 {
        return "(none)".to_owned();
    }
    (0..32)
        .filter(|bit| value & (1 << bit) != 0)
        .map(|bit| {
            names
                .iter()
                .find(|(known, _)| *known == bit)
                .map_or_else(|| format!("[{bit}]"), |(_, name)| (*name).to_owned())
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn tag(location: &str, name: &str, raw: Value, display: Option<String>) -> Tag {
    let mut tag = Tag::new(Group::Mpf, name, raw);
    tag.location = Some(location.into());
    tag.display = display;
    tag
}

/// The 16-byte entries of the image list, in `MPImage1`, `MPImage2`, ...
/// Returns the file offset and length of the first large thumbnail, the
/// reference's `PreviewImage`.
fn images(
    list: &[u8],
    order: ByteOrder,
    base: u64,
    output: &mut Metadata,
) -> Option<(u64, u64, String)> {
    let mut preview = None;
    for (index, entry) in list
        .as_chunks::<16>()
        .0
        .iter()
        .take(MAX_ENTRIES)
        .enumerate()
    {
        let location = format!("MPImage{}", index + 1);
        let attributes = order.u32(entry);
        let length = u64::from(order.u32(&entry[4..]));
        // a start of zero is the main image; others count from the TIFF header
        let start = match order.u32(&entry[8..]) {
            0 => 0,
            start => base + u64::from(start),
        };
        let kind = attributes & 0x00ff_ffff;
        let format = (attributes >> 24) & 0x07;
        output.tags.extend([
            tag(
                &location,
                "MPImageFlags",
                Value::Unsigned((attributes >> 27).into()),
                Some(flags(attributes >> 27)),
            ),
            tag(
                &location,
                "MPImageFormat",
                Value::Unsigned(format.into()),
                Some(if format == 0 {
                    "JPEG".into()
                } else {
                    format!("Unknown ({format})")
                }),
            ),
            tag(
                &location,
                "MPImageType",
                Value::Unsigned(kind.into()),
                Some(image_type(kind)),
            ),
            tag(&location, "MPImageLength", Value::Unsigned(length), None),
            tag(&location, "MPImageStart", Value::Unsigned(start), None),
            tag(
                &location,
                "DependentImage1EntryNumber",
                Value::Unsigned(order.u16(&entry[12..]).into()),
                None,
            ),
            tag(
                &location,
                "DependentImage2EntryNumber",
                Value::Unsigned(order.u16(&entry[14..]).into()),
                None,
            ),
        ]);
        if preview.is_none() && start != 0 && length != 0 && kind & 0x0f_0000 == 0x01_0000 {
            preview = Some((start, length, location));
        }
    }
    preview
}

/// Reads one IFD and returns the offset of the next.
fn directory(
    data: &[u8],
    order: ByteOrder,
    offset: u32,
    location: &str,
    output: &mut Metadata,
    base: u64,
    preview: &mut Option<(u64, u64, String)>,
) -> Option<u32> {
    let at = usize::try_from(offset).ok()?;
    let count = usize::from(order.u16(data.get(at..at + 2)?));
    let fields = data.get(at + 2..at + 2 + 12 * count + 4)?;
    for raw in fields[..12 * count].as_chunks::<12>().0 {
        let id = order.u16(raw);
        let Some(kind) = Kind::from_id(order.u16(&raw[2..])) else {
            continue;
        };
        let size = usize::try_from(order.u32(&raw[4..]))
            .ok()?
            .checked_mul(kind.width())?;
        let bytes = if size <= 4 {
            &raw[8..8 + size]
        } else {
            let start = usize::try_from(order.u32(&raw[8..])).ok()?;
            data.get(start..start.checked_add(size)?)?
        };
        if id == 0xb002 {
            let found = images(bytes, order, base, output);
            if preview.is_none() {
                *preview = found;
            }
            continue;
        }
        let Some(name) = name(id) else {
            continue;
        };
        let value = match (id, kind.decode(bytes, order)) {
            // the version is four ASCII digits stored as undefined bytes
            (0xb000, Value::Bytes(bytes)) => {
                Value::Text(String::from_utf8_lossy(&bytes).into_owned())
            }
            (0xb201, value) => match value.as_u64() {
                Some(number) => Value::Text(
                    u32::try_from(number)
                        .unwrap_or_default()
                        .to_be_bytes()
                        .iter()
                        .map(u8::to_string)
                        .collect::<Vec<_>>()
                        .join(" "),
                ),
                None => value,
            },
            (_, value) => value,
        };
        output.tags.push(tag(location, name, value, None));
    }
    Some(order.u32(&fields[12 * count..]))
}

/// Reads the MPF index (the APP2 data after `MPF\0`, whose TIFF header is at
/// file offset `base`). Returns the preview image's file offset, length and
/// group.
pub(crate) fn extract(
    data: &[u8],
    base: u64,
    output: &mut Metadata,
) -> Result<Option<(u64, u64, String)>, &'static str> {
    let order = match data.get(..4) {
        Some(b"II\x2a\0") => ByteOrder::Little,
        Some(b"MM\0\x2a") => ByteOrder::Big,
        _ => return Err("Invalid MPF header"),
    };
    let mut preview = None;
    let mut offset = order.u32(&data[4..8]);
    // the index IFD is MPF0 and the attribute IFDs follow it
    for number in 0..MAX_ENTRIES {
        if offset == 0 {
            break;
        }
        let location = format!("MPF{number}");
        offset = directory(data, order, offset, &location, output, base, &mut preview)
            .ok_or("Bad MPF directory")?;
    }
    Ok(preview)
}

/// An MPF image list entry: the position of its start field in the data
/// after `MPF\0`, the start relative to the TIFF header and the length.
type ImageStart = (usize, u32, u32);

/// The entries of an MPF index that place an image outside the main one.
pub(crate) fn image_starts(data: &[u8]) -> Option<(ByteOrder, Vec<ImageStart>)> {
    let order = match data.get(..4)? {
        b"II\x2a\0" => ByteOrder::Little,
        b"MM\0\x2a" => ByteOrder::Big,
        _ => return None,
    };
    let at = usize::try_from(order.u32(data.get(4..8)?)).ok()?;
    let count = usize::from(order.u16(data.get(at..at + 2)?));
    let fields = data.get(at + 2..at + 2 + 12 * count)?;
    let raw = fields
        .as_chunks::<12>()
        .0
        .iter()
        .find(|raw| order.u16(&raw[..]) == 0xb002)?;
    let size = usize::try_from(order.u32(&raw[4..])).ok()?;
    let list = usize::try_from(order.u32(&raw[8..])).ok()?;
    let entries = data.get(list..list.checked_add(size)?)?;
    let starts = entries
        .as_chunks::<16>()
        .0
        .iter()
        .take(MAX_ENTRIES)
        .enumerate()
        .map(|(index, entry)| {
            (
                list + 16 * index + 8,
                order.u32(&entry[8..]),
                order.u32(&entry[4..]),
            )
        })
        // a start of zero is the main image
        .filter(|(_, start, _)| *start != 0)
        .collect();
    Some((order, starts))
}
