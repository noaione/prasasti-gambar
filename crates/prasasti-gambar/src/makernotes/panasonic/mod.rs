//! Panasonic maker notes.

mod tables;

pub(super) use tables::read;

use std::sync::LazyLock;

use regex::Regex;

/// The reference's `unpack "H4H2H2H2H2H2H2"` date: BCD digits as
/// "YYYY:MM:DD HH:MM:SS.ss".
fn packed_time(bytes: &[u8]) -> String {
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    let part = |range: std::ops::Range<usize>| hex.get(range).unwrap_or("");
    format!(
        "{}:{}:{} {}:{}:{}.{}",
        part(0..4),
        part(4..6),
        part(6..8),
        part(8..10),
        part(10..12),
        part(12..14),
        part(14..16)
    )
}

/// AFPointPosition's print: each coordinate with two significant digits.
fn af_point_position(value: &str) -> String {
    if value == "16777216 16777216" {
        return "none".into();
    }
    if value.starts_with("4194303.9") {
        return "n/a".into();
    }
    value
        .split_whitespace()
        .take(2)
        .map(|part| crate::number::general(crate::number::numify(part), 2))
        .collect::<Vec<_>>()
        .join(" ")
}

fn firmware_version(bytes: &[u8]) -> String {
    if bytes.iter().any(|&byte| byte <= b'/') {
        return bytes
            .iter()
            .map(u8::to_string)
            .collect::<Vec<_>>()
            .join(" ");
    }
    String::from_utf8_lossy(bytes).into_owned()
}

fn serial_number(value: &str) -> String {
    static SERIAL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^([A-Z][0-9A-Z]{2})([0-9]{2})([0-9]{2})([0-9]{2})([0-9]{4})")
            .expect("Panasonic serial number pattern")
    });
    let Some(captures) = SERIAL.captures(value) else {
        return value.to_owned();
    };
    let year: u32 = captures[2].parse().expect("two digits");
    let year = year + if year < 70 { 2000 } else { 1900 };
    format!(
        "({}) {year}:{}:{} no. {}",
        &captures[1], &captures[3], &captures[4], &captures[5]
    )
}

fn elapsed_time(seconds: f64) -> String {
    let days = (seconds / 86_400.0) as u64;
    let hundredths = ((seconds % 86_400.0) * 100.0).round() as u64;
    let hours = hundredths / 360_000;
    let minutes = hundredths / 6_000 % 60;
    let seconds = hundredths / 100 % 60;
    let fraction = hundredths % 100;
    let clock = format!("{hours:02}:{minutes:02}:{seconds:02}.{fraction:02}");
    if days == 0 {
        return clock;
    }
    format!("{days} days {clock}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_panasonic_values() {
        assert_eq!(firmware_version(&[0, 1, 0, 8]), "0 1 0 8");
        assert_eq!(firmware_version(b"ABCD"), "ABCD");
        assert_eq!(serial_number("S009907190102"), "(S00) 1999:07:19 no. 0102");
        assert_eq!(serial_number("unknown"), "unknown");
        assert_eq!(elapsed_time(90_061.99), "1 days 01:01:01.99");
    }
}
