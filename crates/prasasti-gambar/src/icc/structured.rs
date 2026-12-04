//! Structured ICC elements with their own metadata groups.

use super::{Out, fixed, fixed_list, u16_at, u32_at};
use crate::{Group, Metadata, Value};

pub(crate) const PRIMARIES: &[(u32, &str)] = &[
    (1, "BT.709"),
    (2, "Unspecified"),
    (4, "BT.470 System M (historical)"),
    (5, "BT.470 System B, G (historical)"),
    (6, "BT.601"),
    (7, "SMPTE 240"),
    (8, "Generic film (color filters using illuminant C)"),
    (9, "BT.2020, BT.2100"),
    (10, "SMPTE 428 (CIE 1931 XYZ)"),
    (11, "SMPTE RP 431-2"),
    (12, "SMPTE EG 432-1"),
    (22, "EBU Tech. 3213-E"),
];

pub(crate) const TRANSFER: &[(u32, &str)] = &[
    (0, "For future use (0)"),
    (1, "BT.709"),
    (2, "Unspecified"),
    (3, "For future use (3)"),
    (4, "BT.470 System M (historical)"),
    (5, "BT.470 System B, G (historical)"),
    (6, "BT.601"),
    (7, "SMPTE 240 M"),
    (8, "Linear"),
    (9, "Logarithmic (100 : 1 range)"),
    (10, "Logarithmic (100 * Sqrt(10) : 1 range)"),
    (11, "IEC 61966-2-4"),
    (12, "BT.1361"),
    (13, "sRGB or sYCC"),
    (14, "BT.2020 10-bit systems"),
    (15, "BT.2020 12-bit systems"),
    (16, "SMPTE ST 2084, ITU BT.2100 PQ"),
    (17, "SMPTE ST 428"),
    (18, "BT.2100 HLG, ARIB STD-B67"),
];

pub(crate) const MATRIX: &[(u32, &str)] = &[
    (0, "Identity matrix"),
    (1, "BT.709"),
    (2, "Unspecified"),
    (3, "For future use (3)"),
    (4, "US FCC 73.628"),
    (5, "BT.470 System B, G (historical)"),
    (6, "BT.601"),
    (7, "SMPTE 240 M"),
    (8, "YCgCo"),
    (9, "BT.2020 non-constant luminance, BT.2100 YCbCr"),
    (10, "BT.2020 constant luminance"),
    (11, "SMPTE ST 2085 YDzDx"),
    (12, "Chromaticity-derived non-constant luminance"),
    (13, "Chromaticity-derived constant luminance"),
    (14, "BT.2100 ICtCp"),
];

pub(super) fn cicp(output: &mut Metadata, data: &[u8]) {
    let mut out = Out {
        output,
        group: Group::IccCicp,
    };
    for (at, name, table) in [
        (8, "ColorPrimaries", PRIMARIES),
        (9, "TransferCharacteristics", TRANSFER),
        (10, "MatrixCoefficients", MATRIX),
        (11, "VideoFullRangeFlag", &[(0, "Limited"), (1, "Full")]),
    ] {
        if let Some(&value) = data.get(at) {
            out.choice(name, u32::from(value), table);
        }
    }
}

pub(super) fn chromaticity(output: &mut Metadata, data: &[u8]) {
    let mut out = Out {
        output,
        group: Group::IccChrm,
    };
    if let Some(channels) = u16_at(data, 8) {
        out.push("ChromaticityChannels", u32::from(channels).into(), None);
    }
    if let Some(colorant) = u16_at(data, 10) {
        out.choice(
            "ChromaticityColorant",
            u32::from(colorant),
            &[
                (0, "Unknown"),
                (1, "ITU-R BT.709"),
                (2, "SMPTE RP145-1994"),
                (3, "EBU Tech.3213-E"),
                (4, "P22"),
            ],
        );
    }
    for index in 0..4 {
        if let Some(coordinates) = fixed_list(data, 12 + 8 * index, 2, false) {
            out.push(
                format!("ChromaticityChannel{}", index + 1),
                coordinates,
                None,
            );
        }
    }
}

pub(super) fn colorants(output: &mut Metadata, data: &[u8]) {
    let mut out = Out {
        output,
        group: Group::IccClrt,
    };
    if let Some(count) = u32_at(data, 8) {
        out.push("ColorantCount", count.into(), None);
    }
    for index in 0..3 {
        let at = 12 + 38 * index;
        let Some(name) = data.get(at..at + 32) else {
            break;
        };
        out.push(
            format!("Colorant{}Name", index + 1),
            fixed(name).into(),
            None,
        );
        if let Some(coordinates) = data.get(at + 32..at + 38) {
            let values = coordinates
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| Value::Unsigned(u64::from(u16::from_be_bytes(*pair))))
                .collect();
            out.push(
                format!("Colorant{}Coordinates", index + 1),
                Value::List(values),
                None,
            );
        }
    }
}

fn utf16be(data: &[u8]) -> String {
    let units: Vec<_> = data
        .as_chunks::<2>()
        .0
        .iter()
        .copied()
        .map(u16::from_be_bytes)
        .take_while(|unit| *unit != 0)
        .collect();
    String::from_utf16_lossy(&units)
}

fn property_name(text: &str) -> String {
    let mut uppercase = true;
    let mut name = String::new();
    for ch in text.chars() {
        if ch.is_whitespace() {
            uppercase = true;
        } else {
            if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-') {
                name.push(if uppercase {
                    ch.to_ascii_uppercase()
                } else {
                    ch
                });
            }
            uppercase = false;
        }
    }
    name
}

pub(super) fn metadata(output: &mut Metadata, data: &[u8]) -> Result<(), &'static str> {
    const CORRUPT: &str = "Corrupted ICC meta dictionary";
    let (Some(count), Some(size)) = (u32_at(data, 8), u32_at(data, 12)) else {
        return Err("Invalid ICC meta dictionary");
    };
    if size < 16 {
        return Err("Invalid ICC meta record size");
    }
    let mut out = Out {
        output,
        group: Group::IccMeta,
    };
    let count = u64::from(count);
    let size = u64::from(size);
    let table_end = 16 + count * size;
    let len = data.len() as u64;
    for index in 0..count {
        let start = 16 + index * size;
        if start + size > len {
            return Err("Truncated ICC meta dictionary");
        }
        let entry = &data[start as usize..][..16];
        let pointer = |at| u64::from(u32_at(entry, at).expect("16-byte dictionary record"));
        let name = pointer(0);
        let value = pointer(8);
        if name == 0 || value == 0 {
            continue;
        }
        let read = |offset, length| {
            let end: u64 = offset + length;
            if offset < table_end || end > len {
                return Err(CORRUPT);
            }
            Ok(utf16be(&data[offset as usize..end as usize]))
        };
        let name = property_name(&read(name, pointer(4))?);
        let value = read(value, pointer(12))?;
        if !name.is_empty() {
            out.push(name, value.into(), None);
        }
    }
    Ok(())
}
