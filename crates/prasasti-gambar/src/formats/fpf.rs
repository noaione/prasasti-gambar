//! FLIR Public Image Format, with a fixed metadata header before the pixels.

use std::io::{Read, Seek};

use super::blocks;
use crate::{ByteOrder, Error, Group, Metadata, Tag, Value};

pub(super) fn detect(head: &[u8]) -> bool {
    head.starts_with(b"FPF Public Image Format\0")
}

pub(super) fn read(input: &mut (impl Read + Seek), budget: &mut u64) -> Result<Metadata, Error> {
    let header = blocks::bytes(input, 0..892, budget)?;
    let order = if ByteOrder::Little.u32(&header[0x20..]) & 0xffff != 0 {
        ByteOrder::Little
    } else {
        ByteOrder::Big
    };
    let word = |at| order.u32(&header[at..]);
    let mut output = blocks::file("FPF", "FPF", "image/x-flir-fpf");
    let mut add = |name, raw, converted, display| {
        let mut tag = Tag::new(Group::Flir, name, raw);
        tag.converted = converted;
        tag.display = display;
        output.tags.push(tag);
    };
    for (offset, name, wide, labels) in INTEGER_FIELDS {
        let value = if wide {
            word(offset)
        } else {
            u32::from(order.u16(&header[offset..]))
        };
        let display = if labels.is_empty() {
            None
        } else {
            Some(
                labels
                    .get(value as usize)
                    .map_or_else(|| format!("Unknown ({value})"), |label| (*label).to_owned()),
            )
        };
        add(name, value.into(), None, display);
    }
    for (offset, name) in [
        (0x78, "CameraModel"),
        (0x98, "CameraPartNumber"),
        (0xb8, "CameraSerialNumber"),
    ] {
        add(name, text(&header[offset..offset + 32]), None, None);
    }
    let float = |offset| f64::from(f32::from_bits(word(offset)));
    for (offset, name) in [
        (0xd8, "CameraTemperatureRangeMin"),
        (0xdc, "CameraTemperatureRangeMax"),
    ] {
        let raw = float(offset);
        let celsius = raw - 273.15;
        add(
            name,
            raw.into(),
            Some(celsius.into()),
            Some(format!("{celsius:.1} C")),
        );
    }
    for (offset, name) in [
        (0xe0, "LensModel"),
        (0x100, "LensPartNumber"),
        (0x120, "LensSerialNumber"),
        (0x140, "FilterModel"),
        (0x150, "FilterPartNumber"),
        (0x180, "FilterSerialNumber"),
    ] {
        add(name, text(&header[offset..offset + 32]), None, None);
    }
    for (offset, name, print) in [
        (0x1e0, "Emissivity", Print::Fixed),
        (0x1e4, "ObjectDistance", Print::Meters),
        (0x1e8, "ReflectedApparentTemperature", Print::Temperature),
        (0x1ec, "AtmosphericTemperature", Print::Temperature),
        (0x1f0, "RelativeHumidity", Print::Percent),
        (0x1f4, "ComputedAtmosphericTrans", Print::Fixed),
        (0x1f8, "EstimatedAtmosphericTrans", Print::Fixed),
        (0x1fc, "ReferenceTemperature", Print::Temperature),
        (0x200, "IRWindowTemperature", Print::Temperature),
        (0x204, "IRWindowTransmission", Print::Fixed),
    ] {
        let raw = float(offset);
        let (converted, display) = match print {
            Print::Temperature => {
                let celsius = raw - 273.15;
                (Some(celsius.into()), format!("{celsius:.1} C"))
            }
            Print::Fixed => (None, format!("{raw:.2}")),
            Print::Meters => (None, format!("{raw:.2} m")),
            Print::Percent => (None, format!("{:.1} %", raw * 100.0)),
        };
        add(name, raw.into(), converted, Some(display));
    }
    let [year, month, day, hour, minute, second, millis] =
        std::array::from_fn(|index| word(0x248 + index * 4));
    let datetime =
        format!("{year:04}:{month:02}:{day:02} {hour:02}:{minute:02}:{second:02}.{millis:03}");
    add(
        "DateTimeOriginal",
        vec![year, month, day, hour, minute, second, millis].into(),
        Some(datetime.into()),
        None,
    );
    for (offset, name) in [
        (0x2a4, "CameraScaleMin"),
        (0x2a8, "CameraScaleMax"),
        (0x2ac, "CalculatedScaleMin"),
        (0x2b0, "CalculatedScaleMax"),
        (0x2b4, "ActualScaleMin"),
        (0x2b8, "ActualScaleMax"),
    ] {
        let raw = float(offset);
        add(name, raw.into(), None, Some(format!("{raw:.1}")));
    }
    Ok(output)
}

fn text(bytes: &[u8]) -> Value {
    String::from_utf8_lossy(bytes.split(|byte| *byte == 0).next().unwrap_or_default())
        .into_owned()
        .into()
}

enum Print {
    Fixed,
    Meters,
    Percent,
    Temperature,
}

const INTEGER_FIELDS: [(usize, &str, bool, &[&str]); 8] = [
    (0x20, "FPFVersion", true, &[]),
    (0x24, "ImageDataOffset", true, &[]),
    (
        0x28,
        "ImageType",
        false,
        &[
            "Temperature",
            "Temperature Difference",
            "Object Signal",
            "Object Signal Difference",
        ],
    ),
    (
        0x2a,
        "ImagePixelFormat",
        false,
        &[
            "2-byte short integer",
            "4-byte long integer",
            "4-byte float",
            "8-byte double",
        ],
    ),
    (0x2c, "ImageWidth", false, &[]),
    (0x2e, "ImageHeight", false, &[]),
    (0x30, "ExternalTriggerCount", true, &[]),
    (0x34, "SequenceFrameNumber", true, &[]),
];
