//! Minolta MRW: a list of segments in front of the raw data. `TTW` holds a
//! TIFF with the EXIF, and `PRD`, `WBG` and `RIF` raw image settings
//! (`MinoltaRaw::ProcessMRW`).

use std::io::{self, Cursor, Read, Seek, Write};

use super::{blocks, tiff};
use crate::makernotes::{self, Parent};
use crate::{
    ByteOrder, Diagnostic, Edit, EditOutcome, Error, Group, Metadata, ReadOptions, Value,
    WriteOptions, WriteReport,
};

pub(crate) fn detect(head: &[u8]) -> bool {
    head.starts_with(b"\0MRM")
}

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
                // TTW uses offsets relative to the segment.
                match tiff::read(&mut Cursor::new(data), options, None) {
                    Ok(tiff) => {
                        output.tags.extend(tiff.tags.into_iter().filter(|tag| {
                            tag.group != Group::Composite
                                && !(tag.group == Group::File
                                    && matches!(
                                        tag.name(),
                                        "FileType"
                                            | "FileTypeExtension"
                                            | "MIMEType"
                                            | "CurrentIPTCDigest"
                                    ))
                        }));
                        output.diagnostics.extend(tiff.diagnostics);
                    }
                    Err(error) => output.diagnostics.push(Diagnostic {
                        location: None,
                        offset: position,
                        message: error.to_string(),
                    }),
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

pub(crate) fn rewrite(
    input: &mut (impl Read + Seek),
    output: &mut impl Write,
    edits: &[Edit],
    options: &WriteOptions,
) -> Result<WriteReport, Error> {
    let mut budget = ReadOptions::default().max_metadata_bytes;
    let header = blocks::bytes(input, 0..8, &mut budget)?;
    let end = 8 + u64::from(ByteOrder::Big.u32(&header[4..]));
    let mut report = WriteReport {
        outcomes: vec![EditOutcome::Absent; edits.len()],
        warnings: Vec::new(),
    };
    let mut segments = Vec::new();
    let mut position = 8;
    let mut has_tiff = false;
    while position < end {
        let head = blocks::bytes(input, position..position + 8, &mut budget)?;
        let kind = &head[..4];
        position += 8;
        let next = position + u64::from(ByteOrder::Big.u32(&head[4..]));
        if next > end {
            return Err(Error::InvalidContainer(
                "MRW segment exceeds the metadata area",
            ));
        }
        let original = blocks::bytes(input, position..next, &mut budget)?;
        if kind == b"\0TTW" {
            has_tiff = true;
            let mut encoded = Vec::new();
            let result = tiff::rewrite_ttw(&original, &mut encoded, edits, options)?;
            let changed = result.changed();
            for (outcome, edit) in report.outcomes.iter_mut().zip(result.outcomes) {
                if edit == EditOutcome::Applied {
                    *outcome = edit;
                }
            }
            report.warnings.extend(result.warnings);
            if changed {
                encoded.resize(encoded.len().next_multiple_of(4), 0);
                let size = u32::try_from(encoded.len())
                    .map_err(|_| Error::LimitExceeded("MRW segment size"))?;
                segments.extend_from_slice(kind);
                segments.extend_from_slice(&size.to_be_bytes());
                segments.extend_from_slice(&encoded);
                position = next;
                continue;
            }
        }
        segments.extend_from_slice(&head);
        segments.extend_from_slice(&original);
        position = next;
    }
    if !has_tiff && !edits.is_empty() {
        return Err(Error::UnsafeRewrite("MRW has no TTW segment"));
    }
    let size =
        u32::try_from(segments.len()).map_err(|_| Error::LimitExceeded("MRW metadata size"))?;
    output.write_all(&header[..4])?;
    output.write_all(&size.to_be_bytes())?;
    output.write_all(&segments)?;
    io::copy(input, output)?;
    Ok(report)
}
