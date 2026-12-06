//! Sony MakerNotes, including the text blocks in SONY PIC notes.

mod tables;

pub(super) use tables::LENS_TYPE2;

use std::sync::LazyLock;

use regex::bytes::Regex;

use super::detect::Table;
use super::{Layout, Tags};
use crate::{ByteOrder, Value};

pub(super) fn read(
    table: Table,
    data: &[u8],
    at: u64,
    layout: &Layout,
    model: &str,
    out: &mut Tags,
) {
    if table != Table::SonyPIC {
        tables::read(table, data, at, layout, model, out);
        return;
    }
    if let Some(layout) = pic_ifd(data, *layout) {
        tables::read(Table::SonyMain, data, at, &layout, model, out);
    }
    read_text(data, out);
}

fn pic_ifd<'a>(data: &[u8], mut layout: Layout<'a>) -> Option<Layout<'a>> {
    let preview = data.get(12..26)?;
    let mut count = layout.order.u16(preview);
    if count > 256 {
        layout.order = match layout.order {
            ByteOrder::Big => ByteOrder::Little,
            ByteOrder::Little => ByteOrder::Big,
        };
        count = layout.order.u16(preview);
    }
    if !(1..256).contains(&count) || !(1..=10).contains(&layout.order.u16(&preview[4..])) {
        return None;
    }
    layout.start = 12;
    Some(layout)
}

fn read_text(data: &[u8], out: &mut Tags) {
    static TEXT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?-u)\w[\x09\x0a\x0d\x20-\x7e]+").expect("Sony PIC text block")
    });
    static FIELDS: LazyLock<[(Regex, &str, &str); 8]> = LazyLock::new(|| {
        [
            ("barcode:", "Barcode"),
            ("BarCode:", "Barcode"),
            ("BC:", "Barcode"),
            ("Capt:", "SensorTemperature"),
            ("FWVer:", "FirmwareVersion"),
            ("Temp:", "CameraTemperature"),
            ("Temp:Clbt:", "BoardTemperature"),
            ("VR Enable C:", "VibrationReduction"),
        ]
        .map(|(key, name)| {
            let regex =
                Regex::new(&format!(r"(?-u)\b{key}\s*([^\s;,:]+)")).expect("Sony PIC field");
            (regex, key, name)
        })
    });
    for (number, block) in TEXT
        .find_iter(data)
        .filter(|block| block.len() > 32)
        .enumerate()
    {
        let block = block.as_bytes();
        out.add(
            &format!("TextInfo{}", number + 1),
            Value::Bytes(block.to_vec()),
        );
        for (pattern, key, name) in &*FIELDS {
            let Some(value) = pattern.captures(block).and_then(|matched| matched.get(1)) else {
                continue;
            };
            let value = std::str::from_utf8(value.as_bytes()).expect("ASCII log block");
            match *key {
                "BarCode:" => {
                    out.add(name, &value[..value.len().min(12)]);
                }
                "BC:" if !out.has(name) => {
                    out.add(
                        name,
                        value.split_once("IP1").map_or(value, |(code, _)| code),
                    );
                }
                "BC:" => {}
                "Capt:" | "Temp:" | "Temp:Clbt:" => {
                    if *key != "Temp:"
                        || value
                            .strip_prefix('-')
                            .unwrap_or(value)
                            .as_bytes()
                            .first()
                            .is_some_and(u8::is_ascii_digit)
                    {
                        out.add(name, value).set_print(format!("{value} C"));
                    }
                }
                "VR Enable C:" => {
                    let label = match value {
                        "0" => Some("Off"),
                        "1" => Some("On"),
                        _ => None,
                    };
                    out.add(name, value).set_print(super::label(label, value));
                }
                _ => {
                    out.add(name, value);
                }
            }
        }
    }
}

/// The reference's Decipher: Sony's substitution cipher, `c = b³ mod 249`
/// for the bytes 2 to 247; the others stay as they are.
fn decipher(data: &[u8]) -> Vec<u8> {
    static TABLE: LazyLock<[u8; 256]> = LazyLock::new(|| {
        let mut table: [u8; 256] = std::array::from_fn(|byte| byte as u8);
        // in reverse, so the first byte with a code keeps it, as `tr` does
        for byte in (2..=247u32).rev() {
            table[(byte * byte * byte % 249) as usize] = byte as u8;
        }
        table
    });
    data.iter().map(|&byte| TABLE[usize::from(byte)]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deciphers_as_the_reference_table() {
        // the first codes of the reference's `tr` list, then bytes it leaves
        assert_eq!(decipher(b"\x08\x1b\x40\x7d\xd8"), [2, 3, 4, 5, 6]);
        assert_eq!(
            decipher(&[0, 1, 82, 165, 248, 255]),
            [0, 1, 82, 165, 248, 255]
        );
    }

    #[test]
    fn finds_the_optional_pic_ifd_in_its_byte_order() {
        let layout = Layout {
            start: 0,
            base: 0,
            order: ByteOrder::Little,
            file: 0,
            entry_based: false,
            block: None,
            tiff_type: "",
        };
        let mut note = [0; 38];
        assert!(pic_ifd(&note, layout).is_none());
        note[12..14].copy_from_slice(&[0, 2]);
        note[16..18].copy_from_slice(&[0, 3]);
        let detected = pic_ifd(&note, layout).expect("big-endian PIC IFD");
        assert_eq!(detected.start, 12);
        assert!(matches!(detected.order, ByteOrder::Big));
    }
}
