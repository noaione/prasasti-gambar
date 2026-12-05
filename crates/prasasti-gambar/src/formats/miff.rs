//! ImageMagick MIFF text headers and embedded profiles.

use std::io::{BufReader, Read, Seek, SeekFrom};

use super::blocks::{self, Family};
use crate::{Diagnostic, Error, Group, Metadata, ReadOptions, Tag, photoshop};

pub(super) fn detect(head: &[u8]) -> bool {
    head.starts_with(b"id=ImageMagick")
}

pub(super) fn read(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
) -> Result<Metadata, Error> {
    let end = input.seek(SeekFrom::End(0))?;
    input.rewind()?;
    let mut reader = BufReader::new(input);
    let mut data = Vec::new();
    let limit = options.max_metadata_bytes;
    let mut old_header = false;
    for byte in reader.by_ref().bytes() {
        data.push(byte?);
        if data.len() as u64 > limit {
            return Err(Error::LimitExceeded("metadata bytes"));
        }
        if data.ends_with(b":\x1a") {
            break;
        }
        if data.ends_with(b":\n") || data.ends_with(b":\r\n") {
            old_header = true;
            break;
        }
    }
    let mut at = data.len() as u64;
    let mut budget = limit - at;
    let mut output = blocks::file("MIFF", "MIFF", "application/x-magick-image");
    let mut profiles = Vec::new();
    let mut chunks = data
        .split(|byte| byte.is_ascii_whitespace() || *byte == 12)
        .filter(|chunk| !chunk.is_empty());
    while let Some(chunk) = chunks.next() {
        if chunk.starts_with(b":") {
            break;
        }
        if chunk.starts_with(b"{") {
            if !chunk.ends_with(b"}") {
                for next in chunks.by_ref() {
                    if next.ends_with(b"}") {
                        break;
                    }
                }
            }
            continue;
        }
        let Some(separator) = chunk.iter().rposition(|&byte| byte == b'=') else {
            warn(&mut output, 0, "Unrecognized MIFF data");
            break;
        };
        let (key, raw) = (&chunk[..separator], &chunk[separator + 1..]);
        let key = String::from_utf8_lossy(key);
        let mut value = String::from_utf8_lossy(raw).into_owned();
        if value.starts_with('{') {
            if !value.ends_with('}') {
                for next in chunks.by_ref() {
                    value.push(' ');
                    value.push_str(&String::from_utf8_lossy(next));
                    if next.ends_with(b"}") {
                        break;
                    }
                }
            }
            let Some(interior) = value
                .strip_prefix('{')
                .and_then(|value| value.strip_suffix('}'))
            else {
                break;
            };
            value = interior.to_owned();
        }
        if let Some(family) = key.strip_prefix("profile-") {
            profiles.push((family.to_owned(), value));
            continue;
        }
        let lower = key.to_ascii_lowercase();
        let name = match lower.as_str() {
            "background-color" => "BackgroundColor",
            "blue-primary" => "BluePrimary",
            "border-color" => "BorderColor",
            "matt-color" => "MattColor",
            "class" => "Class",
            "colors" => "Colors",
            "colorspace" => "ColorSpace",
            "columns" => "ImageWidth",
            "compression" => "Compression",
            "delay" => "Delay",
            "depth" => "Depth",
            "dispose" => "Dispose",
            "gamma" => "Gamma",
            "green-primary" => "GreenPrimary",
            "id" => "ID",
            "iterations" => "Iterations",
            "label" => "Label",
            "matte" => "Matte",
            "montage" => "Montage",
            "packets" => "Packets",
            "page" => "Page",
            "red-primary" => "RedPrimary",
            "rendering-intent" => "RenderingIntent",
            "resolution" => "Resolution",
            "rows" => "ImageHeight",
            "scene" => "Scene",
            "signature" => "Signature",
            "units" => "Units",
            "white-point" => "WhitePoint",
            _ => &key,
        };
        let value = if matches!(name, "ImageWidth" | "ImageHeight") {
            value
                .parse::<u32>()
                .map_or_else(|_| value.into(), Into::into)
        } else {
            value.into()
        };
        output.tags.push(Tag::new(Group::Miff, name, value));
    }
    if old_header {
        return Ok(output);
    }
    for (name, value) in profiles {
        let Ok(size) = value.parse::<u64>() else {
            warn(
                &mut output,
                at,
                format!("Invalid length for {name} profile"),
            );
            break;
        };
        let Some(stop) = at.checked_add(size).filter(|stop| *stop <= end) else {
            warn(
                &mut output,
                at,
                format!("Error reading {name} profile ({size} bytes)"),
            );
            break;
        };
        let data = blocks::bytes(&mut reader, at..stop, &mut budget)?;
        match name.as_str() {
            "icc" => Family::Icc.extract(&data, at, &mut output, options),
            "iptc" if data.starts_with(b"8BIM") => {
                for message in photoshop::extract(&data, false, &mut output, options) {
                    warn(&mut output, at, message);
                }
            }
            "APP1" | "exif" | "xmp" if data.starts_with(b"Exif\0\0") => {
                Family::Exif.extract(&data[6..], 12, &mut output, options);
            }
            "APP1" | "exif" | "xmp" if data.starts_with(b"http://ns.adobe.com/xap/1.0/\0") => {
                Family::Xmp.extract(&data[29..], at + 29, &mut output, options);
            }
            _ => warn(&mut output, at, format!("Unknown MIFF {name} profile data")),
        }
        at = stop;
    }
    Ok(output)
}

fn warn(output: &mut Metadata, offset: u64, message: impl Into<String>) {
    output.diagnostics.push(Diagnostic {
        location: None,
        offset,
        message: message.into(),
    });
}
