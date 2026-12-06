//! Kodak's TIFF directory uses a separate maker-note tag table.

use std::fmt::Write;

use super::{Directory, Kind, interpret, print, reference};
use crate::{ByteOrder, Diagnostic, Group, Metadata, ReadOptions, Tag, TagId, Value, icc};

pub(super) fn collect(
    directory: &Directory<'_>,
    order: ByteOrder,
    output: &mut Metadata,
    options: &ReadOptions,
) {
    for entry in &directory.entries {
        match entry.id {
            0x03f1 => {
                textual_info(&entry.data, entry.offset, output);
                continue;
            }
            0x03fd if entry.count == 72 => {
                if let Some(gains) = entry.data.get(40..46) {
                    let gains: Vec<Value> = gains
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|word| {
                            let gain = f64::from(order.u16(word));
                            Value::Float(if gain == 0.0 { gain } else { 2048.0 / gain })
                        })
                        .collect();
                    let mut tag = Tag::new(Group::MakerNotes, "WB_RGBLevels", Value::List(gains));
                    tag.location = Some("KodakIFD".into());
                    output.tags.push(tag);
                }
                continue;
            }
            0x1392 => {
                let warnings = icc::extract(&entry.data, output, options.unknown_tags);
                output
                    .diagnostics
                    .extend(warnings.into_iter().map(|message| Diagnostic {
                        location: None,
                        offset: entry.offset,
                        message,
                    }));
                continue;
            }
            _ => {}
        }
        let info = match entry.id {
            0x03fd => Some(("ProcessingParameters", print::BINARY, 0)),
            0x0406 => Some(("CameraTemperature", 0, 0)),
            id => print::named_in(reference::KODAK_NAMES, id),
        };
        let (name, flags, format) = match info {
            Some((_, flags, _)) if flags & print::UNKNOWN != 0 && !options.unknown_tags => continue,
            Some((name, flags, format)) => (name.to_owned(), flags, format),
            None if options.unknown_tags => (format!("Kodak_IFD_0x{:04x}", entry.id), 0, 0),
            None => continue,
        };
        let kind = Kind::from_id(format).unwrap_or(entry.kind);
        let raw = kind.decode(&entry.data, order);
        let mut tag = Tag::new(Group::MakerNotes, name, raw);
        tag.location = Some("KodakIFD".into());
        tag.id = TagId::Tiff(entry.id);
        tag.stored = Some(entry.data.to_vec());
        tag.converted = interpret::rational_values(&tag.raw);
        match tag.name() {
            "KodakLook" => {
                let text = interpret::fix_utf8(&entry.data);
                tag.converted = Some(text.replace('\0', "\n").into());
            }
            "DarkFrameShortExposure" | "DarkFrameLongExposure" => {
                tag.converted = tag.value().as_f64().map(|value| (value / 1e6).into());
            }
            _ if flags & print::BINARY != 0 => {
                let data = match kind {
                    Kind::Undefined => entry.data.to_vec(),
                    Kind::Ascii => tag.value().to_string().into_bytes(),
                    _ => {
                        let mut text = String::new();
                        for word in entry.data.chunks_exact(kind.width()) {
                            if !text.is_empty() {
                                text.push(' ');
                            }
                            let raw = kind.decode(word, order);
                            let shown = interpret::rational_values(&raw).unwrap_or(raw);
                            write!(text, "{shown}").expect("writing to a string");
                        }
                        text.into_bytes()
                    }
                };
                tag.converted = Some(Value::Bytes(data));
            }
            _ if kind == Kind::Undefined => {
                tag.converted = match entry.data.as_ref() {
                    [byte] => Some(Value::Unsigned((*byte).into())),
                    bytes => Some(interpret::fix_utf8(bytes).trim_matches('\0').into()),
                };
            }
            _ => {}
        }
        if entry.id != 0x0406 || entry.count == 1 {
            tag.display =
                print::display_from(reference::KODAK, entry.id, tag.name(), tag.value(), order);
        }
        output.tags.push(tag);
    }
}

fn textual_info(data: &[u8], offset: u64, output: &mut Metadata) {
    let text = super::field::text(data);
    let mut other = Vec::new();
    let mut found = false;
    for line in text.split(['\r', '\n']) {
        let Some((key, raw)) = line.split_once(':') else {
            if !line.trim().is_empty() {
                other.push(line.trim().to_owned());
            }
            continue;
        };
        found = true;
        let name = match key {
            "AF Function" => "AFMode",
            "Camera" => "CameraModel",
            "Compensation" => "ExposureCompensation",
            "Flash Compensation" => "FlashExposureComp",
            "Height" => "KodakImageHeight",
            "ISO Speed" => "ISO",
            "Shutter" => "ShutterSpeed",
            "Width" => "KodakImageWidth",
            _ => "",
        };
        let name = if name.is_empty() {
            let mut parts = key.split_whitespace();
            let mut joined = parts.next().unwrap_or_default().to_owned();
            for word in parts {
                if joined.ends_with(|char: char| char.is_ascii_uppercase()) {
                    joined.push('_');
                }
                let mut chars = word.chars();
                joined.extend(chars.next().into_iter().flat_map(char::to_uppercase));
                joined.push_str(chars.as_str());
            }
            joined.retain(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'));
            if joined.is_empty() {
                "NoName".into()
            } else {
                joined
            }
        } else {
            name.to_owned()
        };
        let raw = raw.trim_start();
        let mut tag = Tag::new(Group::MakerNotes, name, raw.into());
        tag.location = Some("Kodak".into());
        match tag.name() {
            "Aperture" | "MaxAperture" | "MinAperture" => {
                tag.converted = Some(raw.strip_prefix(['f', 'F']).unwrap_or(raw).into());
            }
            "FocalLength" => tag.display = Some(format!("{raw} mm")),
            "Lens" => tag.priority = 0,
            "ExposureMode" => {
                tag.display = Some(
                    match raw {
                        "M" => "Manual",
                        "A" => "Aperture Priority",
                        "S" => "Shutter Priority",
                        "P" => "Program",
                        "B" => "Bulb",
                        _ => raw,
                    }
                    .into(),
                )
            }
            _ => {}
        }
        output.tags.push(tag);
    }
    if !found {
        output.diagnostics.push(Diagnostic {
            location: None,
            offset,
            message: "[minor] Can't parse Kodak TextualInfo data".into(),
        });
    } else if !other.is_empty() {
        let mut tag = Tag::new(Group::MakerNotes, "OtherInfo", other.into());
        tag.location = Some("Kodak".into());
        tag.list = true;
        output.tags.push(tag);
    }
}
