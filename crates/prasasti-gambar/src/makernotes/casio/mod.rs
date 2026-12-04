//! Casio maker notes.

mod tables;

pub(super) use tables::read;

use super::convert::numbers;
use crate::Value;
use crate::number::general;

/// Millimetres as metres, or `inf` for the codes past the last distance.
fn object_distance(code: i64) -> Value {
    if code >= 0x2000_0000 {
        Value::Text("inf".into())
    } else {
        Value::Float(code as f64 / 1000.0)
    }
}

fn metres(distance: &Value) -> String {
    match distance {
        Value::Text(text) if text == "inf" => text.clone(),
        distance => format!("{distance} m"),
    }
}

/// The AF point as fractions of the image width and height.
fn af_point_position(value: &Value) -> String {
    match numbers(value)[..] {
        [x, width, y, height, ..] if x != 65535.0 && width != 0.0 && height != 0.0 => {
            format!("{} {}", general(x / width, 2), general(y / height, 2))
        }
        _ => "n/a".into(),
    }
}

/// `YYMM\0\0DDHH\0\0MM` digits as a date, with the seconds that some
/// models add; anything else as `Unknown`.
fn firmware_date(bytes: &[u8], seconds: bool) -> String {
    let digits = |range: std::ops::Range<usize>| {
        bytes
            .get(range)
            .filter(|part| part.iter().all(u8::is_ascii_digit))
            .map(|part| String::from_utf8_lossy(part).into_owned())
    };
    let tail = if seconds {
        &bytes[bytes.len().min(16)..]
    } else {
        &bytes[bytes.len().min(14)..]
    };
    let separators = [4..6, 10..12]
        .iter()
        .all(|range| bytes.get(range.clone()) == Some(b"\0\0"));
    if bytes.len() == 18
        && separators
        && tail.iter().all(|&byte| byte == 0)
        && let (Some(year), Some(month), Some(day), Some(hour), Some(minute)) = (
            digits(0..2),
            digits(2..4),
            digits(6..8),
            digits(8..10),
            digits(12..14),
        )
    {
        let year: u32 = year.parse().unwrap_or_default();
        let year = year + if year < 70 { 2000 } else { 1900 };
        let mut date = format!("{year}:{month}:{day} {hour}:{minute}");
        if seconds && let Some(second) = digits(14..16) {
            date = format!("{date}:{second}");
        }
        return date;
    }
    let shown = String::from_utf8_lossy(bytes).replace('\0', ".");
    format!("Unknown ({})", shown.trim_end_matches('.'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_like_the_reference() {
        assert_eq!(metres(&object_distance(1000)), "1 m");
        assert_eq!(metres(&object_distance(0x2000_0000)), "inf");
        let position = Value::List([176, 352, 120, 240].map(Value::Unsigned).to_vec());
        assert_eq!(af_point_position(&position), "0.5 0.5");
        assert_eq!(
            firmware_date(b"0302\0\x002809\0\x0045\0\0\0\0", false),
            "2003:02:28 09:45"
        );
        assert_eq!(
            firmware_date(b"0302\0\x002809\0\x004512\0\0", true),
            "2003:02:28 09:45:12"
        );
        assert_eq!(firmware_date(b"abc", false), "Unknown (abc)");
    }
}
