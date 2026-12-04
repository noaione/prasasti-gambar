//! The fixed big-endian header of a Contax N Digital RAW file.

use std::io::{Read, Seek};

use super::blocks;
use crate::{Error, Group, Metadata, ReadOptions, Tag, Value, number, xmp};

pub(super) fn detect(head: &[u8]) -> bool {
    head.get(25..32) == Some(b"ARECOYK")
}

pub(super) fn read(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
) -> Result<Metadata, Error> {
    let mut budget = options.max_metadata_bytes;
    let header = blocks::bytes(input, 0..156, &mut budget)?;
    let mut output = blocks::file("RAW", "RAW", "image/x-raw");
    let number = |at| u32::from_be_bytes(header[at..at + 4].try_into().expect("four bytes"));
    let mut add = |name, value, display| {
        let mut tag = Tag::new(Group::MakerNotes, name, value);
        tag.location = Some("KyoceraRaw".into());
        tag.display = display;
        output.tags.push(tag);
    };
    let string = |start, end, reverse| {
        let mut bytes = header[start..end]
            .split(|byte| *byte == 0)
            .next()
            .unwrap_or_default()
            .to_vec();
        if reverse {
            bytes.reverse();
        }
        String::from_utf8_lossy(&bytes).into_owned().into()
    };
    for (name, start, end) in [
        ("FirmwareVersion", 1, 11),
        ("Model", 12, 24),
        ("Make", 25, 32),
        ("DateTimeOriginal", 33, 53),
    ] {
        add(name, string(start, end, true), None);
    }
    let iso = number(0x34);
    let sensitivity = [25, 32, 40, 50, 64, 80, 100, 125, 160, 200, 250, 320, 400];
    let display_iso = iso
        .checked_sub(7)
        .and_then(|index| sensitivity.get(index as usize));
    add(
        "ISO",
        iso.into(),
        Some(display_iso.map_or_else(|| format!("Unknown ({iso})"), ToString::to_string)),
    );
    let seconds = 2.0_f64.powf(f64::from(number(0x38)) / 8.0) / 16000.0;
    if seconds.is_finite() {
        add(
            "ExposureTime",
            Value::Float(seconds),
            Some(xmp::print_exposure_time(seconds)),
        );
    }
    let levels = [0x3c, 0x40, 0x44, 0x48].map(|at| number(at).to_string());
    add("WB_RGGBLevels", levels.join(" ").into(), None);
    for (name, at) in [("FNumber", 0x58), ("MaxAperture", 0x68)] {
        let value = 2.0_f64.powf(f64::from(number(at)) / 16.0);
        if value.is_finite() {
            add(name, Value::Float(value), Some(number::general(value, 2)));
        }
    }
    let focal = number(0x70);
    add("FocalLength", focal.into(), Some(format!("{focal} mm")));
    add("Lens", string(124, 156, false), None);
    Ok(output)
}
