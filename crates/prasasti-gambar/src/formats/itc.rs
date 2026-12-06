//! iTunes Cover Flow headers and embedded artwork.

use std::io::{Read, Seek, SeekFrom};

use super::{blocks, boxes};
use crate::{Diagnostic, Error, Group, Metadata, ReadOptions, Tag, Value, photoshop};

pub(super) fn detect(data: &[u8]) -> bool {
    data.get(4..8) == Some(b"itch") && (0x1c..0x10000).contains(&boxes::u32be(data))
}

pub(super) fn read(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
) -> Result<Metadata, Error> {
    let mut output = blocks::file("ITC", "ITC", "application/itunes");
    let end = input.seek(SeekFrom::End(0))?;
    let mut budget = options.max_metadata_bytes;
    for item in boxes::scan(input, 0..end)? {
        let start = item.data.start;
        let size = item.data.end - start;
        match &item.id {
            b"itch" if size >= 20 => {
                let data = blocks::bytes(input, start + 16..start + 20, &mut budget)?;
                let kind = String::from_utf8_lossy(&data);
                tag(
                    &mut output,
                    "DataType",
                    kind.as_ref(),
                    (data == b"artw").then_some("Artwork"),
                );
            }
            b"item" if size > 4 => {
                let length = blocks::bytes(input, start..start + 4, &mut budget)?;
                let length = u64::from(boxes::u32be(&length));
                if !(0xd0..=size + 8).contains(&length) {
                    warning(&mut output, start, "ITC file format error");
                    break;
                }
                let artwork = item.span.start + length;
                let header = blocks::bytes(input, start + 4..artwork, &mut budget)?;
                let data = header
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .position(|word| *word == [0; 4])
                    .and_then(|index| header.get((index + 1) * 4..))
                    .filter(|data| data.get(0xb0..0xb4) == Some(b"data"));
                let Some(data) = data else {
                    warning(
                        &mut output,
                        start,
                        "Parsing error. Please submit this ITC file for testing",
                    );
                    warning(&mut output, start, "ITC file format error");
                    break;
                };
                tag(
                    &mut output,
                    "LibraryID",
                    photoshop::hex(&data[..8]).to_ascii_uppercase(),
                    None,
                );
                tag(
                    &mut output,
                    "TrackID",
                    photoshop::hex(&data[8..16]).to_ascii_uppercase(),
                    None,
                );
                let location = &data[16..20];
                tag(
                    &mut output,
                    "DataLocation",
                    String::from_utf8_lossy(location).as_ref(),
                    match location {
                        b"down" => Some("Downloaded Separately"),
                        b"locl" => Some("Local Music File"),
                        _ => None,
                    },
                );
                let code = &data[20..24];
                let image_type = String::from_utf8_lossy(code);
                tag(
                    &mut output,
                    "ImageType",
                    match code {
                        b"PNGf" => "PNG",
                        b"\0\0\0\x0d" => "JPEG",
                        _ => image_type.as_ref(),
                    },
                    None,
                );
                tag(&mut output, "ImageWidth", boxes::u32be(&data[28..]), None);
                tag(&mut output, "ImageHeight", boxes::u32be(&data[32..]), None);
                if artwork < item.data.end {
                    let data = blocks::bytes(input, artwork..item.data.end, &mut budget)?;
                    tag(&mut output, "ImageData", Value::Bytes(data), None);
                }
            }
            _ => {}
        }
    }
    Ok(output)
}

fn tag(output: &mut Metadata, name: &str, value: impl Into<Value>, display: Option<&str>) {
    let mut tag = Tag::new(Group::Itc, name, value.into());
    tag.display = display.map(str::to_owned);
    output.tags.push(tag);
}

fn warning(output: &mut Metadata, offset: u64, message: &str) {
    output.diagnostics.push(Diagnostic {
        offset,
        message: message.into(),
        location: None,
    });
}
