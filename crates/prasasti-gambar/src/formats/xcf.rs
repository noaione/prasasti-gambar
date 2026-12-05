//! GIMP XCF image properties and embedded metadata parasites.

use std::io::{Read, Seek, SeekFrom};

use super::blocks::{self, Family};
use crate::{ByteOrder, Diagnostic, Error, Group, Metadata, ReadOptions, Tag, Value, iptc, xmp};

pub(super) fn detect(head: &[u8]) -> bool {
    head.starts_with(b"gimp xcf ")
}

fn tag(output: &mut Metadata, name: &str, value: impl Into<Value>, display: Option<&str>) {
    let mut tag = Tag::new(Group::Gimp, name, value.into());
    tag.display = display.map(str::to_owned);
    output.tags.push(tag);
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes.split(|&byte| byte == 0).next().unwrap_or_default()).into_owned()
}

fn be32(bytes: &[u8]) -> u32 {
    ByteOrder::Big.u32(bytes)
}

pub(super) fn read(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
) -> Result<Metadata, Error> {
    let mut budget = options.max_metadata_bytes;
    let end = input.seek(SeekFrom::End(0))?;
    let header = blocks::bytes(input, 0..26, &mut budget)?;
    let mut output = blocks::file("XCF", "XCF", "image/x-xcf");
    let version = text(&header[9..14]);
    let number = version
        .strip_prefix('v')
        .and_then(|value| value.parse::<u32>().ok());
    let printed = number.map_or_else(|| "0".to_owned(), |number| number.to_string());
    tag(&mut output, "XCFVersion", version, Some(&printed));
    tag(&mut output, "ImageWidth", be32(&header[14..]), None);
    tag(&mut output, "ImageHeight", be32(&header[18..]), None);
    let color = be32(&header[22..]);
    tag(
        &mut output,
        "ColorMode",
        color,
        ["RGB Color", "Grayscale", "Indexed Color"]
            .get(color as usize)
            .copied(),
    );
    let mut at = if number.is_some_and(|number| number >= 4) {
        30
    } else {
        26
    };
    while end - at.min(end) >= 8 {
        let header = blocks::bytes(input, at..at + 8, &mut budget)?;
        let id = be32(&header);
        let len = u64::from(be32(&header[4..]));
        let start = at + 8;
        if id == 0 || len > end - start {
            break;
        }
        at = start + len;
        if !matches!(id, 17 | 19..=22) {
            continue;
        }
        let data = blocks::bytes(input, start..at, &mut budget)?;
        match (id, data.as_slice()) {
            (17, [method, ..]) => tag(
                &mut output,
                "Compression",
                u32::from(*method),
                ["None", "RLE Encoding", "Zlib", "Fractal"]
                    .get(usize::from(*method))
                    .copied(),
            ),
            (19, data) if data.len() >= 8 => {
                for (name, bytes) in [("XResolution", data), ("YResolution", &data[4..])] {
                    tag(
                        &mut output,
                        name,
                        Value::Float(f64::from(f32::from_bits(be32(bytes)))),
                        None,
                    );
                }
            }
            (20, data) if data.len() >= 4 => tag(&mut output, "Tattoo", be32(data), None),
            (21, data) => parasites(data, start, &mut output, options),
            (22, data) if data.len() >= 4 => {
                let units = be32(data);
                tag(
                    &mut output,
                    "Units",
                    units,
                    ["", "Inches", "mm", "Points", "Picas"]
                        .get(units as usize)
                        .copied()
                        .filter(|label| !label.is_empty()),
                );
            }
            _ => {}
        }
    }
    Ok(output)
}

fn sized(data: &[u8]) -> Option<(&[u8], &[u8])> {
    let len = be32(data.get(..4)?) as usize;
    data[4..].split_at_checked(len)
}

fn parasites(mut data: &[u8], start: u64, output: &mut Metadata, options: &ReadOptions) {
    let end = start + data.len() as u64;
    while let Some((name, fields)) = sized(data) {
        let Some((body, remaining)) = fields.get(4..).and_then(sized) else {
            break;
        };
        let offset = end - (body.len() + remaining.len()) as u64;
        data = remaining;
        match text(name).as_str() {
            "gimp-comment" => tag(output, "Comment", text(body), None),
            "icc-profile-name" => tag(output, "ICCProfileName", text(body), None),
            "exif-data" | "jpeg-exif-data" => {
                if let Some(bytes) = body.get(6..) {
                    Family::Exif.extract(bytes, offset + 6, output, options);
                }
            }
            "iptc-data" => {
                for message in iptc::extract(body, output, options.unknown_tags) {
                    output.diagnostics.push(Diagnostic {
                        location: None,
                        offset,
                        message,
                    });
                }
            }
            "icc-profile" => Family::Icc.extract(body, offset, output, options),
            "gimp-metadata" => {
                if let Some(bytes) = body.get(10..) {
                    Family::Xmp.extract(bytes, offset + 10, output, options);
                }
            }
            "gimp-image-metadata" => {
                let warnings = xmp::extract_xml(body, output);
                output
                    .diagnostics
                    .extend(warnings.into_iter().map(|message| Diagnostic {
                        location: None,
                        offset,
                        message,
                    }));
            }
            name if options.unknown_tags && !name.is_empty() => {
                tag(output, name, Value::Bytes(body.to_vec()), None);
            }
            _ => {}
        }
    }
}
