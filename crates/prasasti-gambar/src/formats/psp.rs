//! Paint Shop Pro image and creator blocks.

use std::io::{Read, Seek, SeekFrom};

use super::blocks;
use crate::{ByteOrder, Diagnostic, Error, Group, Metadata, ReadOptions, Tag, Value, exif};

const SIGNATURE: &[u8] = b"Paint Shop Pro Image File\n\x1a\0\0\0\0\0";
const ALIASES: &[&str] = &["PSPFRAME", "PSPIMAGE", "PSPSHAPE", "PSPTUBE", "TUB"];

pub(super) fn detect(head: &[u8]) -> bool {
    head.starts_with(SIGNATURE)
}

fn tag(output: &mut Metadata, name: &str, value: impl Into<Value>, display: Option<&str>) {
    let mut tag = Tag::new(Group::Psp, name, value.into());
    tag.display = display.map(str::to_owned);
    output.tags.push(tag);
}

fn warn(output: &mut Metadata, offset: u64, message: impl Into<String>) {
    output.diagnostics.push(Diagnostic {
        offset,
        message: message.into(),
    });
}

pub(super) fn read(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
    extension: Option<&str>,
) -> Result<Metadata, Error> {
    let end = input.seek(SeekFrom::End(0))?;
    let mut budget = options.max_metadata_bytes;
    let version = blocks::bytes(input, 32..36, &mut budget)?;
    let kind = extension
        .and_then(|extension| {
            ALIASES
                .iter()
                .copied()
                .find(|alias| extension.eq_ignore_ascii_case(alias))
        })
        .unwrap_or("PSP");
    let mut output = blocks::file(kind, kind, "image/x-paintshoppro");
    let order = ByteOrder::Little;
    let (major, minor) = (order.u16(&version), order.u16(&version[2..]));
    tag(
        &mut output,
        "FileVersion",
        format!("{major} {minor}"),
        Some(&format!("{major}.{minor}")),
    );
    let width = if major <= 3 { 14 } else { 10 };
    let mut at = 36;
    while end.saturating_sub(at) >= width {
        let header = blocks::bytes(input, at..at + width, &mut budget)?;
        if !header.starts_with(b"~BK\0") {
            warn(
                &mut output,
                at,
                "Lost synchronization while reading main PSP blocks",
            );
            break;
        }
        let id = order.u16(&header[4..]);
        let size = u64::from(order.u32(&header[width as usize - 4..]));
        let start = at + width;
        let stop = start + size;
        if stop > end {
            warn(
                &mut output,
                at,
                format!("Truncated main block ID={id} len={size}"),
            );
            break;
        }
        at = stop;
        if !matches!(id, 0 | 1 | 10) {
            continue;
        }
        let bytes = blocks::bytes(input, start..stop, &mut budget)?;
        if id == 0 {
            let head = if major <= 3 {
                &bytes[..]
            } else {
                bytes.get(4..).unwrap_or_default()
            };
            if head.len() >= 27 {
                image_info(head, &mut output);
            }
        } else {
            subblocks(&bytes, start, id == 1, &mut output, options);
        }
    }
    Ok(output)
}

fn image_info(head: &[u8], output: &mut Metadata) {
    let order = ByteOrder::Little;
    tag(output, "ImageWidth", order.u32(head), None);
    tag(output, "ImageHeight", order.u32(&head[4..]), None);
    tag(
        output,
        "ImageResolution",
        Value::Float(f64::from_le_bytes(
            head[8..16].try_into().expect("PSP resolution"),
        )),
        None,
    );
    let unit = usize::from(head[16]);
    tag(
        output,
        "ResolutionUnit",
        unit as u32,
        ["None", "inches", "cm"].get(unit).copied(),
    );
    let compression = usize::from(order.u16(&head[17..]));
    tag(
        output,
        "Compression",
        compression as u32,
        ["None", "RLE", "LZ77", "JPEG"].get(compression).copied(),
    );
    tag(
        output,
        "BitsPerSample",
        u32::from(order.u16(&head[19..])),
        None,
    );
    tag(output, "Planes", u32::from(order.u16(&head[21..])), None);
    tag(output, "NumColors", order.u32(&head[23..]), None);
}

fn subblocks(
    mut bytes: &[u8],
    base: u64,
    creator: bool,
    output: &mut Metadata,
    options: &ReadOptions,
) {
    let order = ByteOrder::Little;
    let end = base + bytes.len() as u64;
    while bytes.len() > 10 {
        let at = end - bytes.len() as u64;
        if !bytes.starts_with(b"~FL\0") {
            warn(output, at, "Lost synchronization while reading sub blocks");
            break;
        }
        let id = order.u16(&bytes[4..]);
        let length = order.u32(&bytes[6..]);
        let Some((body, rest)) = bytes[10..].split_at_checked(length as usize) else {
            warn(
                output,
                at,
                format!("Truncated sub block ID={id} len={length}"),
            );
            break;
        };
        bytes = rest;
        if !creator {
            if id == 3
                && let Some(data) = body.strip_prefix(b"Exif\0\0")
                && let Err(error) = exif::extract_psp(data, at + 16, output, options)
            {
                warn(output, at, error.to_string());
            }
            continue;
        }
        let names = [
            "Title",
            "CreateDate",
            "ModifyDate",
            "Artist",
            "Copyright",
            "Description",
            "CreatorAppID",
            "CreatorAppVersion",
        ];
        let Some(&name) = names.get(usize::from(id)) else {
            continue;
        };
        match id {
            1 | 2 if body.len() >= 4 => tag(output, name, date(order.u32(body)), None),
            6 if body.len() >= 4 => {
                let value = order.u32(body);
                tag(
                    output,
                    name,
                    value,
                    ["Unknown", "Paint Shop Pro"].get(value as usize).copied(),
                );
            }
            7 if body.len() >= 4 => {
                let version = body[..4]
                    .iter()
                    .rev()
                    .map(u8::to_string)
                    .collect::<Vec<_>>();
                tag(output, name, version.join(" "), Some(&version.join(".")));
            }
            0 | 3 | 4 | 5 => {
                let stop = body
                    .iter()
                    .position(|&byte| byte == 0)
                    .unwrap_or(body.len());
                tag(
                    output,
                    name,
                    body[..stop]
                        .iter()
                        .copied()
                        .map(char::from)
                        .collect::<String>(),
                    None,
                );
            }
            _ => {}
        }
    }
}

fn date(seconds: u32) -> String {
    let (mut year, mut day) = (1970, seconds / 86400);
    let leap = |year: u32| {
        year.is_multiple_of(400) || (year.is_multiple_of(4) && !year.is_multiple_of(100))
    };
    while day >= 365 + u32::from(leap(year)) {
        day -= 365 + u32::from(leap(year));
        year += 1;
    }
    let span = [
        31,
        28 + u32::from(leap(year)),
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let mut month = 0;
    while day >= span[month] {
        day -= span[month];
        month += 1;
    }
    let hour = seconds / 3600 % 24;
    let minute = seconds / 60 % 60;
    let second = seconds % 60;
    format!(
        "{year:04}:{:02}:{:02} {hour:02}:{minute:02}:{second:02}+00:00",
        month + 1,
        day + 1
    )
}
