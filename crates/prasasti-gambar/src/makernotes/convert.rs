//! Conversions several vendors share, ported from the reference.

use std::sync::LazyLock;

use regex::Regex;

use crate::Value;

pub(super) fn packed_date(value: i64, width: usize) -> String {
    let high = value >> 16;
    let middle = (value >> 8) & 0xff;
    let low = value & 0xff;
    if width == 4 {
        return format!("{high:4}:{middle:02}:{low:02}");
    }
    format!("{high:02}:{middle:02}:{low:02}")
}

pub(super) fn minolta_white_balance(value: i64) -> String {
    if value & 0xffff0000 == 0 {
        let name = match value {
            0 => Some("Auto"),
            1 => Some("Daylight"),
            2 => Some("Cloudy"),
            3 => Some("Tungsten"),
            5 => Some("Custom"),
            7 => Some("Fluorescent"),
            8 => Some("Fluorescent 2"),
            11 => Some("Custom 2"),
            12 => Some("Custom 3"),
            _ => None,
        };
        return super::label(name, value);
    }
    let names = [
        "Auto",
        "Daylight",
        "Cloudy",
        "Tungsten",
        "Flash",
        "Fluorescent",
        "Shade",
        "Custom1",
        "Custom2",
        "Custom3",
    ];
    let camera_code = value & 0xff000000;
    let Some(name) = names.get((camera_code >> 24) as usize) else {
        return super::label_hex(None, value);
    };
    let offset = (value - camera_code - 0x800000) as f64 / 65536.0;
    if offset == 0.0 {
        return (*name).into();
    }
    let adjustment = crate::number::general(offset, 8);
    if offset.is_sign_positive() {
        return format!("{name}+{adjustment}");
    }
    format!("{name}{adjustment}")
}

pub(super) fn word_string(words: &[i64]) -> String {
    words
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) fn integers(value: &Value) -> Vec<i64> {
    match value {
        Value::List(items) => items.iter().filter_map(super::int).collect(),
        item => super::int(item).into_iter().collect(),
    }
}

pub(super) fn distance_display(distance: f64) -> String {
    if distance == 0.0 {
        "inf".into()
    } else {
        format!("{} m", crate::number::perl(distance))
    }
}

pub(crate) fn print_fraction(value: f64) -> String {
    let value = value * 1.00001;
    if value == 0.0 {
        return "0".into();
    }
    for denominator in 1..=3 {
        let scaled = value * f64::from(denominator);
        let whole = scaled.trunc();
        if whole / scaled > 0.999 {
            return if denominator == 1 {
                format!("{whole:+.0}")
            } else {
                format!("{whole:+.0}/{denominator}")
            };
        }
    }
    let printed = crate::number::general(value, 3);
    if value.is_sign_positive() {
        return format!("+{printed}");
    }
    printed
}
use crate::number::perl;

/// A value's numbers, as the reference's `split ' ', $val` sees a list.
pub(super) fn numbers(value: &Value) -> Vec<f64> {
    match value {
        Value::List(items) => items.iter().filter_map(Value::as_f64).collect(),
        Value::Text(text) => text
            .split_whitespace()
            .filter_map(|word| word.parse().ok())
            .collect(),
        value => value.as_f64().into_iter().collect(),
    }
}

/// `ConvertUnixTime` in UTC with whole seconds.
pub(super) fn unix_time(seconds: f64) -> String {
    crate::number::unix_time(seconds)
}

/// `PrintExposureTime`: fractions of a second below 0.25 s.
pub(super) fn exposure_time(seconds: f64) -> String {
    crate::xmp::print_exposure_time(seconds)
}

/// A value as the words of the reference's `split " ", $val`.
/// The reference's MakeTiffHeader without a colour map: a little-endian
/// TIFF of one uncompressed strip, whose `width * height * colours`
/// samples of `bits` follow the 0xcc-byte header.
pub(super) fn make_tiff_header(
    width: u32,
    height: u32,
    colours: u16,
    bits: u16,
    resolution: u32,
) -> Vec<u8> {
    let mut header = b"II\x2a\0\x08\0\0\0\x0e\0".to_vec();
    let mut entry = |tag: u16, kind: u16, count: u32, value: u32| {
        header.extend(tag.to_le_bytes());
        header.extend(kind.to_le_bytes());
        header.extend(count.to_le_bytes());
        header.extend(value.to_le_bytes());
    };
    let samples = width * height * u32::from(colours) * u32::from(bits).div_ceil(8);
    entry(0x00fe, 4, 1, 0);
    entry(0x0100, 4, 1, width);
    entry(0x0101, 4, 1, height);
    let per_sample = if colours == 1 { u32::from(bits) } else { 0xb6 };
    entry(0x0102, 3, u32::from(colours), per_sample);
    entry(0x0103, 3, 1, 1);
    entry(0x0106, 3, 1, if colours == 1 { 1 } else { 2 });
    entry(0x0111, 4, 1, 0xcc);
    entry(0x0115, 3, 1, u32::from(colours));
    entry(0x0116, 4, 1, height);
    entry(0x0117, 4, 1, samples);
    entry(0x011a, 5, 1, 0xbc);
    entry(0x011b, 5, 1, 0xc4);
    entry(0x011c, 3, 1, 1);
    entry(0x0128, 3, 1, 2);
    header.extend([0; 4]);
    for _ in 0..3 {
        header.extend(bits.to_le_bytes());
    }
    for _ in 0..2 {
        header.extend(resolution.to_le_bytes());
        header.extend(1u32.to_le_bytes());
    }
    header
}

/// The reference's DecodeBits over a list: bit `i` of word `w` is number
/// `w * per_word + i`, named from `names` or shown as `[n]`.
pub(super) fn word_bits(value: &impl Words, per_word: u32, names: &[(u32, &str)]) -> String {
    let mut set = Vec::new();
    for (index, word) in value.words().iter().enumerate() {
        let word = word.parse::<i64>().unwrap_or(0);
        for bit in (0..per_word).filter(|bit| word >> bit & 1 != 0) {
            let number = index as u32 * per_word + bit;
            set.push(
                names
                    .iter()
                    .find(|(known, _)| *known == number)
                    .map_or_else(|| format!("[{number}]"), |(_, name)| (*name).to_owned()),
            );
        }
    }
    if set.is_empty() {
        "(none)".into()
    } else {
        set.join(", ")
    }
}

pub(super) trait Words {
    fn words(&self) -> Vec<String>;
}

impl Words for Value {
    fn words(&self) -> Vec<String> {
        self.to_string()
            .split_whitespace()
            .map(str::to_owned)
            .collect()
    }
}

impl Words for String {
    fn words(&self) -> Vec<String> {
        self.split_whitespace().map(str::to_owned).collect()
    }
}

impl Words for Vec<i64> {
    fn words(&self) -> Vec<String> {
        self.iter().map(ToString::to_string).collect()
    }
}

/// `unpack "H*", pack "C*", split " ", $val`: each number as a hex byte.
pub(super) fn hex_bytes(value: &impl Words) -> String {
    value
        .words()
        .iter()
        .map(|word| format!("{:02x}", crate::number::numify(word) as i64 as u8))
        .collect()
}

/// `join(" ", reverse split(" ", $val))`.
pub(super) fn reversed_words(value: &impl Words) -> String {
    let mut words = value.words();
    words.reverse();
    words.join(" ")
}

/// `PrintFNumber`: one decimal, two below 1.0; zero and below as they are.
pub(super) fn print_fnumber(value: f64) -> String {
    match value {
        value if value > 0.0 && value < 1.0 => format!("{value:.2}"),
        value if value > 0.0 => format!("{value:.1}"),
        value => crate::number::perl(value),
    }
}

/// A dash before the last four digits, as `118-1861`.
pub(super) fn file_number(number: i64) -> String {
    let digits = number.to_string();
    match digits.len() {
        5.. if number >= 0 => {
            let (head, tail) = digits.split_at(digits.len() - 4);
            format!("{head}-{tail}")
        }
        _ => digits,
    }
}

/// A distance in metres, or `inf` past the largest code.
pub(super) fn focus_distance(metres: f64) -> String {
    if metres > 655.345 {
        "inf".into()
    } else {
        format!("{} m", perl(metres))
    }
}

/// `DecodeBits` without names: the set bit numbers across words of
/// `width` bits, or `(none)`.
pub(super) fn decode_bits(words: &[i64], width: u32) -> String {
    let set: Vec<String> = words
        .iter()
        .zip((0..).step_by(width as usize))
        .flat_map(|(&word, base)| {
            (0..width)
                .filter(move |bit| word >> bit & 1 != 0)
                .map(move |bit| (base + bit).to_string())
        })
        .collect();
    if set.is_empty() {
        "(none)".into()
    } else {
        set.join(",")
    }
}

/// `PrintParameter`: a sign on positive values; 16-bit values above
/// 0xfff0 are negative ones.
pub(super) fn print_parameter(value: i64) -> String {
    match value {
        0xfff1.. => (value - 0x10000).to_string(),
        1.. => format!("+{value}"),
        _ => value.to_string(),
    }
}

pub(super) fn plus_sign(value: i64) -> String {
    if value > 0 {
        format!("+{value}")
    } else {
        value.to_string()
    }
}

pub(super) fn compensation_display(value: f64) -> String {
    if value == 0.0 {
        return "0".into();
    }
    format!("{value:+.1}")
}

/// The bytes of a hex string, as Perl's `pack 'H*'`: an odd last digit
/// fills the high nibble.
fn pack_hex(hex: &str) -> String {
    hex.as_bytes()
        .chunks(2)
        .map(|pair| {
            let digit = |byte: u8| (byte as char).to_digit(16).unwrap_or(0) as u8;
            char::from(digit(pair[0]) << 4 | pair.get(1).map_or(0, |&low| digit(low)))
        })
        .collect()
}

/// FujiFilm's InternalSerialNumber: the body number in hex, then the date
/// of manufacture and 12 more characters.
pub(super) fn fuji_serial(value: &str) -> String {
    static SERIAL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?s)^(.*?\s*)([0-9a-fA-F]*)([0-9]{2})([0-9]{2})([0-9]{2})(.{12})\s*\x00*$")
            .expect("valid pattern")
    });
    static BODY: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\b(592D(?:3[0-9])+)").expect("valid pattern"));
    if let Some(parts) = SERIAL.captures(value) {
        let number = |index: usize| parts[index].parse::<u32>().unwrap_or(0);
        if (1..=12).contains(&number(4)) && (1..=31).contains(&number(5)) {
            let year = number(3) + if number(3) < 70 { 2000 } else { 1900 };
            return format!(
                "{}{} {year}:{}:{} {}",
                &parts[1],
                pack_hex(&parts[2]),
                &parts[4],
                &parts[5],
                &parts[6]
            );
        }
    }
    // a couple of models use a slightly different format
    BODY.replace(value, |body: &regex::Captures| {
        format!("{} ", pack_hex(&body[1]))
    })
    .into_owned()
}

#[cfg(test)]
mod tests {

    #[test]
    fn fuji_serials_unpack_the_body_number_and_date() {
        assert_eq!(
            fuji_serial("FPX20582698 592D313134360702198C0020100A84"),
            "FPX20582698 Y-1146 2007:02:19 8C0020100A84"
        );
        // no date: only the body number is unpacked
        assert_eq!(fuji_serial("FPX 592D3131 X"), "FPX Y-11  X");
    }
    use super::*;

    #[test]
    fn matches_the_reference() {
        assert_eq!(file_number(1181861), "118-1861");
        assert_eq!(file_number(1861), "1861");
        assert_eq!(focus_distance(5.46), "5.46 m");
        assert_eq!(focus_distance(655.35), "inf");
        assert_eq!(decode_bits(&[0], 16), "(none)");
        assert_eq!(decode_bits(&[5, 1], 16), "0,2,16");
        assert_eq!(print_parameter(1), "+1");
        assert_eq!(print_parameter(0xffff), "-1");
    }

    #[test]
    fn makes_the_reference_tiff_header() {
        let header = make_tiff_header(40, 30, 3, 16, 10);
        assert_eq!(header.len(), 0xcc);
        assert_eq!(&header[..10], b"II\x2a\0\x08\0\0\0\x0e\0");
        // StripByteCounts, then the BitsPerSample values at 0xb6
        assert_eq!(&header[0x76 + 8..0x76 + 12], 7200u32.to_le_bytes());
        assert_eq!(&header[0xb6..0xbc], [16, 0, 16, 0, 16, 0]);
    }

    #[test]
    fn decodes_bits_across_words_as_the_reference() {
        let names = [(0, "A"), (9, "B")];
        assert_eq!(word_bits(&"0 0 0".to_string(), 8, &names), "(none)");
        // word 1 holds 6: bits 1 and 2, numbers 9 and 10
        assert_eq!(word_bits(&"1 6".to_string(), 8, &names), "A, B, [10]");
    }
}
