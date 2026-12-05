//! OpenEXR attributes before the offset table and coded image data.

use std::io::{BufRead, BufReader, Read, Seek};

use super::blocks::{self, Family};
use crate::{
    ByteOrder, Diagnostic, Error, Group, Metadata, Rational, ReadOptions, Tag, Value, exif, number,
    xmp,
};

pub(super) fn detect(head: &[u8]) -> bool {
    head.starts_with(b"\x76\x2f\x31\x01")
}

fn c_string(reader: &mut impl BufRead, max: u64) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    reader.take(max + 1).read_until(0, &mut bytes)?;
    if bytes.pop() != Some(0) {
        return Err(Error::InvalidContainer("EXR format error"));
    }
    Ok(bytes)
}

fn tag(output: &mut Metadata, name: impl Into<String>, value: Value, display: Option<String>) {
    let mut tag = Tag::new(Group::OpenExr, name, value);
    tag.list = matches!(tag.raw, Value::List(_));
    tag.display = display;
    output.tags.push(tag);
}

pub(super) fn read(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
) -> Result<Metadata, Error> {
    input.rewind()?;
    let mut budget = options.max_metadata_bytes;
    let header = blocks::bytes(input, 0..8, &mut budget)?;
    let mut input = BufReader::new(input);
    let flags = ByteOrder::Little.u32(&header[4..]);
    let mut output = blocks::file("EXR", "EXR", "image/x-exr");
    tag(&mut output, "EXRVersion", (flags & 255).into(), None);
    let features = [
        (9, "Tiled"),
        (10, "Long names"),
        (11, "Deep data"),
        (12, "Multipart"),
    ];
    let description = features
        .into_iter()
        .filter_map(|(bit, label)| (flags & (1 << bit) != 0).then_some(label))
        .collect::<Vec<_>>()
        .join(", ");
    tag(
        &mut output,
        "Flags",
        (flags & !255).into(),
        Some(if description.is_empty() {
            "(none)".to_owned()
        } else {
            description
        }),
    );
    let max = if flags & 0x400 != 0 { 255 } else { 31 };
    let multipart = options.extract_exr_parts && flags & 0x1000 != 0;
    let mut part = 0;
    let mut dimensions = None;
    loop {
        let mut at = input.stream_position()?;
        let name = match c_string(&mut input, max) {
            Ok(name) if name.is_empty() => {
                if !multipart || input.fill_buf()?.first().is_none_or(|&byte| byte == 0) {
                    break;
                }
                budget = budget
                    .checked_sub(1)
                    .ok_or(Error::LimitExceeded("metadata bytes"))?;
                part += 1;
                continue;
            }
            Ok(name) => name,
            Err(_) => {
                output.diagnostics.push(Diagnostic {
                    location: None,
                    offset: at,
                    message: "EXR format error".into(),
                });
                break;
            }
        };
        let kind = c_string(&mut input, max)?;
        if kind.is_empty() {
            return Err(Error::InvalidContainer("EXR format error"));
        }
        let mut size = [0; 4];
        input.read_exact(&mut size)?;
        let size = u32::from_le_bytes(size) as usize;
        let prefix = name.len() + kind.len() + 6;
        at += prefix as u64;
        budget = budget
            .checked_sub(prefix as u64 + size as u64)
            .ok_or(Error::LimitExceeded("metadata bytes"))?;
        let mut data = vec![0; size];
        if let Err(error) = input.read_exact(&mut data) {
            if error.kind() != std::io::ErrorKind::UnexpectedEof {
                return Err(error.into());
            }
            output.diagnostics.push(Diagnostic {
                location: None,
                offset: at,
                message: "Truncated or corrupted EXR file".into(),
            });
            break;
        }
        let name = String::from_utf8_lossy(&name);
        let first_tag = output.tags.len();
        match name.as_ref() {
            "exif" => {
                if let Some(data) = data.get(4..) {
                    Family::Exif.extract(data, at + 4, &mut output, options);
                }
            }
            "xmp" => {
                Family::Xmp.extract(&data, at, &mut output, options);
            }
            _ => {
                if part == 0
                    && (name == "dataWindow" || (name == "displayWindow" && dimensions.is_none()))
                    && kind == b"box2i"
                    && data.len() == 16
                {
                    let [left, top, right, bottom] = [0, 4, 8, 12]
                        .map(|at| i64::from(ByteOrder::Little.u32(&data[at..]) as i32));
                    dimensions = Some((right - left + 1, bottom - top + 1));
                }
                attribute_tag(&mut output, &name, &kind, &data);
            }
        }
        if part != 0 {
            for tag in &mut output.tags[first_tag..] {
                tag.document = Some(Box::new([part]));
            }
        }
    }
    if let Some((width, height)) = dimensions {
        for (name, value) in [("ImageWidth", width), ("ImageHeight", height)] {
            let value = u64::try_from(value).map_or(Value::Signed(value), Value::Unsigned);
            output.tags.push(Tag::new(Group::File, name, value));
        }
    }
    Ok(output)
}

fn attribute_tag(output: &mut Metadata, name: &str, kind: &[u8], data: &[u8]) {
    let value = attribute(kind, data).unwrap_or_else(|| "<bad>".into());
    let adapted = match name {
        "altitude" => "GPSAltitude",
        "capDate" => "DateTimeOriginal",
        "envmap" => "EnvironmentMap",
        "expTime" => "ExposureTime",
        "focus" => "FocusDistance",
        "isoSpeed" => "ISO",
        "latitude" => "GPSLatitude",
        "longitude" => "GPSLongitude",
        "utcOffset" => "TimeZone",
        "wrapmodes" => "WrapModes",
        "xDensity" => "XResolution",
        _ => name,
    };
    let display =
        match adapted {
            "Compression" | "compression" => lookup(
                &value,
                &[
                    "None", "RLE", "ZIPS", "ZIP", "PIZ", "PXR24", "B44", "B44A", "DWAA", "DWAB",
                ],
            ),
            "lineOrder" => lookup(&value, &["Increasing Y", "Decreasing Y", "Random Y"]),
            "EnvironmentMap" => lookup(&value, &["Latitude/Longitude", "Cube"]),
            "aperture" => value.as_f64().map(|number| format!("{number:.1}")),
            "FocusDistance" => Some(format!("{value} m")),
            "ExposureTime" => value.as_f64().map(xmp::print_exposure_time),
            "GPSAltitude" => value
                .as_f64()
                .filter(|number| number.is_finite())
                .map(|number| {
                    let altitude = (number * 10.0).trunc() / 10.0;
                    let direction = if altitude < 0.0 { "Below" } else { "Above" };
                    format!("{} m {direction} Sea Level", number::perl(altitude.abs()))
                }),
            "GPSLatitude" | "GPSLongitude" => value
                .as_f64()
                .filter(|number| number.is_finite())
                .map(|number| {
                    let direction = match (adapted, number < 0.0) {
                        ("GPSLatitude", false) => 'N',
                        ("GPSLatitude", true) => 'S',
                        (_, false) => 'E',
                        (_, true) => 'W',
                    };
                    format!("{} {direction}", exif::dms(number))
                }),
            "TimeZone" => value
                .as_f64()
                .filter(|number| number.is_finite())
                .map(|seconds| {
                    let sign = if seconds < 0.0 { '-' } else { '+' };
                    let minutes = (seconds.abs() / 60.0).round() as u64;
                    format!("{sign}{:02}:{:02}", minutes / 60, minutes % 60)
                }),
            _ => None,
        };
    let mut capital = true;
    let mut name: String = adapted
        .chars()
        .filter_map(|ch| {
            let output = if capital { ch.to_ascii_uppercase() } else { ch };
            capital = !ch.is_ascii_alphabetic();
            (ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_')).then_some(output)
        })
        .collect();
    if name.len() == 1 {
        name.insert_str(0, "Tag");
    } else if name.is_empty() {
        name = "Invalid".into();
    }
    tag(output, name, value, display);
}

fn lookup(value: &Value, labels: &[&str]) -> Option<String> {
    labels
        .get(value.as_u64()? as usize)
        .map(|label| (*label).to_owned())
}

fn list_strings(bytes: &[u8], channels: bool) -> Option<Value> {
    let mut rest = bytes;
    let mut items = Vec::new();
    while !rest.is_empty() {
        if channels {
            let length = rest.iter().position(|&byte| byte == 0)?;
            if length == 0 {
                break;
            }
            let name = String::from_utf8_lossy(&rest[..length]);
            let skip = length + 1;
            let data = rest.get(skip..skip + 16)?;
            let pixel = ByteOrder::Little.u32(data);
            let pixel = match pixel {
                0 => "int8u".into(),
                1 => "half".into(),
                2 => "float".into(),
                _ => format!("unknown({pixel})"),
            };
            let linear = if data[4] != 0 { " linear" } else { "" };
            let x = ByteOrder::Little.u32(&data[8..]);
            let y = ByteOrder::Little.u32(&data[12..]);
            items.push(format!("{name} {pixel}{linear} {x} {y}").into());
            rest = &rest[skip + 16..];
        } else {
            let size = ByteOrder::Little.u32(rest.get(..4)?) as usize;
            let (text, next) = rest[4..].split_at_checked(size)?;
            items.push(String::from_utf8_lossy(text).into_owned().into());
            rest = next;
        }
    }
    Some(Value::List(items))
}

type AttributeFormat = (usize, usize, fn(&[u8]) -> Value);

fn attribute(kind: &[u8], bytes: &[u8]) -> Option<Value> {
    let order = ByteOrder::Little;
    let (width, count, convert): AttributeFormat = match kind {
        b"compression" | b"envmap" | b"lineOrder" => {
            return Some(u32::from(*bytes.first()?).into());
        }
        b"string" => {
            let end = bytes
                .iter()
                .position(|&byte| byte == 0)
                .unwrap_or(bytes.len());
            return Some(String::from_utf8_lossy(&bytes[..end]).into_owned().into());
        }
        b"chlist" | b"stringvector" => return list_strings(bytes, kind == b"chlist"),
        b"rational" if bytes.len() == 8 => {
            return Some(Value::Rational(Rational::new(
                i64::from(order.u32(bytes) as i32),
                i64::from(order.u32(&bytes[4..]) as i32),
            )));
        }
        b"tiledesc" if bytes.len() >= 9 => {
            let mode = bytes[8];
            let x = order.u32(bytes);
            let y = order.u32(&bytes[4..]);
            let level = match mode & 15 {
                0 => "One Level".into(),
                1 => "MIMAP Levels".into(),
                2 => "RIPMAP Levels".into(),
                value => format!("Unknown Levels ({value})"),
            };
            let rounding = match mode >> 4 {
                0 => "Round Down".into(),
                1 => "Round Up".into(),
                value => format!("Unknown Rounding ({value})"),
            };
            return Some(format!("{x}x{y}; {level}; {rounding}").into());
        }
        b"timecode" => (4, 2, |bytes| ByteOrder::Little.u32(bytes).into()),
        b"double" => (8, 1, |bytes| {
            Value::Float(f64::from_le_bytes(bytes.try_into().expect("EXR double")))
        }),
        b"box2i" | b"v2i" | b"v3i" | b"keycode" | b"int" => {
            let count = match kind {
                b"box2i" => 4,
                b"v2i" => 2,
                b"v3i" => 3,
                b"keycode" => 7,
                _ => 1,
            };
            (4, count, |bytes| {
                (ByteOrder::Little.u32(bytes) as i32).into()
            })
        }
        b"box2f" | b"chromaticities" | b"float" | b"m33f" | b"m44f" | b"v2f" | b"v3f" => {
            let count = match kind {
                b"box2f" => 4,
                b"chromaticities" => 8,
                b"m33f" => 9,
                b"m44f" => 16,
                b"v2f" => 2,
                b"v3f" => 3,
                _ => 1,
            };
            (4, count, |bytes| {
                Value::Float(f64::from(f32::from_bits(ByteOrder::Little.u32(bytes))))
            })
        }
        _ => return Some(Value::Bytes(bytes.to_vec())),
    };
    let mut items = bytes.get(..width * count)?.chunks_exact(width).map(convert);
    if count == 1 {
        items.next()
    } else {
        Some(
            items
                .map(|item| item.to_string())
                .collect::<Vec<_>>()
                .join(" ")
                .into(),
        )
    }
}
