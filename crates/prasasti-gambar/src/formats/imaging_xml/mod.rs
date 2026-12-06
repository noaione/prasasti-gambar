//! XML envelopes used by microscopy images and Nikon adjustment sidecars.

mod names;

use std::io::{Read, Seek, SeekFrom};
use std::sync::LazyLock;

use regex::Regex;

use super::blocks;
use crate::{
    ByteOrder, Diagnostic, Error, Group, Metadata, ReadOptions, Tag, Value, photoshop, xmp,
};

#[derive(Clone, Copy)]
pub(crate) enum Format {
    Czi,
    Lif,
    Nka,
}

pub(super) fn detect(head: &[u8]) -> Option<Format> {
    if head.starts_with(b"ZISRAWFILE\0\0\0\0\0\0") {
        Some(Format::Czi)
    } else if head.starts_with(b"NIKONADJ") {
        Some(Format::Nka)
    } else if head.starts_with(b"\x70\0\0\0")
        && head.get(8) == Some(&b'*')
        && head.get(13..15) == Some(b"<\0")
    {
        Some(Format::Lif)
    } else {
        None
    }
}

type Rules = Vec<(Regex, &'static str, bool)>;

fn compile(source: &[(&'static str, &'static str, bool)]) -> Rules {
    source
        .iter()
        .map(|&(pattern, replacement, all)| {
            (
                Regex::new(pattern).expect("imaging tag name substitution"),
                replacement,
                all,
            )
        })
        .collect()
}

fn shorten(mut value: String, rules: &Rules) -> String {
    for (pattern, replacement, all) in rules {
        let replaced = if *all {
            pattern.replace_all(&value, *replacement)
        } else {
            pattern.replace(&value, *replacement)
        };
        if let std::borrow::Cow::Owned(replaced) = replaced {
            value = replaced;
        }
    }
    value
}

pub(super) fn read(
    format: Format,
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
) -> Result<Metadata, Error> {
    static CZI_RULES: LazyLock<Rules> = LazyLock::new(|| compile(names::CZI));
    static LIF_RULES: LazyLock<Rules> = LazyLock::new(|| compile(names::LIF));
    let mut budget = options.max_metadata_bytes;
    let order = ByteOrder::Little;
    let end = input.seek(SeekFrom::End(0))?;

    let (mut output, xml, offset) = match format {
        Format::Nka => {
            let header = blocks::bytes(input, 0..53, &mut budget)?;
            let length = u64::from(order.u32(&header[49..]));
            let xml = blocks::bytes(input, 53..53 + length, &mut budget)?;
            (
                blocks::file("NKA", "NKA", "application/x-nikon-nxstudio"),
                xml,
                53,
            )
        }
        Format::Lif => {
            let header = blocks::bytes(input, 0..13, &mut budget)?;
            let size = u64::from(order.u32(&header[4..]));
            let length = u64::from(order.u32(&header[9..])) * 2;
            if length > size {
                return Err(Error::InvalidContainer("corrupted LIF XML block"));
            }
            if size > 100_000_000 {
                return Err(Error::LimitExceeded("LIF XML block"));
            }
            let raw = blocks::bytes(input, 13..13 + length, &mut budget)?;
            let units = raw
                .as_chunks::<2>()
                .0
                .iter()
                .copied()
                .map(u16::from_le_bytes)
                .collect::<Vec<_>>();
            let xml = String::from_utf16_lossy(&units).into_bytes();
            (blocks::file("LIF", "LIF", "image/x-lif"), xml, 13)
        }
        Format::Czi => {
            let header = blocks::bytes(input, 0..100, &mut budget)?;
            let mut output = blocks::file("CZI", "CZI", "image/x-zeiss-czi");
            let major = order.u32(&header[32..]);
            let minor = order.u32(&header[36..]);
            let mut version = Tag::new(
                Group::File,
                "ZISRAWVersion",
                format!("{major} {minor}").into(),
            );
            version.display = Some(format!("{major}.{minor}"));
            output.tags.push(version);
            for (name, start) in [("PrimaryFileGUID", 48), ("FileGUID", 64)] {
                output.tags.push(Tag::new(
                    Group::File,
                    name,
                    photoshop::hex(&header[start..start + 16]).into(),
                ));
            }
            let position =
                u64::from_le_bytes(header[92..100].try_into().expect("CZI metadata offset"));
            if position == 0 {
                return Ok(output);
            }
            if end.saturating_sub(position) < 288 {
                output.diagnostics.push(Diagnostic {
                    offset: position,
                    message: "Error reading metadata header".into(),
                    location: None,
                });
                return Ok(output);
            }
            let offset = position + 288;
            let section = blocks::bytes(input, position..offset, &mut budget)?;
            if !section.starts_with(b"ZISRAWMETADATA\0\0") {
                output.diagnostics.push(Diagnostic {
                    offset: position,
                    message: "Invalid metadata header".into(),
                    location: None,
                });
                return Ok(output);
            }
            let length = u64::from(order.u32(&section[32..]));
            if length >= 200_000_000 {
                return Err(Error::LimitExceeded("CZI XML block"));
            }
            let xml = blocks::bytes(
                input,
                offset..offset + length.min(end - offset),
                &mut budget,
            )?;
            (output, xml, offset)
        }
    };
    let first = output.tags.len();
    let messages = match format {
        Format::Nka => xmp::extract_xml(&xml, &mut output),
        Format::Lif => xmp::extract_named_xml(
            &xml,
            &mut output,
            &[
                "LMSDataContainerHeader",
                "Element",
                "Children",
                "Data",
                "Image",
                "Attachment",
            ],
            |name| shorten(name, &LIF_RULES),
        ),
        Format::Czi => xmp::extract_named_xml(
            &xml,
            &mut output,
            &["ImageDocument", "Metadata", "Information"],
            |name| shorten(name, &CZI_RULES),
        ),
    };
    match format {
        Format::Czi => output
            .tags
            .insert(first, Tag::new(Group::Xml, "XML", Value::Bytes(xml))),
        Format::Lif => {
            for tag in &mut output.tags[first..] {
                if tag.name() != "TimeStampList" {
                    continue;
                }
                let Value::Text(data) = &tag.raw else {
                    continue;
                };
                let values: Vec<Value> = data
                    .split_whitespace()
                    .map(|hex| {
                        let shown = u64::from_str_radix(hex, 16).ok().map_or_else(
                            || "0000:00:00 00:00:00".into(),
                            |ticks| {
                                crate::number::unix_time(ticks as f64 * 1e-7 - 11_644_473_600.0)
                            },
                        );
                        shown.into()
                    })
                    .collect();
                tag.list = true;
                tag.raw = Value::List(values);
            }
        }
        Format::Nka => {}
    }
    output
        .diagnostics
        .extend(messages.into_iter().map(|message| Diagnostic {
            offset,
            message,
            location: None,
        }));
    Ok(output)
}
