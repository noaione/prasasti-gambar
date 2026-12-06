//! Nikon maker notes.

mod tables;

pub(super) use tables::read;

// Nikon lookup tables from ExifTool 13.64, Nikon.pm (reference 4).
const SERIAL_KEY: [u8; 256] = [
    0xc1, 0xbf, 0x6d, 0x0d, 0x59, 0xc5, 0x13, 0x9d, 0x83, 0x61, 0x6b, 0x4f, 0xc7, 0x7f, 0x3d, 0x3d,
    0x53, 0x59, 0xe3, 0xc7, 0xe9, 0x2f, 0x95, 0xa7, 0x95, 0x1f, 0xdf, 0x7f, 0x2b, 0x29, 0xc7, 0x0d,
    0xdf, 0x07, 0xef, 0x71, 0x89, 0x3d, 0x13, 0x3d, 0x3b, 0x13, 0xfb, 0x0d, 0x89, 0xc1, 0x65, 0x1f,
    0xb3, 0x0d, 0x6b, 0x29, 0xe3, 0xfb, 0xef, 0xa3, 0x6b, 0x47, 0x7f, 0x95, 0x35, 0xa7, 0x47, 0x4f,
    0xc7, 0xf1, 0x59, 0x95, 0x35, 0x11, 0x29, 0x61, 0xf1, 0x3d, 0xb3, 0x2b, 0x0d, 0x43, 0x89, 0xc1,
    0x9d, 0x9d, 0x89, 0x65, 0xf1, 0xe9, 0xdf, 0xbf, 0x3d, 0x7f, 0x53, 0x97, 0xe5, 0xe9, 0x95, 0x17,
    0x1d, 0x3d, 0x8b, 0xfb, 0xc7, 0xe3, 0x67, 0xa7, 0x07, 0xf1, 0x71, 0xa7, 0x53, 0xb5, 0x29, 0x89,
    0xe5, 0x2b, 0xa7, 0x17, 0x29, 0xe9, 0x4f, 0xc5, 0x65, 0x6d, 0x6b, 0xef, 0x0d, 0x89, 0x49, 0x2f,
    0xb3, 0x43, 0x53, 0x65, 0x1d, 0x49, 0xa3, 0x13, 0x89, 0x59, 0xef, 0x6b, 0xef, 0x65, 0x1d, 0x0b,
    0x59, 0x13, 0xe3, 0x4f, 0x9d, 0xb3, 0x29, 0x43, 0x2b, 0x07, 0x1d, 0x95, 0x59, 0x59, 0x47, 0xfb,
    0xe5, 0xe9, 0x61, 0x47, 0x2f, 0x35, 0x7f, 0x17, 0x7f, 0xef, 0x7f, 0x95, 0x95, 0x71, 0xd3, 0xa3,
    0x0b, 0x71, 0xa3, 0xad, 0x0b, 0x3b, 0xb5, 0xfb, 0xa3, 0xbf, 0x4f, 0x83, 0x1d, 0xad, 0xe9, 0x2f,
    0x71, 0x65, 0xa3, 0xe5, 0x07, 0x35, 0x3d, 0x0d, 0xb5, 0xe9, 0xe5, 0x47, 0x3b, 0x9d, 0xef, 0x35,
    0xa3, 0xbf, 0xb3, 0xdf, 0x53, 0xd3, 0x97, 0x53, 0x49, 0x71, 0x07, 0x35, 0x61, 0x71, 0x2f, 0x43,
    0x2f, 0x11, 0xdf, 0x17, 0x97, 0xfb, 0x95, 0x3b, 0x7f, 0x6b, 0xd3, 0x25, 0xbf, 0xad, 0xc7, 0xc5,
    0xc5, 0xb5, 0x8b, 0xef, 0x2f, 0xd3, 0x07, 0x6b, 0x25, 0x49, 0x95, 0x25, 0x49, 0x6d, 0x71, 0xc7,
];
const COUNT_KEY: [u8; 256] = [
    0xa7, 0xbc, 0xc9, 0xad, 0x91, 0xdf, 0x85, 0xe5, 0xd4, 0x78, 0xd5, 0x17, 0x46, 0x7c, 0x29, 0x4c,
    0x4d, 0x03, 0xe9, 0x25, 0x68, 0x11, 0x86, 0xb3, 0xbd, 0xf7, 0x6f, 0x61, 0x22, 0xa2, 0x26, 0x34,
    0x2a, 0xbe, 0x1e, 0x46, 0x14, 0x68, 0x9d, 0x44, 0x18, 0xc2, 0x40, 0xf4, 0x7e, 0x5f, 0x1b, 0xad,
    0x0b, 0x94, 0xb6, 0x67, 0xb4, 0x0b, 0xe1, 0xea, 0x95, 0x9c, 0x66, 0xdc, 0xe7, 0x5d, 0x6c, 0x05,
    0xda, 0xd5, 0xdf, 0x7a, 0xef, 0xf6, 0xdb, 0x1f, 0x82, 0x4c, 0xc0, 0x68, 0x47, 0xa1, 0xbd, 0xee,
    0x39, 0x50, 0x56, 0x4a, 0xdd, 0xdf, 0xa5, 0xf8, 0xc6, 0xda, 0xca, 0x90, 0xca, 0x01, 0x42, 0x9d,
    0x8b, 0x0c, 0x73, 0x43, 0x75, 0x05, 0x94, 0xde, 0x24, 0xb3, 0x80, 0x34, 0xe5, 0x2c, 0xdc, 0x9b,
    0x3f, 0xca, 0x33, 0x45, 0xd0, 0xdb, 0x5f, 0xf5, 0x52, 0xc3, 0x21, 0xda, 0xe2, 0x22, 0x72, 0x6b,
    0x3e, 0xd0, 0x5b, 0xa8, 0x87, 0x8c, 0x06, 0x5d, 0x0f, 0xdd, 0x09, 0x19, 0x93, 0xd0, 0xb9, 0xfc,
    0x8b, 0x0f, 0x84, 0x60, 0x33, 0x1c, 0x9b, 0x45, 0xf1, 0xf0, 0xa3, 0x94, 0x3a, 0x12, 0x77, 0x33,
    0x4d, 0x44, 0x78, 0x28, 0x3c, 0x9e, 0xfd, 0x65, 0x57, 0x16, 0x94, 0x6b, 0xfb, 0x59, 0xd0, 0xc8,
    0x22, 0x36, 0xdb, 0xd2, 0x63, 0x98, 0x43, 0xa1, 0x04, 0x87, 0x86, 0xf7, 0xa6, 0x26, 0xbb, 0xd6,
    0x59, 0x4d, 0xbf, 0x6a, 0x2e, 0xaa, 0x2b, 0xef, 0xe6, 0x78, 0xb6, 0x4e, 0xe0, 0x2f, 0xdc, 0x7c,
    0xbe, 0x57, 0x19, 0x32, 0x7e, 0x2a, 0xd0, 0xb8, 0xba, 0x29, 0x00, 0x3c, 0x52, 0x7d, 0xa8, 0x49,
    0x3b, 0x2d, 0xeb, 0x25, 0x49, 0xfa, 0xa3, 0xaa, 0x39, 0xa7, 0xc5, 0xa7, 0x50, 0x11, 0x36, 0xfb,
    0xc6, 0x67, 0x4a, 0xf5, 0xa5, 0x12, 0x65, 0x7e, 0xb0, 0xdf, 0xaf, 0x4e, 0xb3, 0x61, 0x7f, 0x2f,
];

use super::{Block, Entry};
use crate::{ByteOrder, Value};

fn decryption_keys(entries: &[Entry<'_>], model: &str) -> Option<(u8, u8)> {
    let serial = entries
        .iter()
        .rev()
        .find(|entry| entry.id == 0x001d)
        .map_or(0, |entry| {
            let serial = entry.text();
            if let Ok(value) = serial.parse::<u64>() {
                return value as u8;
            }
            if model.split_whitespace().last() == Some("D50") {
                0x22
            } else {
                0x60
            }
        });
    let count = u32::try_from(
        entries
            .iter()
            .rev()
            .find(|entry| entry.id == 0x00a7)?
            .int()?,
    )
    .ok()?;
    let count = count
        .to_le_bytes()
        .into_iter()
        .fold(0, |key, byte| key ^ byte);
    Some((
        SERIAL_KEY[usize::from(serial)],
        COUNT_KEY[usize::from(count)],
    ))
}

fn decrypt(bytes: &[u8], start: usize, keys: Option<(u8, u8)>) -> Option<Vec<u8>> {
    let (step, mut key) = keys?;
    let mut counter = 0x60;
    let mut bytes = bytes.to_vec();
    for byte in bytes.get_mut(start..)? {
        key = key.wrapping_add(step.wrapping_mul(counter));
        counter = counter.wrapping_add(1);
        *byte ^= key;
    }
    Some(bytes)
}

fn decrypted_block<'a>(data: &'a [u8], original: Block<'_>, order: Option<ByteOrder>) -> Block<'a> {
    Block::new(data, order.unwrap_or(original.order))
}

fn early_color_balance(bytes: &[u8]) -> bool {
    matches!(
        bytes,
        [b'0', b'2', b'0', b'0'..=b'9', ..] | [b'0', b'2', b'1', b'0', ..]
    )
}

fn version_value(bytes: &[u8]) -> String {
    if bytes.first().is_some_and(|&first| first <= 9) {
        return bytes.iter().take(4).map(u8::to_string).collect();
    }
    String::from_utf8_lossy(bytes).into_owned()
}

fn version_display(value: &str) -> String {
    let mut version = value.to_owned();
    if version
        .as_bytes()
        .get(..2)
        .is_some_and(|bytes| bytes.iter().all(u8::is_ascii_digit))
    {
        version.insert(2, '.');
    }
    version.strip_prefix('0').unwrap_or(&version).to_owned()
}

fn print_iso_pair(value: &Value, high_prefix: bool) -> String {
    let value = value.to_string();
    if let Some(iso) = value.strip_prefix("0 ") {
        return iso.into();
    }
    if high_prefix && let Some(iso) = value.strip_prefix("1 ") {
        return format!("Hi {iso}");
    }
    value
}

fn format_string(value: &str) -> String {
    use regex::{Captures, Regex};
    use std::sync::LazyLock;

    static STARTS_WITH_VOWEL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\b([AEIOUY])([A-Z]+)").expect("uppercase word"));
    static CONTAINS_VOWEL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\b([A-Z])([A-Z]*[AEIOUY][A-Z]*)").expect("uppercase word"));
    static BAD_TERMINATOR: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"  +.$").expect("Nikon string terminator"));
    static AF: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bAf\b").expect("AF token"));
    static RAW: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bRaw\b").expect("RAW token"));

    let lower_suffix =
        |found: &Captures<'_>| format!("{}{}", &found[1], found[2].to_ascii_lowercase());
    let value = value.trim_end();
    let first = STARTS_WITH_VOWEL.replace_all(value, lower_suffix);
    let first = match first {
        std::borrow::Cow::Owned(text) => {
            let fixed = AF.replace_all(&text, "AF");
            BAD_TERMINATOR.replace(&fixed, "").into_owned().into()
        }
        original => original,
    };
    let second = CONTAINS_VOWEL.replace_all(&first, lower_suffix);
    RAW.replace_all(&second, "RAW").into_owned()
}

fn nrw_levels(words: &[i64]) -> Vec<i64> {
    match *words {
        [red, g1, g2, blue] => vec![2 * red, g1, g2, 2 * blue],
        _ => words.to_vec(),
    }
}

fn print_picture_control(value: i64, normal: &str, format: &str) -> String {
    match value {
        0 => normal.into(),
        127 => "n/a".into(),
        -128 => "Auto".into(),
        -127 => "User".into(),
        _ if format == "%.2f" => format!("{:.2}", value as f64 / 4.0),
        _ if format == "%d" => value.to_string(),
        _ => format!("{value:+}"),
    }
}

fn trim_retouch_history(value: &Value) -> String {
    let history = value.to_string();
    let mut trimmed = history.as_str();
    while let Some(history) = trimmed.strip_suffix(" 0") {
        trimmed = history;
    }
    trimmed.to_owned()
}

fn packed_fraction(bytes: &[u8], signed: bool) -> f64 {
    let [a, b, c, ..] = bytes else { return 0.0 };
    let part = |value: u8| {
        if signed {
            f64::from(value as i8)
        } else {
            f64::from(value)
        }
    };
    if *c == 0 {
        return 0.0;
    }
    part(*a) * (part(*b) / part(*c))
}

fn focus_display(metres: f64) -> String {
    if metres == 0.0 {
        "inf".into()
    } else {
        format!("{metres:.2} m")
    }
}

fn lens_type(code: i64) -> String {
    if code == 0 {
        return "AF".into();
    }
    let decoded = super::bits(
        code,
        &[
            (0, "MF"),
            (1, "D"),
            (2, "G"),
            (3, "VR"),
            (4, "1"),
            (5, "FT-1"),
            (6, "E"),
            (7, "AF-P"),
        ],
    );
    let mut items: Vec<_> = decoded.split(", ").collect();
    if items.contains(&"G") {
        items.retain(|&name| name != "D");
    }
    if items.contains(&"E") {
        items.retain(|&name| name != "E" && name != "G");
        items.insert(0, "E");
    }
    if let Some(index) = items.iter().position(|&name| name == "1") {
        items.remove(index);
        items.insert(0, "1");
    }
    if let Some(index) = items.iter().position(|&name| name == "FT-1") {
        items.remove(index);
        items.push("FT-1");
    }
    items.join(" ")
}

fn print_lens_info(value: &Value) -> String {
    let value = value.to_string();
    let items: Vec<_> = value.split_whitespace().collect();
    let Ok(parts): Result<[_; 4], _> = items.try_into() else {
        return value;
    };
    if !parts
        .iter()
        .all(|word| matches!(*word, "inf" | "undef") || word.parse::<f64>().is_ok())
    {
        return value;
    }
    let [wide, tele, open_wide, open_tele] = parts.map(|item| match item {
        "inf" | "undef" => "?",
        _ => item,
    });
    let range = |min: &str, max: &str| {
        if max == min || max == "0" {
            min.to_owned()
        } else {
            format!("{min}-{max}")
        }
    };
    format!("{}mm f/{}", range(wide, tele), range(open_wide, open_tele))
}

fn shooting_mode(code: i64, model: &str) -> String {
    let auto_iso = if model
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|word| word == "D70")
    {
        "Unused LE-NR Slowdown"
    } else {
        "Auto ISO"
    };
    if code == 0 {
        return "Single-Frame".into();
    }
    let modes = super::bits(
        code,
        &[
            (0, "Continuous"),
            (1, "Delay"),
            (2, "PC Control"),
            (3, "Self-timer"),
            (4, "Exposure Bracketing"),
            (5, auto_iso),
            (6, "White-Balance Bracketing"),
            (7, "IR Control"),
            (8, "D-Lighting Bracketing"),
            (11, "Pre-capture"),
        ],
    );
    if code & 0x87 == 0 {
        format!("Single-Frame, {modes}")
    } else {
        modes
    }
}
