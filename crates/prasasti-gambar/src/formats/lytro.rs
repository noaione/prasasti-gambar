//! Lytro light-field photographs contain aligned JSON and preview segments.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};

use serde_json::Value as Json;

use super::blocks;
use crate::{ByteOrder, Diagnostic, Error, Group, Metadata, Tag, Value, exif, xmp};

pub(super) fn detect(head: &[u8]) -> bool {
    head.starts_with(b"\x89LFP\r\n\x1a\n")
}

pub(super) fn read(input: &mut (impl Read + Seek), budget: &mut u64) -> Result<Metadata, Error> {
    let len = input.seek(SeekFrom::End(0))?;
    let mut output = blocks::file("LFP", "LFP", "image/x-lytro-lfp");
    let mut position = 16;
    let mut json_index = None;
    let mut lists = HashMap::new();
    if len < position {
        return Err(Error::InvalidContainer("truncated LFP header"));
    }
    while len.saturating_sub(position) >= 16 {
        let head = blocks::bytes(input, position..position + 16, budget)?;
        let size = u64::from(ByteOrder::Big.u32(&head[12..]));
        let start = position.saturating_add(96);
        let warning = if !head.starts_with(b"\x89LF") {
            Some("LFP format error")
        } else if size >= (1 << 31) {
            Some("Invalid LFP segment size")
        } else if start > len {
            Some("Truncated LFP segment")
        } else if size <= 20_000_000 && size > len - start {
            Some("Truncated LFP data")
        } else {
            None
        };
        if let Some(message) = warning {
            output.diagnostics.push(Diagnostic {
                location: None,
                offset: position,
                message: message.into(),
            });
            break;
        }
        position = start.saturating_add(size.next_multiple_of(16));
        if !(3..=20_000_000).contains(&size) {
            continue;
        }
        let probe = blocks::bytes(input, start..start + 3, budget)?;
        if probe.starts_with(b"\xff\xd8\xff") {
            let jpeg = blocks::bytes(input, start..start + size, budget)?;
            output
                .tags
                .push(Tag::new(Group::Lytro, "EmbeddedImage", Value::Bytes(jpeg)));
        } else if probe[0] == b'{' {
            let data = blocks::bytes(input, start..start + size, budget)?;
            if !data[1..].trim_ascii_start().starts_with(b"\"") {
                continue;
            }
            let index = *json_index.get_or_insert_with(|| {
                let mut tag = Tag::new(Group::Lytro, "JSONMetadata", Value::List(Vec::new()));
                tag.list = true;
                tag.stored = Some(Vec::new());
                output.tags.push(tag);
                output.tags.len() - 1
            });
            let document = serde_json::from_slice::<Json>(&data);
            let tag = &mut output.tags[index];
            let stored = tag.stored.as_mut().expect("initialized block bytes");
            if !stored.is_empty() {
                stored.push(b'\n');
            }
            stored.extend_from_slice(&data);
            if let Value::List(blocks) = &mut tag.raw {
                blocks.push(Value::Bytes(data));
            }
            if let Ok(Json::Object(fields)) = document {
                for (key, value) in fields {
                    flatten(value, &capitalize(&key), false, &mut lists, &mut output);
                }
            } else {
                output.diagnostics.push(Diagnostic {
                    location: None,
                    offset: start,
                    message: "Invalid LFP metadata".into(),
                });
            }
        }
    }
    Ok(output)
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().collect::<String>() + chars.as_str()
    })
}

fn flatten(
    json: Json,
    path: &str,
    list: bool,
    lists: &mut HashMap<String, usize>,
    output: &mut Metadata,
) {
    let raw = match json {
        Json::Object(fields) => {
            for (name, value) in fields {
                flatten(
                    value,
                    &format!("{path}{}", capitalize(&name)),
                    false,
                    lists,
                    output,
                );
            }
            return;
        }
        Json::Array(items) => {
            for item in items {
                flatten(item, path, true, lists, output);
            }
            return;
        }
        Json::String(value) => value,
        _ => json.to_string(),
    };
    let mut tag = tag(path, raw);
    if list {
        let item = tag.converted.take().unwrap_or(tag.raw);
        if let Some(&index) = lists.get(path) {
            if let Value::List(items) = &mut output.tags[index].raw {
                items.push(item);
            }
            return;
        }
        lists.insert(path.to_owned(), output.tags.len());
        tag.raw = Value::List(vec![item]);
        tag.list = true;
    }
    output.tags.push(tag);
}

fn tag(path: &str, raw: String) -> Tag {
    let name = match path {
        "Type" => "CameraType",
        "CameraMake" => "Make",
        "CameraModel" => "Model",
        "CameraSerialNumber" => "SerialNumber",
        "CameraFirmware" => "FirmwareVersion",
        "DevicesAccelerometerSampleArrayTime" => "AccelerometerTime",
        "DevicesAccelerometerSampleArrayX" => "AccelerometerX",
        "DevicesAccelerometerSampleArrayY" => "AccelerometerY",
        "DevicesAccelerometerSampleArrayZ" => "AccelerometerZ",
        "DevicesClockZuluTime" => "DateTimeOriginal",
        "DevicesLensFNumber" => "FNumber",
        "DevicesLensFocalLength" => "FocalLength",
        "DevicesLensTemperature" => "LensTemperature",
        "DevicesSocTemperature" => "SocTemperature",
        "DevicesShutterFrameExposureDuration" => "FrameExposureTime",
        "DevicesShutterPixelExposureDuration" => "ExposureTime",
        "DevicesSensorPixelPitch" => "FocalPlaneXResolution",
        "DevicesSensorSensorSerial" => "SensorSerialNumber",
        "DevicesSensorIso" => "ISO",
        "ImageOrientation" => "Orientation",
        _ => "",
    };
    let name = if name.is_empty() {
        clean_name(path)
    } else {
        name.to_owned()
    };
    let value = raw
        .parse::<f64>()
        .unwrap_or_else(|_| crate::number::numify(&raw));
    let mut tag = Tag::new(Group::Lytro, name, raw.into());
    match path {
        "DevicesClockZuluTime" => {
            tag.converted = xmp::convert_date(&tag.raw.to_string(), false).map(Value::Text);
        }
        "DevicesLensFocalLength" => {
            let mm = value * 1000.0;
            tag.converted = Some(mm.into());
            tag.display = Some(format!("{mm:.1} mm"));
        }
        "DevicesSensorPixelPitch" => tag.converted = Some((25.4 / value / 1000.0).into()),
        "DevicesLensFNumber" => tag.display = exif::print_as(0x829d, "FNumber", &value.into()),
        "DevicesShutterFrameExposureDuration" | "DevicesShutterPixelExposureDuration" => {
            tag.display = exif::print_as(0x829a, "ExposureTime", &value.into());
        }
        "DevicesLensTemperature" | "DevicesSocTemperature" => {
            tag.display = Some(format!("{value:.1} C"))
        }
        "ImageLimitExposureBias" | "ImageModulationExposureBias" => {
            tag.display = Some(format!("{value:+.1}"));
        }
        "ImageOrientation" => {
            tag.display = Some(if value == 1.0 {
                "Horizontal (normal)".into()
            } else {
                format!("Unknown ({})", tag.raw)
            })
        }
        _ => {}
    }
    tag
}

fn clean_name(path: &str) -> String {
    let mut name = String::new();
    let mut upper = false;
    for ch in path.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_') {
            name.push(if upper { ch.to_ascii_uppercase() } else { ch });
            upper = false;
        } else {
            upper = true;
        }
    }
    let name = name.replace("ParametersVendorContentComLytroTags", "");
    name.strip_prefix("Devices").unwrap_or(&name).to_owned()
}
