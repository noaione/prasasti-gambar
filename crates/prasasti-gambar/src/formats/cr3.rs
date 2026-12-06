//! Canon CR3: an ISO BMFF file whose `moov` box holds Canon's `uuid` box
//! with the EXIF and maker notes as TIFF blocks (`CMT1` to `CMT4`), and an
//! XMP `uuid` box at the top level.
//! shortcut: the movie header, the tracks and their timed metadata, the
//! PRVW preview and `mdat` are not read; they need the QuickTime movie
//! support of milestone 4

use std::io::{Read, Seek, SeekFrom};

use super::{blocks, boxes, heif};
use crate::makernotes::{self, Parent};
use crate::{ByteOrder, Diagnostic, Error, Group, Metadata, ReadOptions, Tag, Value, exif, xmp};

const CANON: [u8; 16] = [
    0x85, 0xc0, 0xb6, 0x87, 0x82, 0x0f, 0x11, 0xe0, 0x81, 0x11, 0xf4, 0xce, 0x46, 0x2b, 0x6a, 0x48,
];
const XMP: [u8; 16] = [
    0xbe, 0x7a, 0xcf, 0xcb, 0x97, 0xa9, 0x42, 0xe8, 0x9c, 0x71, 0x99, 0x94, 0x91, 0xe3, 0xaf, 0xac,
];

pub(super) fn detect(head: &[u8]) -> bool {
    head.get(4..12) == Some(b"ftypcrx ")
}

pub(super) fn read(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
) -> Result<Metadata, Error> {
    let mut budget = options.max_metadata_bytes;
    let end = input.seek(SeekFrom::End(0))?;
    let mut output = blocks::file("CR3", "CR3", "image/x-canon-cr3");
    let top = boxes::scan(input, 0..end)?;
    for found in &top {
        match &found.id {
            b"ftyp" => {
                let data = blocks::bytes(input, found.data.clone(), &mut budget)?;
                let mut brand = Tag::new(
                    Group::QuickTime,
                    "MajorBrand",
                    String::from_utf8_lossy(data.get(..4).unwrap_or_default())
                        .into_owned()
                        .into(),
                );
                brand.display = Some("Canon Raw (.CRX)".into());
                output.tags.push(brand);
                heif::brands(&mut output, &data);
            }
            b"moov" => {
                for child in boxes::scan(input, found.data.clone())? {
                    if &child.id == b"uuid" && uuid(input, &child, &mut budget)? == CANON {
                        let span = child.data.start + 16..child.data.end;
                        canon(input, span, &mut budget, &mut output, options)?;
                    }
                }
            }
            b"uuid" if uuid(input, found, &mut budget)? == XMP => {
                let data =
                    blocks::bytes(input, found.data.start + 16..found.data.end, &mut budget)?;
                let warnings = xmp::extract(&data, &mut output);
                output
                    .diagnostics
                    .extend(warnings.into_iter().map(|message| Diagnostic {
                        location: None,
                        offset: found.span.start,
                        message,
                    }));
            }
            _ => {}
        }
    }
    Ok(output)
}

fn uuid(
    input: &mut (impl Read + Seek),
    found: &boxes::BoxHeader,
    budget: &mut u64,
) -> Result<[u8; 16], Error> {
    let start = found.data.start;
    let bytes = blocks::bytes(input, start..(start + 16).min(found.data.end), budget)?;
    Ok(bytes.try_into().unwrap_or_default())
}

/// The boxes of Canon's `uuid` box (`Canon::uuid`).
fn canon(
    input: &mut (impl Read + Seek),
    span: std::ops::Range<u64>,
    budget: &mut u64,
    output: &mut Metadata,
    options: &ReadOptions,
) -> Result<(), Error> {
    for child in boxes::scan(input, span)? {
        let root = match &child.id {
            b"CMT1" => Group::Ifd0,
            b"CMT2" => Group::ExifIfd,
            b"CMT4" => Group::Gps,
            b"CMT3" | b"CNCV" | b"THMB" => Group::MakerNotes,
            _ => continue,
        };
        let data = blocks::bytes(input, child.data.clone(), budget)?;
        let mut canon_tag = |name: &str, value: Value| {
            let mut tag = Tag::new(Group::MakerNotes, name, value);
            tag.location = Some("Canon".into());
            output.tags.push(tag);
        };
        match &child.id {
            b"CNCV" => canon_tag(
                "CompressorVersion",
                String::from_utf8_lossy(&data).into_owned().into(),
            ),
            // a 16-byte header before the JPEG
            b"THMB" => canon_tag(
                "ThumbnailImage",
                Value::Bytes(data.get(16..).unwrap_or_default().to_vec()),
            ),
            b"CMT3" => maker_note(&data, output, options),
            _ => {
                // the reference gives these TIFF blocks no base
                if let Err(error) = exif::extract_as(&data, root, 0, output, options) {
                    output.diagnostics.push(Diagnostic {
                        location: None,
                        offset: child.span.start,
                        message: error.to_string(),
                    });
                }
            }
        }
    }
    Ok(())
}

/// CMT3: a TIFF header in front of Canon's maker-note IFD, whose offsets
/// count from the header (`ProcessCMT3`).
fn maker_note(data: &[u8], output: &mut Metadata, options: &ReadOptions) {
    let order = match data.get(..2) {
        Some(b"II") => ByteOrder::Little,
        Some(b"MM") => ByteOrder::Big,
        _ => return,
    };
    let text = |name: &str| {
        output
            .tags
            .iter()
            .find(|tag| tag.group == Group::Ifd0 && tag.name() == name)
            .map(|tag| tag.value().to_string())
            .unwrap_or_default()
    };
    let parent = Parent {
        make: text("Make"),
        model: text("Model"),
        block: Some(crate::makernotes::TiffBytes::Whole(data)),
        tiff_type: "",
        software: String::new(),
        exif_order: order,
    };
    let Some(note) = data.get(8..) else {
        return;
    };
    makernotes::extract(note, 8, 0, order, &parent, output, options);
}
