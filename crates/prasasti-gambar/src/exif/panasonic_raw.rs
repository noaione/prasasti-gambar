//! IFD0 of Panasonic and Leica RAW files (RW2, RWL), which the reference
//! reads with its own table, `PanasonicRaw::Main`, and the binary
//! directories inside it.

use super::interpret::{LIGHT_SOURCE, lookup};
use std::io::Cursor;

use crate::{ByteOrder, Group, ReadOptions, Tag, Value};

/// The tag names of `PanasonicRaw::Main`.
pub(super) fn name(id: u16) -> Option<&'static str> {
    Some(match id {
        0x0001 => "PanasonicRawVersion",
        0x0002 => "SensorWidth",
        0x0003 => "SensorHeight",
        0x0004 => "SensorTopBorder",
        0x0005 => "SensorLeftBorder",
        0x0006 => "SensorBottomBorder",
        0x0007 => "SensorRightBorder",
        0x0008 => "SamplesPerPixel",
        0x0009 => "CFAPattern",
        0x000a => "BitsPerSample",
        0x000b => "Compression",
        0x000e => "LinearityLimitRed",
        0x000f => "LinearityLimitGreen",
        0x0010 => "LinearityLimitBlue",
        0x0011 => "RedBalance",
        0x0012 => "BlueBalance",
        0x0017 | 0x0037 => "ISO",
        0x0018 => "HighISOMultiplierRed",
        0x0019 => "HighISOMultiplierGreen",
        0x001a => "HighISOMultiplierBlue",
        0x001b => "NoiseReductionParams",
        0x001c => "BlackLevelRed",
        0x001d => "BlackLevelGreen",
        0x001e => "BlackLevelBlue",
        0x0024 => "WBRedLevel",
        0x0025 => "WBGreenLevel",
        0x0026 => "WBBlueLevel",
        0x002d => "RawFormat",
        0x002e => "JpgFromRaw",
        0x002f => "CropTop",
        0x0030 => "CropLeft",
        0x0031 => "CropBottom",
        0x0032 => "CropRight",
        0x010f => "Make",
        0x0110 => "Model",
        0x0111 => "StripOffsets",
        0x0112 => "Orientation",
        0x0116 => "RowsPerStrip",
        0x0117 => "StripByteCounts",
        0x0118 => "RawDataOffset",
        0x011c => "Gamma",
        0x0121 => "Multishot",
        0x0127 => "JpgFromRaw2",
        0x013b => "Artist",
        0x8298 => "Copyright",
        _ => return None,
    })
}

/// Whether the tag's conversions are this table's rather than EXIF's.
pub(super) fn own(id: u16) -> bool {
    id < 0x0100 || (0x0118..=0x0127).contains(&id) || id == 0x013b
}

pub(super) fn convert(tag: &mut Tag, id: u16, order: ByteOrder) {
    let integer = tag.raw.as_u64();
    match id {
        // undefined bytes the reference reads as a string
        0x0001 => {
            if let Value::Bytes(bytes) = &tag.raw {
                tag.raw = Value::Text(String::from_utf8_lossy(bytes).into_owned());
            }
        }
        // stored as undefined bytes, read as int16u
        0x001b => {
            if let Value::Bytes(bytes) = &tag.raw {
                tag.raw = Value::List(
                    bytes
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|word| Value::Unsigned(order.u16(word).into()))
                        .collect(),
                );
            }
        }
        0x0009 => {
            tag.display = integer
                .and_then(|value| {
                    lookup(
                        value,
                        &[
                            (0, "n/a"),
                            (1, "[Red,Green][Green,Blue]"),
                            (2, "[Green,Red][Blue,Green]"),
                            (3, "[Green,Blue][Red,Green]"),
                            (4, "[Blue,Green][Green,Red]"),
                        ],
                    )
                })
                .map(str::to_owned);
        }
        0x000b => {
            tag.display = integer
                .and_then(|value| {
                    lookup(
                        value,
                        &[
                            (34316, "Panasonic RAW 1"),
                            (34826, "Panasonic RAW 2"),
                            (34828, "Panasonic RAW 3"),
                            (34830, "Panasonic RAW 4"),
                        ],
                    )
                })
                .map(str::to_owned);
        }
        0x0011 | 0x0012 | 0x0018..=0x001a => {
            tag.converted = integer.map(|value| Value::Float(value as f64 / 256.0));
        }
        0x011c => {
            tag.converted = integer.map(|value| {
                let scale = match value {
                    1024.. => 1024.0,
                    256.. => 256.0,
                    _ => 100.0,
                };
                Value::Float(value as f64 / scale)
            });
        }
        0x0121 => {
            tag.display = integer
                .and_then(|value| lookup(value, &[(0, "Off"), (65536, "Pixel Shift")]))
                .map(str::to_owned);
        }
        0x013b => {
            if let Value::Text(text) = &tag.raw {
                tag.raw = Value::Text(text.trim_end().to_owned());
            }
        }
        _ => {}
    }
}

/// The tags of the binary directories in entries 0x13 (WBInfo), 0x27
/// (WBInfo2) and 0x119 (DistortionInfo).
pub(super) fn subdirectory(id: u16, data: &[u8], order: ByteOrder) -> Option<Vec<Tag>> {
    let word = |index: usize| {
        data.get(2 * index..2 * index + 2)
            .map(|bytes| order.u16(bytes))
    };
    let mut tags = Vec::new();
    let mut add = |name: String, value: Value, display: Option<String>| {
        let mut tag = Tag::new(Group::PanasonicRaw, name, value);
        tag.display = display;
        tags.push(tag);
    };
    match id {
        0x0013 | 0x0027 => {
            let levels = if id == 0x0013 { 2 } else { 3 };
            let label = if id == 0x0013 {
                "WB_RBLevels"
            } else {
                "WB_RGBLevels"
            };
            if let Some(count) = word(0) {
                add("NumWBEntries".into(), Value::Unsigned(count.into()), None);
            }
            for entry in 1..=7 {
                let at = 1 + (levels + 1) * (entry - 1);
                if let Some(kind) = word(at) {
                    let display = lookup(kind.into(), LIGHT_SOURCE).map(str::to_owned);
                    add(
                        format!("WBType{entry}"),
                        Value::Unsigned(kind.into()),
                        display,
                    );
                }
                let values: Option<Vec<Value>> = (0..levels)
                    .map(|index| word(at + 1 + index).map(|level| Value::Unsigned(level.into())))
                    .collect();
                if let Some(values) = values {
                    add(format!("{label}{entry}"), Value::List(values), None);
                }
            }
        }
        0x0119 => {
            // shortcut: the reference warns when the checksums disagree; the
            // warning is not reported
            let signed = |index| word(index).map(|word| f64::from(word as i16));
            for (index, name) in [(2, "DistortionParam02"), (4, "DistortionParam04")] {
                if let Some(value) = signed(index) {
                    add(name.into(), Value::Float(value / 32768.0), None);
                }
            }
            if let Some(value) = signed(5) {
                add(
                    "DistortionScale".into(),
                    Value::Float(1.0 / (1.0 + value / 32768.0)),
                    None,
                );
            }
            if let Some(value) = word(7) {
                let value = value & 0x0f;
                let display = lookup(value.into(), &[(0, "Off"), (1, "On")]).map(str::to_owned);
                add(
                    "DistortionCorrection".into(),
                    Value::Unsigned(value.into()),
                    display,
                );
            }
            for (index, name) in [
                (8, "DistortionParam08"),
                (9, "DistortionParam09"),
                (11, "DistortionParam11"),
            ] {
                if let Some(value) = signed(index) {
                    add(name.into(), Value::Float(value / 32768.0), None);
                }
            }
        }
        _ => return None,
    }
    Some(tags)
}

/// The metadata of the embedded JPEG preview, the reference's document 1,
/// whose groups merge with the file's in its output. Its file type and
/// composites are not its own: the reference makes composites once.
pub(super) fn embedded(data: &[u8], offset: u64, options: &ReadOptions) -> Vec<Tag> {
    let Ok(jpeg) = crate::formats::jpeg::read(&mut Cursor::new(data), options) else {
        return Vec::new();
    };
    jpeg.tags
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
                && let Some(start) = tag.converted.as_ref().and_then(Value::as_u64)
            {
                tag.converted = Some(Value::Unsigned(start + offset));
            }
            tag
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn white_balance_entries_step_past_their_levels() {
        // NumWBEntries 1, then WBType 1 (Daylight) with levels 300 400
        let data: Vec<u8> = [1u16, 1, 300, 400]
            .iter()
            .flat_map(|word| word.to_le_bytes())
            .collect();
        let tags = subdirectory(0x0013, &data, ByteOrder::Little).unwrap();
        let names: Vec<_> = tags.iter().map(Tag::name).collect();
        assert_eq!(names, ["NumWBEntries", "WBType1", "WB_RBLevels1"]);
        assert_eq!(tags[1].display.as_deref(), Some("Daylight"));
        assert_eq!(
            tags[2].raw,
            Value::List(vec![Value::Unsigned(300), Value::Unsigned(400)])
        );
    }
}
