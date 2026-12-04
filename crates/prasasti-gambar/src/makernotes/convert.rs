//! Conversions several vendors share, ported from the reference.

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

pub(super) fn print_fraction(value: f64) -> String {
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

#[cfg(test)]
mod tests {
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
}
