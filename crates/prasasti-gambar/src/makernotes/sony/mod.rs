//! Sony MakerNotes, including the text blocks in SONY PIC notes.

mod tables;

pub(super) use tables::LENS_TYPE2;

use std::sync::LazyLock;

use regex::bytes::Regex;

use super::convert::Words;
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
    if table == Table::SonySR2SubIFD {
        out.with_group("SR2SubIFD", |out| {
            tables::read(table, data, at, layout, model, out);
        });
        return;
    }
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

/// The reference's Decrypt for the SR2SubIFD: big-endian words XORed with
/// a pad grown from `key`; trailing bytes past the last word are kept.
pub(super) fn decrypt(data: &mut [u8], mut key: u32) {
    let mut pad = [0u32; 128];
    for slot in pad.iter_mut().take(4) {
        let lo = (key & 0xffff) * 0x0edd + 1;
        let hi = (key >> 16) * 0x0edd + (key & 0xffff) * 0x02e9 + (lo >> 16);
        key = ((hi & 0xffff) << 16) | (lo & 0xffff);
        *slot = key;
    }
    pad[3] = (pad[3] << 1) | ((pad[0] ^ pad[2]) >> 31);
    for i in 4..0x7f {
        pad[i] = ((pad[i - 4] ^ pad[i - 2]) << 1) | ((pad[i - 3] ^ pad[i - 1]) >> 31);
    }
    for (index, word) in data.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let i = 0x7f + index;
        pad[i & 0x7f] = pad[(i + 1) & 0x7f] ^ pad[(i + 65) & 0x7f];
        *word = (u32::from_be_bytes(*word) ^ pad[i & 0x7f]).to_be_bytes();
    }
}

/// The reference's ConvLensSpec: flags, focal lengths and f-numbers
/// unpacked as `H2H4H4H2H2H2`, in LensInfo's order.
fn conv_lens_spec(bytes: &[u8]) -> String {
    let hex = |range: std::ops::Range<usize>| {
        bytes.get(range).map_or_else(String::new, |part| {
            part.iter().map(|byte| format!("{byte:02x}")).collect()
        })
    };
    // Perl's `+= 0`: the leading decimal digits of the hex text
    let number = |text: String| {
        let digits: String = text.chars().take_while(char::is_ascii_digit).collect();
        digits.parse::<u64>().unwrap_or(0).to_string()
    };
    // `s/([a-f])/hex($1)/e` on the first hex letter, then divided by 10
    let aperture = |text: String| {
        let text = match text.find(|c: char| c.is_ascii_hexdigit() && !c.is_ascii_digit()) {
            Some(at) => {
                let digit = u8::from_str_radix(&text[at..=at], 16).unwrap_or(0);
                format!("{}{digit}{}", &text[..at], &text[at + 1..])
            }
            None => text,
        };
        crate::number::perl(text.parse::<f64>().unwrap_or(0.0) / 10.0)
    };
    [
        hex(0..1),
        number(hex(1..3)),
        number(hex(3..5)),
        aperture(hex(5..6)),
        aperture(hex(6..7)),
        hex(7..8),
    ]
    .join(" ")
}

/// Lens features the reference adds to a LensSpec in this order: the
/// flag mask, its names, and whether the name goes before the text.
type LensFeature = (u16, &'static [(u16, &'static str)], bool);

const LENS_FEATURES: &[LensFeature] = &[
    (0x4000, &[(0x4000, "PZ")], true),
    (
        0x0300,
        &[(0x0100, "DT"), (0x0200, "FE"), (0x0300, "E")],
        true,
    ),
    (
        0x00e0,
        &[
            (0x0020, "STF"),
            (0x0040, "Reflex"),
            (0x0060, "Macro"),
            (0x0080, "Fisheye"),
        ],
        false,
    ),
    (0x000c, &[(0x0004, "ZA"), (0x0008, "G")], false),
    (0x0003, &[(0x0001, "SSM"), (0x0002, "SAM")], false),
    (0x8000, &[(0x8000, "OSS")], false),
    (0x2000, &[(0x2000, "LE")], false),
    (0x0800, &[(0x0800, "II")], false),
];

/// The reference's PrintLensSpec, for a LensSpec or a two-flag
/// LensSpecFeatures value.
fn print_lens_spec(value: &str) -> String {
    let parts: Vec<&str> = value.split_whitespace().collect();
    let number = |text: &str| text.parse::<f64>().unwrap_or(0.0);
    let (flags, mut text) = match parts[..] {
        [f1, f2] => ((f1, f2), Some(String::new())),
        [f1, sf, lf, sa, la, f2, ..] => {
            let (s, l, a, b) = (number(sf), number(lf), number(sa), number(la));
            let valid = s != 0.0 && a != 0.0 && (l == 0.0 || l >= s) && (b == 0.0 || b >= a);
            let focal = if l != s && l != 0.0 {
                format!("{sf}-{lf}")
            } else {
                sf.into()
            };
            let aperture = if a != b && b != 0.0 {
                format!("{sa}-{la}")
            } else {
                sa.into()
            };
            ((f1, f2), valid.then(|| format!("{focal}mm F{aperture}")))
        }
        _ => (("", ""), None),
    };
    let Some(spec) = text.as_mut() else {
        return format!("Unknown ({value})");
    };
    let flags = u16::from_str_radix(&format!("{}{}", flags.0, flags.1), 16).unwrap_or(0);
    for &(mask, names, prefix) in LENS_FEATURES {
        let bits = mask & flags;
        let name = names
            .iter()
            .find(|(id, _)| *id == bits)
            .map(|(_, name)| *name);
        if bits == 0 && name.is_none() {
            continue;
        }
        let name = name.map_or_else(|| format!("Unknown({bits:04x})"), String::from);
        *spec = match (spec.is_empty(), prefix) {
            (true, _) => name,
            (false, true) => format!("{name} {spec}"),
            (false, false) => format!("{spec} {name}"),
        };
    }
    text.unwrap_or_default()
}

/// PixelShiftInfo's RawConv: a group id from the low 22 bits of the first
/// word (5, 5, 6 and 6 bits), the shot number and count, and the high bits.
fn pixel_shift_value(bytes: &[u8], order: ByteOrder) -> Option<String> {
    // shortcut: a value shorter than its 6 bytes is dropped; the reference
    // prints zeros with warnings, upgrade if such a camera turns up
    let (word, byte) = (order.u32(bytes.get(..4)?), |at: usize| bytes[at]);
    bytes.get(5)?;
    Some(format!(
        "{:02}{:02}{:02}{:02} {} {} 0x{:x}",
        (word >> 17) & 0x1f,
        (word >> 12) & 0x1f,
        (word >> 6) & 0x3f,
        word & 0x3f,
        byte(4),
        byte(5),
        word >> 22
    ))
}

/// PixelShiftInfo's print for values other than `n/a`.
fn print_pixel_shift(value: &str) -> String {
    static SHOT: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"(\d+) (\d+) (\d+) (\w+)").expect("pattern"));
    static COMPOSED: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"(?i)Shot 0+/0*(\d+)\b").expect("pattern"));
    if !SHOT.is_match(value) {
        return format!("Unknown ({value})");
    }
    let shot = SHOT.replace(value, "Group $1, Shot $2/$3 ($4)");
    COMPOSED.replace(&shot, "Composed $1-shot").into_owned()
}

/// `$_/=1000 foreach @v; sprintf("%.2f %.2f",$v[0],$v[1])`.
fn thousandths(value: &impl Words) -> String {
    let words = value.words();
    let number = |at: usize| {
        words
            .get(at)
            .and_then(|word| word.parse::<f64>().ok())
            .unwrap_or(0.0)
            / 1000.0
    };
    format!("{:.2} {:.2}", number(0), number(1))
}

/// TiffMeteringImage's ValueConv: FocusInfo's 9600 bytes become a 16-bit
/// RGB TIFF of 40x30 pixels from three big-endian planes, as the
/// reference's -b output; AFInfo's 2640 bytes stay as read.
fn metering_image(bytes: &[u8]) -> Value {
    // shortcut: AFInfo's 44x30 log-scaled image is kept raw, which is what
    // the reference's placeholder without -b counts; port its TIFF for -b
    if bytes.len() < 9600 {
        return Value::Bytes(bytes.to_vec());
    }
    let words: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|word| u16::from_be_bytes(*word))
        .collect();
    let mut image = super::convert::make_tiff_header(40, 30, 3, 16, 10);
    for pixel in 0..1200 {
        for plane in 0..3 {
            // 10-bit data shifted to fill 16 bits; Perl's pack keeps the low 16
            image.extend((words[pixel + plane * 1200] << 6).to_le_bytes());
        }
    }
    Value::Bytes(image)
}

/// `join " ", unpack "H2H2", $val`: the first two bytes in hex.
fn hex_pair(bytes: &[u8]) -> String {
    bytes
        .iter()
        .take(2)
        .map(|byte| format!("{byte:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The reference's `sprintf` of unpacked bytes: a missing one prints 0.
fn field(values: &[i64], index: usize, digits: usize) -> String {
    crate::number::precision_int(values.get(index).copied().unwrap_or(0), digits)
}

/// `unpack('vC*')` as "YYYY:MM:DD HH:MM:SS": a little-endian year, then bytes.
fn year_date(bytes: &[u8]) -> String {
    let year = bytes
        .get(..2)
        .map_or(0, |year| i64::from(u16::from_le_bytes([year[0], year[1]])));
    let rest: Vec<i64> = bytes.iter().skip(2).map(|&byte| i64::from(byte)).collect();
    format!(
        "{}:{}:{} {}:{}:{}",
        field(&[year], 0, 4),
        field(&rest, 0, 2),
        field(&rest, 1, 2),
        field(&rest, 2, 2),
        field(&rest, 3, 2),
        field(&rest, 4, 2)
    )
}

/// SonyDateTime2: bytes from the year 2000, none when the year byte is 0.
fn short_date(bytes: &[u8]) -> Option<String> {
    let values: Vec<i64> = bytes.iter().map(|&byte| i64::from(byte)).collect();
    (values.first().copied().unwrap_or(0) > 0).then(|| {
        format!(
            "20{}:{}:{} {}:{}:{}",
            field(&values, 0, 2),
            field(&values, 1, 2),
            field(&values, 2, 2),
            field(&values, 3, 2),
            field(&values, 4, 2),
            field(&values, 5, 2)
        )
    })
}

/// `sprintf("%.2d:%.2d", unpack('C*'))`.
fn hour_minute(bytes: &[u8]) -> String {
    let values: Vec<i64> = bytes.iter().map(|&byte| i64::from(byte)).collect();
    format!("{}:{}", field(&values, 0, 2), field(&values, 1, 2))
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
    fn decrypts_as_the_reference() {
        // the reference's Decrypt of bytes 0..18 over 16 bytes, key 0x44331211
        let mut data: Vec<u8> = (0..18).collect();
        decrypt(&mut data[..16], 0x4433_1211);
        let expected = [
            0x12, 0x5e, 0x32, 0xf6, 0x92, 0x3d, 0x61, 0x60, 0x65, 0xa7, 0x57, 0xea, 0x1c, 0xfe,
            0xa8, 0xf1, 0x10, 0x11,
        ];
        assert_eq!(data, expected);
        decrypt(&mut data[..16], 0x4433_1211);
        assert_eq!(data, (0..18).collect::<Vec<u8>>());
    }

    #[test]
    fn prints_pixel_shift_info_as_the_reference() {
        // group 12 09 41 02 with high bits 0xf, combined image of 4 shots
        let word: u32 = (0xf << 22) | (12 << 17) | (9 << 12) | (41 << 6) | 2;
        let mut bytes = word.to_le_bytes().to_vec();
        bytes.extend([0, 4]);
        let value = pixel_shift_value(&bytes, ByteOrder::Little).unwrap();
        assert_eq!(value, "12094102 0 4 0xf");
        assert_eq!(
            print_pixel_shift(&value),
            "Group 12094102, Composed 4-shot (0xf)"
        );
        assert_eq!(
            print_pixel_shift("12094102 2 4 0xf"),
            "Group 12094102, Shot 2/4 (0xf)"
        );
        assert_eq!(thousandths(&"-1500 20".to_string()), "-1.50 0.02");
    }

    #[test]
    fn prints_lens_specs_as_the_reference() {
        let spec = conv_lens_spec(&[0x02, 0x00, 0x24, 0x00, 0x24, 0x14, 0x14, 0x00]);
        assert_eq!(spec, "02 24 24 1.4 1.4 00");
        assert_eq!(print_lens_spec(&spec), "FE 24mm F1.4");
        let zoom = conv_lens_spec(&[0x01, 0x00, 0x18, 0x00, 0x55, 0x35, 0x56, 0x02]);
        assert_eq!(print_lens_spec(&zoom), "DT 18-55mm F3.5-5.6 SAM");
        assert_eq!(
            conv_lens_spec(&[0, 0, 0, 0, 0, 0xb0, 0, 0]),
            "00 0 0 11 0 00"
        );
        let zero = conv_lens_spec(&[0; 8]);
        assert_eq!(print_lens_spec(&zero), "Unknown (00 0 0 0 0 00)");
        assert_eq!(print_lens_spec("02 00"), "FE");
        assert_eq!(print_lens_spec("00 00"), "");
    }

    #[test]
    fn shifts_later_offsets_after_a_model_hook() {
        // a note with one enciphered Tag9400c (first byte 0x23 selects it);
        // SequenceLength's Hook moves later offsets back a byte on the 7M5
        let encipher = |b: u8| match b {
            2..=247 => (u32::from(b).pow(3) % 249) as u8,
            _ => b,
        };
        let mut plain = [0u8; 64];
        (plain[0x28], plain[0x29]) = (1, 3);
        let mut note = vec![1, 0, 0x00, 0x94, 7, 0, 64, 0, 0, 0, 18, 0, 0, 0];
        note.extend([0; 4]);
        note.extend(plain.iter().map(|&b| encipher(b)));
        note[18] = 0x23;
        let layout = Layout {
            start: 0,
            base: 0,
            order: ByteOrder::Little,
            file: 0,
            entry_based: false,
            block: None,
            tiff_type: "",
            software: "",
        };
        let orientation = |model: &str| {
            let mut output = crate::Metadata::default();
            let mut out = Tags::new(&mut output, "Sony", "SONY", false);
            read(Table::SonyMain, &note, 0, &layout, model, &mut out);
            drop(out);
            let tag = output
                .tags
                .iter()
                .find(|tag| tag.name() == "CameraOrientation");
            tag.map(|tag| tag.raw_value().to_string())
        };
        assert_eq!(orientation("ILCE-7M4"), Some("3".into()));
        assert_eq!(orientation("ILCE-7M5"), Some("1".into()));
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
            software: "",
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
