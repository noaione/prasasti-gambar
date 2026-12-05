//! WordPerfect Graphics records and physical dimensions.

use std::io::{Read, Seek, SeekFrom};

use super::blocks;
use crate::{Diagnostic, Error, Group, Metadata, ReadOptions, Tag, Value};

const RECORDS_V1: &[(u8, &str)] = &[
    (0x01, "Fill Attributes"),
    (0x02, "Line Attributes"),
    (0x03, "Marker Attributes"),
    (0x04, "Polymarker"),
    (0x05, "Line"),
    (0x06, "Polyline"),
    (0x07, "Rectangle"),
    (0x08, "Polygon"),
    (0x09, "Ellipse"),
    (0x0a, "Reserved"),
    (0x0b, "Bitmap (Type 1)"),
    (0x0c, "Graphics Text (Type 1)"),
    (0x0d, "Graphics Text Attributes"),
    (0x0e, "Color Map"),
    (0x0f, "Start WPG (Type 1)"),
    (0x10, "End WPG"),
    (0x11, "PostScript Data (Type 1)"),
    (0x12, "Output Attributes"),
    (0x13, "Curved Polyline"),
    (0x14, "Bitmap (Type 2)"),
    (0x15, "Start Figure"),
    (0x16, "Start Chart"),
    (0x17, "PlanPerfect Data"),
    (0x18, "Graphics Text (Type 2)"),
    (0x19, "Start WPG (Type 2)"),
    (0x1a, "Graphics Text (Type 3)"),
    (0x1b, "PostScript Data (Type 2)"),
];

const RECORDS_V2: &[(u8, &str)] = &[
    (0x00, "End Marker"),
    (0x01, "Start WPG"),
    (0x02, "End WPG"),
    (0x03, "Form Settings"),
    (0x04, "Ruler Settings"),
    (0x05, "Grid Settings"),
    (0x06, "Layer"),
    (0x08, "Pen Style Definition"),
    (0x09, "Pattern Definition"),
    (0x0a, "Comment"),
    (0x0b, "Color Transfer"),
    (0x0c, "Color Palette"),
    (0x0d, "DP Color Palette"),
    (0x0e, "Bitmap Data"),
    (0x0f, "Text Data"),
    (0x10, "Chart Style"),
    (0x11, "Chart Data"),
    (0x12, "Object Image"),
    (0x15, "Polyline"),
    (0x16, "Polyspline"),
    (0x17, "Polycurve"),
    (0x18, "Rectangle"),
    (0x19, "Arc"),
    (0x1a, "Compound Polygon"),
    (0x1b, "Bitmap"),
    (0x1c, "Text Line"),
    (0x1d, "Text Block"),
    (0x1e, "Text Path"),
    (0x1f, "Chart"),
    (0x20, "Group"),
    (0x21, "Object Capsule"),
    (0x22, "Font Settings"),
    (0x25, "Pen Fore Color"),
    (0x26, "DP Pen Fore Color"),
    (0x27, "Pen Back Color"),
    (0x28, "DP Pen Back Color"),
    (0x29, "Pen Style"),
    (0x2a, "Pen Pattern"),
    (0x2b, "Pen Size"),
    (0x2c, "DP Pen Size"),
    (0x2d, "Line Cap"),
    (0x2e, "Line Join"),
    (0x2f, "Brush Gradient"),
    (0x30, "DP Brush Gradient"),
    (0x31, "Brush Fore Color"),
    (0x32, "DP Brush Fore Color"),
    (0x33, "Brush Back Color"),
    (0x34, "DP Brush Back Color"),
    (0x35, "Brush Pattern"),
    (0x36, "Horizontal Line"),
    (0x37, "Vertical Line"),
    (0x38, "Poster Settings"),
    (0x39, "Image State"),
    (0x3a, "Envelope Definition"),
    (0x3b, "Envelope"),
    (0x3c, "Texture Definition"),
    (0x3d, "Brush Texture"),
    (0x3e, "Texture Alignment"),
    (0x3f, "Pen Texture "),
];

pub(super) fn detect(head: &[u8]) -> bool {
    head.starts_with(b"\xffWPC")
}

fn little(bytes: &[u8]) -> u16 {
    u16::from_le_bytes(bytes[..2].try_into().expect("two bytes"))
}

fn int(input: &mut (impl Read + Seek), at: &mut u64, budget: &mut u64) -> Result<u32, Error> {
    let byte = blocks::bytes(input, *at..*at + 1, budget)?[0];
    *at += 1;
    if byte != 255 {
        return Ok(u32::from(byte));
    }
    let data = blocks::bytes(input, *at..*at + 2, budget)?;
    *at += 2;
    let word = little(&data);
    if word < 0x8000 {
        return Ok(u32::from(word));
    }
    let data = blocks::bytes(input, *at..*at + 2, budget)?;
    *at += 2;
    Ok((u32::from(word & 0x7fff) << 16) | u32::from(little(&data)))
}

fn size(record: &[u8], version: u8) -> Option<(f64, f64)> {
    if version == 1 {
        return Some((
            f64::from(little(record.get(2..4)?)) / 1200.0,
            f64::from(little(record.get(4..6)?)) / 1200.0,
        ));
    }
    let (xres, yres) = (little(record.get(..2)?), little(record.get(2..4)?));
    let point = |at| match record[4] {
        0 => Some(i64::from(little(record.get(at..at + 2)?) as i16)),
        1 => Some(i64::from(i32::from_le_bytes(
            record.get(at..at + 4)?.try_into().ok()?,
        ))),
        _ => None,
    };
    let width = if *record.get(4)? == 0 { 2 } else { 4 };
    let horizontal = (point(13 + 2 * width)? - point(13)?).abs() as f64;
    let vertical = (point(13 + 3 * width)? - point(13 + width)?).abs() as f64;
    let resolution = |value| f64::from(if value == 0 { 1200 } else { value });
    Some((horizontal / resolution(xres), vertical / resolution(yres)))
}

pub(super) fn read(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
) -> Result<Metadata, Error> {
    let mut budget = options.max_metadata_bytes;
    let end = input.seek(SeekFrom::End(0))?;
    let header = blocks::bytes(input, 0..16, &mut budget)?;
    let mut output = blocks::file("WPG", "WPG", "image/x-wpg");
    let version = header[10];
    output.tags.push(Tag::new(
        Group::File,
        "WPGVersion",
        format!("{version}.{}", header[11]).into(),
    ));
    if !matches!(version, 1 | 2) {
        output.diagnostics.push(Diagnostic {
            location: None,
            offset: 10,
            message: "Unsupported WPG version".into(),
        });
        return Ok(output);
    }
    let offset = u32::from_le_bytes(header[4..8].try_into().expect("WPG data offset"));
    let mut at = u64::from(offset.max(16));
    let mut records: Vec<(u8, usize)> = Vec::new();
    while at < end {
        let width = u64::from(version);
        if end - at < width {
            break;
        }
        let record = blocks::bytes(input, at..at + width, &mut budget)?;
        at += width;
        let kind = record[usize::from(version - 1)];
        if version == 2 {
            int(input, &mut at, &mut budget)?;
        }
        let length = u64::from(int(input, &mut at, &mut budget)?);
        let stop = at + length;
        if stop > end {
            output.diagnostics.push(Diagnostic {
                location: None,
                offset: at,
                message: "Truncated record".into(),
            });
            break;
        }
        if (version == 1 && kind == 15) || (version == 2 && kind == 1) {
            // The largest size-bearing header is 29 bytes.
            let data = blocks::bytes(input, at..stop.min(at + 29), &mut budget)?;
            if let Some((width, height)) = size(&data, version) {
                for (name, value) in [("ImageWidthInches", width), ("ImageHeightInches", height)] {
                    let mut tag = Tag::new(Group::File, name, Value::Float(value));
                    tag.display = Some(format!("{value:.2}"));
                    output.tags.push(tag);
                }
            } else {
                output.diagnostics.push(Diagnostic {
                    location: None,
                    offset: at,
                    message: if version == 1 {
                        "Truncated start record"
                    } else {
                        "Invalid integer precision"
                    }
                    .into(),
                });
            }
        }
        at = stop;
        if kind == 0 || (version == 2 && kind > 63) {
            break;
        }
        if let Some((last, count)) = records.last_mut()
            && *last == kind
        {
            *count += 1;
        } else {
            records.push((kind, 1));
        }
    }
    if !records.is_empty() {
        let (name, labels) = if version == 1 {
            ("Records", RECORDS_V1)
        } else {
            ("RecordsV2", RECORDS_V2)
        };
        let mut raw = Vec::new();
        let mut printed = Vec::new();
        for (code, count) in records {
            let label = labels
                .iter()
                .find_map(|(id, label)| (*id == code).then_some(*label))
                .map_or_else(|| format!("Unknown (0x{code:02x})"), str::to_owned);
            if count == 1 {
                raw.push(u32::from(code).into());
                printed.push(label.into());
            } else {
                raw.push(format!("{code}x{count}").into());
                printed.push(format!("{label} x {count}").into());
            }
        }
        let mut tag = Tag::new(Group::File, name, Value::List(raw));
        tag.display = Some(
            printed
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", "),
        );
        tag.printed = Some(Value::List(printed));
        tag.list = true;
        output.tags.push(tag);
    }
    Ok(output)
}
