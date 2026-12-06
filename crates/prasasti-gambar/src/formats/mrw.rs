//! Minolta MRW: a list of segments in front of the raw data. `TTW` holds a
//! TIFF with the EXIF, and `PRD`, `WBG` and `RIF` raw image settings
//! (`MinoltaRaw::ProcessMRW`).

use std::io::{Read, Seek};

use super::blocks;
use crate::makernotes::{self, Parent};
use crate::{ByteOrder, Diagnostic, Error, Group, Metadata, ReadOptions, Value, exif};

pub(super) fn read(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
) -> Result<Metadata, Error> {
    let mut budget = options.max_metadata_bytes;
    let header = blocks::bytes(input, 0..8, &mut budget)?;
    let end = 8 + u64::from(ByteOrder::Big.u32(&header[4..]));
    let mut output = blocks::file("MRW", "MRW", "image/x-minolta-mrw");
    let mut position = 8;
    while position < end {
        let Ok(head) = blocks::bytes(input, position..position + 8, &mut budget) else {
            break;
        };
        let length = u64::from(ByteOrder::Big.u32(&head[4..]));
        position += 8;
        let segment = &head[..4];
        if matches!(segment, b"\0TTW" | b"\0PRD" | b"\0WBG" | b"\0RIF") {
            let Ok(data) = blocks::bytes(input, position..position + length, &mut budget) else {
                break;
            };
            if segment == b"\0TTW" {
                // the reference gives the TIFF no base, so offsets in it
                // stay relative to the segment
                // shortcut: XMP, IPTC and other blocks in IFD0 are not read;
                // no MRW fixture holds them
                if let Err(error) = exif::extract(&data, 0, &mut output, options) {
                    output.diagnostics.push(Diagnostic {
                        location: None,
                        offset: position,
                        message: error.to_string(),
                    });
                }
            } else {
                let text = |name: &str| {
                    output
                        .tags
                        .iter()
                        .find(|tag| tag.group == Group::Ifd0 && tag.name() == name)
                        .and_then(|tag| match tag.value() {
                            Value::Text(text) => Some(text.clone()),
                            _ => None,
                        })
                        .unwrap_or_default()
                };
                let parent = Parent {
                    make: text("Make"),
                    model: text("Model"),
                    block: None,
                    tiff_type: "",
                    software: String::new(),
                    exif_order: ByteOrder::Big,
                };
                makernotes::minolta_raw(segment, &data, &parent, &mut output, options);
            }
        }
        position += length;
    }
    if position != end {
        output.diagnostics.push(Diagnostic {
            location: None,
            offset: position,
            message: "MRW format error".into(),
        });
    }
    Ok(output)
}
