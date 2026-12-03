//! QuickTime Image Files: `idsc` sample description, `iicc` profile and `idat` image atoms.

use std::io::{Read, Seek, SeekFrom};

use super::blocks::{self, Family};
use crate::{ByteOrder, Diagnostic, Error, Group, Metadata, ReadOptions, Tag, Value};

const VENDORS: &[(&[u8], &str)] = &[
    (b"appl", "Apple"),
    (b"fe20", "Olympus (fe20)"),
    (b"FFMP", "FFmpeg"),
    (b"GIC ", "General Imaging Co."),
    (b"kdak", "Kodak"),
    (b"KMPI", "Konica-Minolta"),
    (b"leic", "Leica"),
    (b"mino", "Minolta"),
    (b"niko", "Nikon"),
    (b"NIKO", "Nikon"),
    (b"olym", "Olympus"),
    (b"pana", "Panasonic"),
    (b"pent", "Pentax"),
    (b"pr01", "Olympus (pr01)"),
    (b"sany", "Sanyo"),
    (b"SMI ", "Sorenson Media Inc."),
    (b"ZORA", "Zoran Corporation"),
    (b"AR.D", "Parrot AR.Drone"),
    (b" KD ", "Kodak"),
];

pub(super) fn detect(head: &[u8]) -> bool {
    matches!(head.get(4..8), Some(b"idsc" | b"idat" | b"iicc"))
}

fn tag(output: &mut Metadata, name: &str, value: impl Into<Value>, display: Option<String>) {
    let mut tag = Tag::new(Group::QuickTime, name, value.into());
    tag.display = display;
    output.tags.push(tag);
}

/// A fixed-size string up to its first null, as the reference's `string[n]`.
fn string(bytes: &[u8]) -> &[u8] {
    &bytes[..bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len())]
}

pub(super) fn read(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
) -> Result<Metadata, Error> {
    let mut budget = options.max_metadata_bytes;
    let end = input.seek(SeekFrom::End(0))?;
    let mut output = blocks::file("QTIF", "QTIF", "image/x-quicktime");
    let order = ByteOrder::Big;
    let mut at = 0;
    while at + 8 <= end {
        let head = blocks::bytes(input, at..at + 8, &mut budget)?;
        let mut size = u64::from(order.u32(&head));
        let mut start = at + 8;
        if size == 1 {
            let large = blocks::bytes(input, start..start + 8, &mut budget)?;
            size = order.u64(&large);
            start += 8;
        } else if size == 0 {
            size = end - at;
        }
        let Some(stop) = at
            .checked_add(size)
            .filter(|&stop| stop >= start && stop <= end)
        else {
            output.diagnostics.push(Diagnostic {
                offset: at,
                message: "Truncated QuickTime atom".into(),
            });
            break;
        };
        match &head[4..] {
            b"idsc" => description(
                &blocks::bytes(input, start..stop, &mut budget)?,
                &mut output,
            ),
            b"iicc" => {
                let profile = blocks::bytes(input, start..stop, &mut budget)?;
                Family::Icc.extract(&profile, start, &mut output, options);
            }
            b"idat" => {
                let data = blocks::bytes(input, start..stop, &mut budget)?;
                tag(&mut output, "ImageData", Value::Bytes(data), None);
            }
            _ => {}
        }
        at = stop;
    }
    Ok(output)
}

// shortcut: child atoms after the 86-byte description (colr, pasp, gama, fiel)
// are not read, add them when a QTIF fixture carries them
fn description(data: &[u8], output: &mut Metadata) {
    if data.len() < 86 {
        return;
    }
    let order = ByteOrder::Big;
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    tag(output, "CompressorID", text(string(&data[4..8])), None);
    let vendor = string(&data[20..24]);
    if !vendor.is_empty() {
        let label = VENDORS
            .iter()
            .find_map(|(id, name)| (*id == vendor).then_some(*name));
        tag(output, "VendorID", text(vendor), label.map(str::to_owned));
    }
    tag(
        output,
        "SourceImageWidth",
        u32::from(order.u16(&data[32..])),
        None,
    );
    tag(
        output,
        "SourceImageHeight",
        u32::from(order.u16(&data[34..])),
        None,
    );
    for (name, at) in [("XResolution", 36), ("YResolution", 40)] {
        let value = f64::from(order.u32(&data[at..])) / 65536.0;
        let value = if value.fract() == 0.0 {
            Value::Unsigned(value as u64)
        } else {
            Value::Float(value)
        };
        tag(output, name, value, None);
    }
    // sometimes a Pascal string and sometimes a C string
    let mut name = string(&data[50..82]);
    if let Some(&count) = name.first()
        && count < 0x20
        && usize::from(count) < name.len()
    {
        name = &name[1..=usize::from(count)];
    }
    if !name.is_empty() {
        tag(output, "CompressorName", text(name), None);
    }
    tag(output, "BitDepth", u32::from(order.u16(&data[82..])), None);
}
