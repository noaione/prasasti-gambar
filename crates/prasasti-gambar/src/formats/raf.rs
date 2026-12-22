//! FujiFilm RAF: a big-endian header, a JPEG preview that holds the EXIF,
//! and RAF directories of raw image tags (`FujiFilm::ProcessRAF`).

use std::io::{Read, Seek};

use super::blocks;
use crate::{ByteOrder, Error, Group, Metadata, Rational, ReadOptions, Tag, Value, exif};

const ORDER: ByteOrder = ByteOrder::Big;

pub(super) fn read(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
) -> Result<Metadata, Error> {
    let mut budget = options.max_metadata_bytes;
    let header = blocks::bytes(input, 0..0x88, &mut budget)?;
    let word = |at: usize| u64::from(ORDER.u32(&header[at..]));
    let (start, length) = (word(0x54), word(0x58));
    if start & 0x8000 != 0 {
        return Err(Error::InvalidContainer("invalid RAF preview offset"));
    }
    let mut output = blocks::file("RAF", "RAF", "image/x-fujifilm-raf");
    output.tags.push(Tag::new(
        Group::Raf,
        "FirmwareVersion",
        String::from_utf8_lossy(&header[0x3c..0x40])
            .into_owned()
            .into(),
    ));
    // some versions start the JPEG here instead
    if header[0x6c..0x6f] == [0, 0, 0] {
        let value = word(0x6c);
        let mut tag = Tag::new(Group::Raf, "RAFCompression", Value::Unsigned(value));
        tag.display = Some(match value {
            0 => "Uncompressed".to_owned(),
            2 => "Lossless".to_owned(),
            3 => "Lossy".to_owned(),
            _ => format!("Unknown ({value})"),
        });
        output.tags.push(tag);
    }
    let mut model = None;
    if start != 0 {
        let mut bounded = options.clone();
        bounded.max_metadata_bytes = budget;
        let jpeg = blocks::bytes(input, start..start + length, &mut budget)?;
        if let Some(tags) = exif::embedded_jpeg(&jpeg, start, &bounded) {
            model = tags
                .iter()
                .find(|tag| tag.group == Group::Ifd0 && tag.name() == "Model")
                .and_then(|tag| match tag.value() {
                    Value::Text(text) => Some(text.clone()),
                    _ => None,
                });
            output.tags.extend(tags);
            output
                .tags
                .push(Tag::new(Group::File, "PreviewImage", Value::Bytes(jpeg)));
        }
    }
    // shortcut: the M-RAW header (0x48) awaits an M-RAW fixture
    let mut directories = Vec::new();
    for slot in [0x5c, 0x78] {
        let at = word(slot);
        if at == 0 || (start != 0 && slot as u64 >= start) {
            continue;
        }
        match directory(input, at, &mut budget) {
            Some(entries) => directories.push((slot, entries)),
            // shortcut: the reference warns that the RAF information may be
            // corrupt; the warning is not reported
            None => break,
        }
    }
    // the reference converts values when it prints them, after every
    // directory has set the layout
    let layout = directories
        .iter()
        .flat_map(|(_, entries)| entries)
        .rfind(|(id, _)| *id == 0x130)
        .is_some_and(|(_, data)| data.first().is_some_and(|byte| byte & 0x80 != 0));
    let mut ifd_count = 0;
    for slot in [0x5c, 0x64, 0x78, 0x80] {
        if start != 0 && slot as u64 >= start {
            break;
        }
        if let Some((index, (_, entries))) = directories
            .iter()
            .enumerate()
            .find(|(_, (at, _))| *at == slot)
        {
            for (id, data) in entries {
                if *id == 0xc000 {
                    raf_data(data, layout, &mut output);
                } else if let Some(mut tag) = convert(*id, data, layout, model.as_deref()) {
                    // the first directory takes precedence
                    tag.priority = 0;
                    if index > 0 {
                        tag.location = Some(format!("RAF{}", index + 1).into());
                    }
                    output.tags.push(tag);
                }
            }
        } else if matches!(slot, 0x64 | 0x80) && word(slot) != 0 {
            let base = word(slot);
            ifd_count += 1;
            let location = if ifd_count == 1 {
                "FujiIFD"
            } else {
                "FujiIFD2"
            };
            let field_limit = usize::try_from(budget).unwrap_or(usize::MAX);
            // Some cameras point directly to sensor data instead of a TIFF.
            let _ = exif::fuji_ifd(
                |at, size| {
                    let bounds = base
                        .checked_add(at)
                        .and_then(|start| start.checked_add(size as u64).map(|end| start..end));
                    let range = bounds.ok_or(Error::InvalidExif("FujiIFD offset overflow"))?;
                    blocks::bytes(input, range, &mut budget)
                },
                base,
                field_limit,
                location,
                options,
                &mut output,
            );
        }
    }
    Ok(output)
}

type Entry = (u16, Vec<u8>);

/// The entries of one RAF directory: a count, then id, size and data.
fn directory(input: &mut (impl Read + Seek), at: u64, budget: &mut u64) -> Option<Vec<Entry>> {
    let count = ORDER.u32(&blocks::bytes(input, at..at + 4, budget).ok()?);
    if count >= 256 {
        return None;
    }
    let mut position = at + 4;
    let mut entries = Vec::new();
    for _ in 0..count {
        let head = blocks::bytes(input, position..position + 4, budget).ok()?;
        let (id, size) = (ORDER.u16(&head), u64::from(ORDER.u16(&head[2..])));
        position += 4;
        entries.push((
            id,
            blocks::bytes(input, position..position + size, budget).ok()?,
        ));
        position += size;
    }
    Some(entries)
}

fn words(data: &[u8], count: usize) -> Option<Vec<u64>> {
    let values: Vec<u64> = data
        .as_chunks::<2>()
        .0
        .iter()
        .take(count)
        .map(|word| u64::from(ORDER.u16(word)))
        .collect();
    (!values.is_empty()).then_some(values)
}

fn number(value: f64) -> Value {
    if value.fract() == 0.0 && value >= 0.0 {
        Value::Unsigned(value as u64)
    } else {
        Value::Float(value)
    }
}

/// A pair stored height first, shown width first.
fn size(name: &str, data: &[u8], separator: char) -> Option<Tag> {
    let values = words(data, 2)?;
    let mut tag = Tag::new(Group::Raf, name, list(&values));
    let shown: Vec<u64> = values.into_iter().rev().collect();
    tag.converted = Some(list(&shown));
    tag.display = Some(joined(&shown, separator));
    Some(tag)
}

fn list(values: &[u64]) -> Value {
    match values {
        [value] => Value::Unsigned(*value),
        _ => Value::List(values.iter().copied().map(Value::Unsigned).collect()),
    }
}

fn joined(values: &[impl ToString], separator: char) -> String {
    values
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(&separator.to_string())
}

fn exposure(name: &str, data: &[u8], log: bool) -> Option<Tag> {
    let numerator = i64::from(ORDER.u16(data.get(..2)?) as i16);
    let denominator = i64::from(ORDER.u16(data.get(2..4)?) as i16);
    let rational = Rational::new(numerator, denominator);
    let mut tag = Tag::new(Group::Raf, name, Value::Rational(rational));
    let mut value = rational.as_f64();
    if log && value > 0.0 {
        value = value.log2();
        tag.converted = Some(Value::Float(value));
    }
    tag.display = Some(if value == 0.0 {
        "0".to_owned()
    } else {
        format!("{value:+.1}")
    });
    Some(tag)
}

fn raf_data(data: &[u8], layout: bool, output: &mut Metadata) {
    let mut width = 0;
    let mut height = 0;
    for (index, word) in data.as_chunks::<4>().0.iter().take(4).enumerate() {
        let value = u32::from_le_bytes(*word);
        let (name, scale) = if index < 3 && width == 0 {
            if value >= 10000 {
                continue;
            }
            width = value;
            ("RawImageWidth", 0.5)
        } else if index != 0 && height == 0 {
            height = value;
            ("RawImageHeight", 2.0)
        } else {
            continue;
        };
        let mut tag = Tag::new(Group::MakerNotes, name, Value::Unsigned(value.into()));
        tag.location = Some("RAF".into());
        if layout {
            tag.converted = Some(number(f64::from(value) * scale));
        }
        output.tags.push(tag);
    }
}

/// One entry of the `FujiFilm::RAF` table; unknown entries are skipped.
fn convert(id: u16, data: &[u8], layout: bool, model: Option<&str>) -> Option<Tag> {
    let name = match id {
        0x100 => return size("RawImageFullSize", data, 'x'),
        0x110 => {
            let values = words(data, 2)?;
            return Some(Tag::new(Group::Raf, "RawImageCropTopLeft", list(&values)));
        }
        0x111 => return size("RawImageCroppedSize", data, 'x'),
        0x115 => return size("RawImageAspectRatio", data, ':'),
        0x118 => return size("RawZoomTopLeft", data, 'x'),
        0x119 => return size("RawZoomSize", data, 'x'),
        0x117 => {
            let value = u64::from(ORDER.u32(data.get(..4)?));
            let mut tag = Tag::new(Group::Raf, "RawZoomActive", Value::Unsigned(value));
            tag.display = match value {
                0 => Some("No".to_owned()),
                1 => Some("Yes".to_owned()),
                _ => None,
            };
            return Some(tag);
        }
        0x121 => {
            let values = words(data, 2)?;
            let [height, width] = values[..] else {
                return None;
            };
            let (height, width) = (height as f64, width as f64);
            let shown = if model == Some("FinePixS2Pro") {
                [height * 2.0, width / 2.0]
            } else if layout {
                [width / 2.0, height * 2.0]
            } else {
                [width, height]
            };
            let mut tag = Tag::new(Group::Raf, "RawImageSize", list(&values));
            tag.converted = Some(Value::List(shown.map(number).to_vec()));
            tag.display = Some(joined(&shown.map(number), 'x'));
            return Some(tag);
        }
        0x130 => {
            let values: Vec<u64> = data.iter().map(|&byte| byte.into()).collect();
            return Some(Tag::new(Group::Raf, "FujiLayout", list(&values)));
        }
        0x131 => {
            let values: Vec<u64> = data.iter().take(36).map(|&byte| byte.into()).collect();
            let colours: String = values
                .iter()
                .filter_map(|value| match value {
                    0 => Some('R'),
                    1 => Some('G'),
                    2 => Some('B'),
                    _ => None,
                })
                .collect();
            let rows: Vec<&str> = colours
                .as_bytes()
                .as_chunks::<6>()
                .0
                .iter()
                .map(|row| std::str::from_utf8(row).expect("ASCII colours"))
                .collect();
            let mut tag = Tag::new(Group::Raf, "XTransLayout", list(&values));
            tag.display = Some(rows.join(" "));
            return Some(tag);
        }
        0x9200 => return exposure("RelativeExposure", data, true),
        0x9650 => return exposure("RawExposureBias", data, false),
        0x2000 => "WB_GRGBLevelsAuto",
        0x2100 => "WB_GRGBLevelsDaylight",
        0x2200 => "WB_GRGBLevelsCloudy",
        0x2300 => "WB_GRGBLevelsDaylightFluor",
        0x2301 => "WB_GRGBLevelsDayWhiteFluor",
        0x2302 => "WB_GRGBLevelsWhiteFluorescent",
        0x2310 => "WB_GRGBLevelsWarmWhiteFluor",
        0x2311 => "WB_GRGBLevelsLivingRoomWarmWhiteFluor",
        0x2400 => "WB_GRGBLevelsTungsten",
        0x2410 => "WB_GRGBLevelsFlash",
        0x2ff0 => "WB_GRGBLevels",
        _ => return None,
    };
    Some(Tag::new(Group::Raf, name, list(&words(data, 4)?)))
}
