//! Sigma X3F metadata. Sensor sections are never loaded by the reader.

use std::io::{Read, Seek, SeekFrom};
use std::ops::Range;

use super::blocks;
use crate::{Error, Group, Metadata, ReadOptions, Tag, Value, exif, makernotes, number, xmp};

const JPEG_HEADER: &[u8] = b"SECi\0\0\x02\0\x02\0\0\0\x12\0\0\0";
const JPEG_EXIF: &[u8] = b"\xff\xd8\xff\xe1";

struct Section {
    kind: [u8; 4],
    data: Range<u64>,
}

fn word(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().expect("four bytes"))
}

pub(super) fn detect(head: &[u8]) -> bool {
    head.starts_with(b"FOVb")
}

fn directory(
    input: &mut (impl Read + Seek),
    minimum: u64,
    budget: &mut u64,
) -> Result<Vec<Section>, Error> {
    let end = input.seek(SeekFrom::End(0))?;
    let footer = end
        .checked_sub(4)
        .ok_or(Error::InvalidContainer("missing X3F pointer"))?;
    let offset = u64::from(word(&blocks::bytes(input, footer..end, budget)?, 0));
    if offset < minimum || offset + 12 > footer {
        return Err(Error::InvalidContainer("invalid X3F directory offset"));
    }
    let header = blocks::bytes(input, offset..offset + 12, budget)?;
    let entries_end = offset + 12 + 12 * u64::from(word(&header, 8));
    if !header.starts_with(b"SECd") || entries_end > footer {
        return Err(Error::InvalidContainer("invalid X3F directory"));
    }
    let bytes = blocks::bytes(input, offset + 12..entries_end, budget)?;
    bytes
        .as_chunks::<12>()
        .0
        .iter()
        .map(|entry| {
            let start = u64::from(word(entry, 0));
            let end = start + u64::from(word(entry, 4));
            if start < minimum || end > offset {
                return Err(Error::InvalidContainer("invalid X3F section range"));
            }
            Ok(Section {
                kind: entry[8..].try_into().expect("section type"),
                data: start..end,
            })
        })
        .collect()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes.split(|byte| *byte == 0).next().unwrap_or_default()).into_owned()
}

fn header_size(version: u32) -> (usize, usize) {
    match version {
        0..=0x20000 => (40, 0),
        0x20001..=0x20002 => (72, 160),
        0x20003..=0x3ffff => (104, 160),
        _ => (0x300, 0),
    }
}

pub(super) fn read(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
) -> Result<Metadata, Error> {
    let mut budget = options.max_metadata_bytes;
    let base = blocks::bytes(input, 0..40, &mut budget)?;
    let version = word(&base, 4);
    let (size, extra) = header_size(version);
    let header = [
        base,
        blocks::bytes(input, 40..(size + extra) as u64, &mut budget)?,
    ]
    .concat();
    let sections = directory(input, header.len() as u64, &mut budget)?;
    let mut output = blocks::file("X3F", "X3F", "image/x-sigma-x3f");
    add(
        &mut output,
        "FileVersion",
        format!("{}.{}", version >> 16, version & 0xffff),
        None,
    );
    if version < 0x40000 {
        add(
            &mut output,
            "ImageUniqueID",
            header[8..24]
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>(),
            None,
        );
        let bits = word(&header, 24);
        let display = if bits == 0 {
            "(none)".into()
        } else {
            (0..32)
                .filter(|bit| bits & (1 << bit) != 0)
                .map(|bit| format!("[{bit}]"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        add(&mut output, "MarkBits", bits, Some(display));
    }
    let dimensions = if version < 0x40000 { 28 } else { 40 };
    for (index, name) in ["ImageWidth", "ImageHeight", "Rotation"]
        .into_iter()
        .enumerate()
    {
        add(
            &mut output,
            name,
            word(&header, dimensions + index * 4),
            None,
        );
    }
    if matches!(size, 72 | 104) {
        add(&mut output, "WhiteBalance", text(&header[40..72]), None);
    }
    if size == 104 {
        add(
            &mut output,
            "SceneCaptureType",
            text(&header[72..104]),
            None,
        );
    }
    if extra != 0 {
        let names = [
            "Unused",
            "ExposureAdjust",
            "Contrast",
            "Shadow",
            "Highlight",
            "Saturation",
            "Sharpness",
            "RedAdjust",
            "GreenAdjust",
            "BlueAdjust",
            "X3FillLight",
        ];
        for (index, &id) in header[size..size + 32].iter().enumerate() {
            if id != 0
                && let Some(name) = names.get(usize::from(id))
            {
                let value = f64::from(f32::from_bits(word(&header, size + 32 + index * 4)));
                if value.is_finite() {
                    add(&mut output, name, value, Some(format!("{value:.1}")));
                }
            }
        }
    }
    let mut jpeg_tags = Vec::new();
    for section in sections {
        match &section.kind {
            b"PROP" => {
                let data = blocks::bytes(input, section.data, &mut budget)?;
                properties(&data, &mut output, options.unknown_tags)?;
            }
            b"IMA2" | b"IMAG" if section.data.end - section.data.start >= 28 => {
                let start = section.data.start + 28;
                let header = blocks::bytes(input, section.data.start..start, &mut budget)?;
                if !header.starts_with(JPEG_HEADER) {
                    continue;
                }
                let jpeg = blocks::bytes(input, start..section.data.end, &mut budget)?;
                let name = if &section.kind == b"IMA2" && jpeg.starts_with(JPEG_EXIF) {
                    if let Some(tags) = exif::embedded_jpeg(&jpeg, start, options) {
                        jpeg_tags.extend(tags);
                    }
                    "JpgFromRaw"
                } else {
                    "PreviewImage"
                };
                add(&mut output, name, Value::Bytes(jpeg), None);
            }
            _ => {}
        }
    }
    output
        .tags
        .extend(jpeg_tags.extract_if(.., |tag| tag.group == Group::File));
    // Grouped output lists the embedded JPEG's File group before SigmaRaw.
    output.tags.sort_by_key(|tag| tag.group != Group::File);
    output.tags.extend(jpeg_tags);
    Ok(output)
}

fn add(output: &mut Metadata, name: &str, value: impl Into<Value>, display: Option<String>) {
    let mut tag = Tag::new(Group::SigmaRaw, name, value.into());
    tag.display = display;
    output.tags.push(tag);
}

fn properties(data: &[u8], output: &mut Metadata, unknown: bool) -> Result<(), Error> {
    if data.len() < 24 || !data.starts_with(b"SECp") || word(data, 12) != 0 {
        return Err(Error::InvalidContainer("invalid X3F property header"));
    }
    let count = u64::from(word(data, 8));
    let limit = u64::from(word(data, 20));
    let start = 24 + count * 8;
    let end = start + limit * 2;
    if end > data.len() as u64 {
        return Err(Error::InvalidContainer("truncated X3F properties"));
    }
    let chars = data[start as usize..end as usize]
        .as_chunks::<2>()
        .0
        .iter()
        .copied()
        .map(u16::from_le_bytes)
        .collect::<Vec<_>>();
    let string = |offset: u32| {
        let start = offset as usize;
        let remaining = chars
            .get(start..)
            .ok_or(Error::InvalidContainer("invalid X3F property pointer"))?;
        let len = remaining
            .iter()
            .position(|&ch| ch == 0)
            .ok_or(Error::InvalidContainer("unterminated X3F property string"))?;
        Ok::<_, Error>(String::from_utf16_lossy(&remaining[..len]))
    };
    let mut string_work = (data.len() as u64).saturating_mul(4);
    for entry in data[24..start as usize].as_chunks::<8>().0 {
        let key = string(word(entry, 0))?;
        let value = string(word(entry, 4))?;
        string_work = string_work
            .checked_sub((key.len() + value.len()) as u64)
            .ok_or(Error::LimitExceeded("X3F property text"))?;
        property(output, &key, value, unknown);
    }
    Ok(())
}

fn property(output: &mut Metadata, key: &str, text: String, unknown: bool) {
    let name = match key {
        "AEMODE" => "MeteringMode",
        "AFAREA" => "AFArea",
        "AFINFOCUS" => "AFInFocus",
        "AFMODE" => "FocusMode",
        "AP_DESC" => "ApertureDisplayed",
        "APERTURE" => "FNumber",
        "BRACKET" => "BracketShot",
        "BURST" => "BurstShot",
        "CAMMANUF" => "Make",
        "CAMMODEL" => "Model",
        "CAMNAME" => "CameraName",
        "CAMSERIAL" => "SerialNumber",
        "CM_DESC" => "SceneCaptureType",
        "COLORSPACE" => "ColorSpace",
        "DRIVE" => "DriveMode",
        "EVAL_STATE" => "EvalState",
        "EXPCOMP" => "ExposureCompensation",
        "EXPNET" => "NetExposureCompensation",
        "EXPTIME" => "IntegrationTime",
        "FIRMVERS" => "FirmwareVersion",
        "FLASH" => "FlashMode",
        "FLASHEXPCOMP" => "FlashExpComp",
        "FLASHPOWER" => "FlashPower",
        "FLASHTTLMODE" => "FlashTTLMode",
        "FLASHTYPE" => "FlashType",
        "FLENGTH" => "FocalLength",
        "FLEQ35MM" => "FocalLengthIn35mmFormat",
        "FOCUS" => "Focus",
        "IMAGERBOARDID" => "ImagerBoardID",
        "IMAGERTEMP" => "SensorTemperature",
        "IMAGEBOARDID" => "ImageBoardID",
        "ISO" => "ISO",
        "LENSARANGE" => "LensApertureRange",
        "LENSFRANGE" => "LensFocalRange",
        "LENSMODEL" => "LensType",
        "PMODE" => "ExposureProgram",
        "RESOLUTION" => "Quality",
        "SENSORID" => "SensorID",
        "SH_DESC" => "ShutterSpeedDisplayed",
        "SHUTTER" => "ExposureTime",
        "TIME" => "DateTimeOriginal",
        "WB_DESC" => "WhiteBalance",
        "VERSION_BF" => "VersionBF",
        _ => {
            if unknown
                && !key.is_empty()
                && key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
            {
                add(output, &format!("SigmaRaw_{key}"), text, None);
            }
            return;
        }
    };
    if matches!(key, "WB_DESC" | "CM_DESC")
        && output
            .tags
            .iter()
            .any(|tag| tag.group == Group::SigmaRaw && tag.name() == name)
    {
        return;
    }
    let mut value = Value::Text(text.clone());
    let numeric = text.parse::<f64>().ok().filter(|v| v.is_finite());
    let display = match key {
        "AEMODE" => lookup(
            &text,
            &[
                ("8", "8-segment"),
                ("C", "Center-weighted average"),
                ("A", "Average"),
            ],
        ),
        "DRIVE" => lookup(
            &text,
            &[
                ("SINGLE", "Single Shot"),
                ("MULTI", "Multi Shot"),
                ("2S", "2 s Timer"),
                ("10S", "10 s Timer"),
                ("UP", "Mirror Up"),
                ("AB", "Auto Bracket"),
                ("OFF", "Off"),
            ],
        ),
        "FOCUS" => lookup(
            &text,
            &[
                ("AF", "Auto-focus Locked"),
                ("NO LOCK", "Auto-focus Didn't Lock"),
                ("M", "Manual"),
            ],
        ),
        "PMODE" => lookup(
            &text,
            &[
                ("P", "Program"),
                ("A", "Aperture Priority"),
                ("S", "Shutter Priority"),
                ("M", "Manual"),
            ],
        ),
        "RESOLUTION" => lookup(&text, &[("LOW", "Low"), ("MED", "Medium"), ("HI", "High")]),
        "LENSMODEL" => Some(if let Ok(id) = i64::from_str_radix(&text, 16) {
            value = id.into();
            makernotes::SIGMA_LENSES
                .get(&id.to_string())
                .map_or_else(|| format!("Unknown (0x{id:x})"), str::to_owned)
        } else {
            format!("Unknown ({text})")
        }),
        "FLASH" => {
            let mut display = text.to_ascii_lowercase();
            if let Some(first) = display.get_mut(..1) {
                first.make_ascii_uppercase();
            }
            Some(display)
        }
        "IMAGERTEMP" => Some(format!("{text} C")),
        "TIME" => {
            if let Some(seconds) = numeric.filter(|value| value.abs() <= 253_402_300_799.0) {
                value = number::unix_time(seconds).into();
            }
            None
        }
        "EXPTIME" | "SHUTTER" | "APERTURE" | "FLENGTH" | "FLEQ35MM" | "EXPCOMP" | "EXPNET" => {
            numeric.map(|mut n| {
                if key == "EXPTIME" {
                    n *= 1e-6;
                }
                if key == "EXPTIME" {
                    value = n.into();
                }
                match key {
                    "EXPTIME" | "SHUTTER" => xmp::print_exposure_time(n),
                    "APERTURE" => format!("{n:.1}"),
                    "FLENGTH" | "FLEQ35MM" => format!("{n:.1} mm"),
                    _ => makernotes::print_fraction(n),
                }
            })
        }
        _ => None,
    };
    add(output, name, value, display);
    if key == "LENSMODEL"
        && let Some(tag) = output.tags.last_mut()
    {
        // the LensID composite reads the Sigma lens table it printed with
        tag.lenses = Some(makernotes::SIGMA_LENSES);
    }
}

fn lookup(value: &str, labels: &[(&str, &str)]) -> Option<String> {
    Some(labels.iter().find(|(raw, _)| *raw == value).map_or_else(
        || format!("Unknown ({value})"),
        |(_, label)| (*label).into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn rejects_a_section_that_reaches_into_the_directory() {
        let mut bytes = vec![0; 52];
        bytes[..4].copy_from_slice(b"FOVb");
        bytes[40..44].copy_from_slice(b"SECd");
        bytes[48..52].copy_from_slice(&1u32.to_le_bytes());
        bytes.extend(40u32.to_le_bytes());
        bytes.extend(1u32.to_le_bytes());
        bytes.extend(b"PROP");
        bytes.extend(40u32.to_le_bytes());

        assert!(matches!(
            read(&mut Cursor::new(bytes), &ReadOptions::default()),
            Err(Error::InvalidContainer("invalid X3F section range"))
        ));
    }
}
