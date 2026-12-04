//! Conversions several vendors share, ported from the reference.

use crate::Value;

pub(super) fn integers(value: &Value) -> Vec<i64> {
    match value {
        Value::List(items) => items.iter().filter_map(super::int).collect(),
        item => super::int(item).into_iter().collect(),
    }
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
