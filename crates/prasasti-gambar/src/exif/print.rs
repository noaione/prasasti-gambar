//! The reference's print conversions for EXIF and GPS tags. The tables come
//! from tools/gen_exif_print.py; the Perl code they name is ported here.

use super::reference;
use crate::number::{general, is_float, perl};
use crate::{ByteOrder, Value};

/// What a lookup table prints for a value it does not list.
pub(super) enum Other {
    /// "Unknown (5)".
    Unknown,
    /// "Unknown (0x5)", for tags the reference prints in hex.
    Hex,
    /// The names of the set bits, as `DecodeBits`.
    Bits(&'static [(u32, &'static str)]),
    /// ComponentsConfiguration: each byte through the table.
    Components,
    /// DNG opcode lists: the name of each opcode.
    Opcodes,
}

pub(super) enum Print {
    Lookup(&'static [(&'static [u8], &'static str)], Other),
    /// One conversion per value, printed joined by "; ".
    List(&'static [Print]),
    /// The value as it is (dates are printed by the reader).
    Same,
    Printable,
    Version,
    Exposure,
    FNumber,
    CommaList,
    Fraction,
    MetersOrInf,
    Meters,
    Fixed1,
    Fixed1Mm,
    Celsius,
    Millimeters,
    LensInfo,
    Sfr,
    CfaPattern,
    Thousandths,
    TStop,
    GpsTimeStamp,
    Dms,
    LearningOptOut,
    CompositeExposureTimes,
    CfaPlaneColor,
    TimeCodes,
}

/// The printed value of an EXIF (or, with `gps`, GPS) tag, or `None` when
/// the reference prints it as it is.
pub(super) fn display(
    gps: bool,
    id: u16,
    name: &str,
    value: &Value,
    order: ByteOrder,
) -> Option<String> {
    let table = if gps { reference::GPS } else { reference::EXIF };
    let start = table.partition_point(|entry| entry.0 < id);
    let (_, _, print) = table[start..]
        .iter()
        .take_while(|entry| entry.0 == id)
        .find(|entry| entry.1 == name)?;
    apply(print, value, order)
}

/// The name, flags and forced TIFF type (0 for none) the reference's table
/// gives an unconditional tag of an EXIF (or, with `gps`, GPS) directory.
pub(super) fn named(gps: bool, id: u16) -> Option<(&'static str, u8, u16)> {
    let table = if gps {
        reference::GPS_NAMES
    } else {
        reference::EXIF_NAMES
    };
    let index = table.binary_search_by_key(&id, |entry| entry.0).ok()?;
    let (_, name, flags, kind) = table[index];
    Some((name, flags, kind))
}

/// Tags the reference shows only with unknown tags.
pub(super) const UNKNOWN: u8 = 1;
/// Tags the reference keeps as binary data.
pub(super) const BINARY: u8 = 2;

/// The value as the reference's Perl code sees it.
fn text(value: &Value) -> Vec<u8> {
    match value {
        Value::Text(text) => text.as_bytes().to_vec(),
        // a single unknown byte reads as a number
        Value::Bytes(bytes) if bytes.len() == 1 => bytes[0].to_string().into_bytes(),
        Value::Bytes(bytes) => bytes.clone(),
        Value::Float(number) => perl(*number).into_bytes(),
        Value::Rational(number) => perl(number.as_f64()).into_bytes(),
        Value::List(items) => items
            .iter()
            .map(|item| String::from_utf8_lossy(&text(item)).into_owned())
            .collect::<Vec<_>>()
            .join(" ")
            .into_bytes(),
        other => other.to_string().into_bytes(),
    }
}

/// Perl's numeric value of a string: its leading number, or zero.
fn numify(text: &str) -> f64 {
    let text = text.trim_start();
    let end = text
        .char_indices()
        .take_while(|&(index, char)| {
            char.is_ascii_digit()
                || char == '.'
                || (index == 0 && matches!(char, '+' | '-'))
                || (matches!(char, 'e' | 'E') && index > 0)
        })
        .last()
        .map_or(0, |(index, char)| index + char.len_utf8());
    let mut candidate = &text[..end];
    // back off to the longest prefix that parses, as "1e" or "1.2.3" end early
    while !candidate.is_empty() {
        if let Ok(number) = candidate.parse() {
            return number;
        }
        candidate = &candidate[..candidate.len() - 1];
    }
    0.0
}

fn apply(print: &Print, value: &Value, order: ByteOrder) -> Option<String> {
    let bytes = text(value);
    let shown = String::from_utf8_lossy(&bytes).into_owned();
    let number = || numify(&shown);
    Some(match print {
        Print::Lookup(table, other) => {
            if let Some((_, label)) = table.iter().find(|(key, _)| *key == bytes.as_slice()) {
                return Some((*label).into());
            }
            let found = |key: &str| {
                table
                    .iter()
                    .find(|(name, _)| *name == key.as_bytes())
                    .map(|(_, label)| *label)
            };
            match other {
                Other::Bits(names) => decode_bits(&shown, names),
                Other::Components => match value {
                    Value::Bytes(data) => data
                        .iter()
                        .map(|byte| {
                            let key = byte.to_string();
                            found(&key).map_or_else(|| format!("Err ({key})"), str::to_owned)
                        })
                        .collect::<Vec<_>>()
                        .join(", "),
                    _ => return None,
                },
                Other::Opcodes => match value {
                    Value::Bytes(data) => opcodes(data, |code| found(&code.to_string())),
                    _ => format!("Unknown ({shown})"),
                },
                Other::Hex => match shown.parse::<i64>() {
                    Ok(number) => format!("Unknown (0x{number:x})"),
                    Err(_) => format!("Unknown ({shown})"),
                },
                Other::Unknown => format!("Unknown ({shown})"),
            }
        }
        Print::List(prints) => shown
            .split_whitespace()
            .enumerate()
            .map(|(index, item)| {
                prints
                    .get(index)
                    .and_then(|print| apply(print, &Value::Text(item.into()), order))
                    .unwrap_or_else(|| item.into())
            })
            .collect::<Vec<_>>()
            .join("; "),
        Print::Same | Print::CfaPlaneColor => return None,
        Print::Printable => bytes
            .iter()
            .filter(|byte| **byte != 0)
            .map(|byte| {
                if (0x01..0x20).contains(byte) || *byte >= 0x7f {
                    '.'
                } else {
                    char::from(*byte)
                }
            })
            .collect(),
        Print::Version => shown.replace(' ', "."),
        Print::Exposure => {
            if is_float(&shown) {
                exposure(number())
            } else {
                shown
            }
        }
        Print::FNumber => {
            let value = number();
            if is_float(&shown) && value > 0.0 {
                if value < 1.0 {
                    format!("{value:.2}")
                } else {
                    format!("{value:.1}")
                }
            } else {
                shown
            }
        }
        Print::CommaList => shown.split_whitespace().collect::<Vec<_>>().join(", "),
        // Perl's sprintf("%+.3g") of an infinity
        Print::Fraction if shown == "inf" => "+Inf".into(),
        Print::Fraction => crate::makernotes::print_fraction(number()),
        Print::MetersOrInf if matches!(shown.as_str(), "inf" | "undef") => shown,
        Print::MetersOrInf | Print::Meters => format!("{shown} m"),
        Print::Fixed1 => format!("{:.1}", number()),
        Print::Fixed1Mm => format!("{:.1} mm", number()),
        Print::Celsius => format!("{shown} C"),
        Print::Millimeters => format!("{shown} mm"),
        Print::LensInfo => super::lens_info(&shown),
        Print::Sfr => match value {
            Value::Bytes(data) => sfr(data, order).unwrap_or(shown),
            _ => shown,
        },
        Print::CfaPattern => cfa_pattern(&shown),
        Print::Thousandths => perl((number() * 1000.0 + 0.5).trunc() / 1000.0),
        Print::TStop => shown
            .split_whitespace()
            .map(|item| format!("{:.2}", numify(item)))
            .collect::<Vec<_>>()
            .join("-"),
        Print::GpsTimeStamp => gps_time_stamp(&shown),
        Print::Dms => super::dms(number()),
        Print::LearningOptOut => learning_opt_out(&shown),
        Print::CompositeExposureTimes => match value {
            Value::Bytes(data) => composite_exposure_times(data, order),
            _ => shown,
        },
        Print::TimeCodes => match value {
            Value::Bytes(data) => time_codes(data),
            _ => shown,
        },
    })
}

/// The reference's PrintExposureTime.
pub(super) fn exposure(seconds: f64) -> String {
    if seconds > 0.0 && seconds < 0.25001 {
        format!("1/{}", (0.5 + seconds.recip()).trunc())
    } else {
        let rendered = format!("{seconds:.1}");
        rendered
            .strip_suffix(".0")
            .map_or(rendered.clone(), str::to_owned)
    }
}

/// The reference's DecodeBits over 32-bit words.
fn decode_bits(values: &str, names: &[(u32, &str)]) -> String {
    let mut set = Vec::new();
    for (word, value) in values.split_whitespace().enumerate() {
        let value = numify(value) as i64;
        for bit in 0..32 {
            if value & (1 << bit) != 0 {
                let number = bit + 32 * word as u32;
                set.push(
                    names
                        .iter()
                        .find(|(index, _)| *index == number)
                        .map_or_else(|| format!("[{number}]"), |(_, name)| (*name).into()),
                );
            }
        }
    }
    if set.is_empty() {
        "(none)".into()
    } else {
        set.join(", ")
    }
}

/// The reference's PrintOpcode.
fn opcodes<'n>(data: &[u8], name: impl Fn(u32) -> Option<&'n str>) -> String {
    if data.len() <= 4 {
        return String::new();
    }
    let word = |at: usize| u32::from_be_bytes(data[at..at + 4].try_into().expect("4 bytes"));
    let mut names = Vec::new();
    let mut at = 4;
    for _ in 0..word(0) {
        if at + 16 > data.len() {
            names.push("<err>".to_owned());
            break;
        }
        let code = word(at);
        names.push(name(code).map_or_else(|| format!("[opcode {code}]"), str::to_owned));
        at += 16 + word(at + 12) as usize;
    }
    names.join(", ")
}

/// The reference's PrintSFR: column names, then rational rows.
fn sfr(data: &[u8], order: ByteOrder) -> Option<String> {
    if data.len() <= 4 {
        return None;
    }
    let columns = usize::from(order.u16(data));
    let rows = usize::from(order.u16(&data[2..]));
    let names: Vec<&[u8]> = data[4..].splitn(columns + 1, |byte| *byte == 0).collect();
    let at = data.len().checked_sub(8 * columns * rows)?;
    if names.len() != columns + 1 || at < 4 {
        return None;
    }
    let printed = (0..columns).map(|column| {
        let values = (0..rows).map(|row| {
            let start = at + 8 * (column + row * columns);
            let numerator = order.u32(&data[start..]);
            let denominator = order.u32(&data[start + 4..]);
            rational(numerator, denominator)
        });
        format!(
            "{}={}",
            String::from_utf8_lossy(names[column]),
            values.collect::<Vec<_>>().join(",")
        )
    });
    Some(printed.collect::<Vec<_>>().join("; "))
}

/// An unsigned rational as the reference's GetRational64u prints it.
fn rational(numerator: u32, denominator: u32) -> String {
    if denominator == 0 {
        return if numerator == 0 { "undef" } else { "inf" }.into();
    }
    general(f64::from(numerator) / f64::from(denominator), 10)
}

/// The reference's PrintCFAPattern over "columns rows colours...".
fn cfa_pattern(value: &str) -> String {
    const COLOURS: [&str; 7] = ["Red", "Green", "Blue", "Cyan", "Magenta", "Yellow", "White"];
    let items: Vec<usize> = value
        .split_whitespace()
        .map(|item| numify(item) as usize)
        .collect();
    if items.len() < 2 {
        return "<truncated data>".into();
    }
    let (columns, rows) = (items[0], items[1]);
    if columns == 0 || rows == 0 {
        return "<zero pattern size>".into();
    }
    let end = 2 + columns * rows;
    if end > items.len() {
        return "<invalid pattern size>".into();
    }
    let mut text = String::from("[");
    let mut at = 2;
    loop {
        text += COLOURS.get(items[at]).copied().unwrap_or("Unknown");
        at += 1;
        if at >= end {
            break;
        }
        text += if (at - 2) % columns == 0 { "][" } else { "," };
    }
    text + "]"
}

/// The reference's PrintTimeStamp: seconds rounded to microseconds.
fn gps_time_stamp(value: &str) -> String {
    let Some((head, seconds)) = value.rsplit_once(':') else {
        return value.into();
    };
    let fractional = seconds.len() > 3
        && seconds.as_bytes()[..2].iter().all(u8::is_ascii_digit)
        && seconds.as_bytes()[2] == b'.'
        && seconds[3..].bytes().all(|byte| byte.is_ascii_digit());
    if !fractional {
        return value.into();
    }
    let rounded = (numify(seconds) * 1_000_000.0 + 0.5).trunc() / 1_000_000.0;
    let printed = perl(rounded);
    if rounded < 10.0 {
        format!("{head}:0{printed}")
    } else {
        format!("{head}:{printed}")
    }
}

fn learning_opt_out(value: &str) -> String {
    const USE: [&str; 5] = [
        "All / Individual Usage Not Specified",
        "Non-Generative AI/ML Training",
        "Generative AI/ML Training",
        "Data Mining",
        "Input to Foundation Model (Trained AI/ML Model)",
    ];
    const INDICATION: [&str; 3] = ["Opt-out", "Opt-in", "Unspecified"];
    value
        .split_whitespace()
        .enumerate()
        .skip(1)
        .map(|(index, item)| {
            let table: &[&str] = if index % 2 == 1 { &USE } else { &INDICATION };
            item.parse::<usize>()
                .ok()
                .and_then(|number| table.get(number))
                .map_or_else(|| format!("Unknown({item})"), |label| (*label).into())
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// The reference's RawConv and PrintConv for CompositeImageExposureTimes:
/// rationals, with the sequence counts at bytes 56 and 58 as shorts.
fn composite_exposure_times(data: &[u8], order: ByteOrder) -> String {
    let mut values = Vec::new();
    let mut at = 0;
    loop {
        if at == 56 || at == 58 {
            if at + 2 > data.len() {
                break;
            }
            values.push(order.u16(&data[at..]).to_string());
            at += 2;
        } else {
            if at + 8 > data.len() {
                break;
            }
            let value = rational(order.u32(&data[at..]), order.u32(&data[at + 4..]));
            values.push(if is_float(&value) {
                exposure(numify(&value))
            } else {
                value
            });
            at += 8;
        }
    }
    values.join(" ")
}

/// The reference's PrintConv for the SMPTE time codes of CinemaDNG.
fn time_codes(data: &[u8]) -> String {
    data.as_chunks::<8>()
        .0
        .iter()
        .map(|code| {
            let mut text = format!(
                "{:02x}:{:02x}:{:02x}.{:02x}",
                code[3] & 0x3f,
                code[2] & 0x7f,
                code[1] & 0x7f,
                code[0] & 0x3f
            );
            if code[3] & 0x80 != 0 {
                let zone = code[7] & 0x3f;
                // the zone byte is BCD when its hex digits are decimal
                let bcd = format!("{zone:02x}").parse::<u32>().ok();
                let offset = match bcd {
                    Some(bcd) if bcd < 26 => {
                        Some(f64::from(if bcd < 13 { 0 } else { 26 }) - f64::from(bcd))
                    }
                    Some(32) => Some(12.75),
                    Some(28..=31) => Some(0.0),
                    Some(_) => None,
                    None if zone < 0x20 => {
                        Some(f64::from(if zone < 0x10 { 10 } else { 20 }) - f64::from(zone) - 0.5)
                    }
                    None => {
                        Some(f64::from(if zone < 0x30 { 53 } else { 63 }) - f64::from(zone) + 0.5)
                    }
                };
                if code[7] & 0x80 != 0 {
                    // a Modified Julian Date with UTC time
                    let day: f64 = format!("{:x}{:02x}{:02x}", code[6], code[5], code[4])
                        .parse()
                        .unwrap_or(0.0);
                    let parts: Vec<f64> = text.split([':', '.']).map(numify).collect();
                    let frame = text.rsplit('.').next().unwrap_or_default().to_owned();
                    let seconds = (day - 40587.0) * 86400.0
                        + ((parts[0] + offset.unwrap_or(0.0)) * 60.0 + parts[1]) * 60.0
                        + parts[2];
                    let date = crate::number::unix_time(seconds);
                    text = format!(
                        "{}-{}-{}T{}.{frame}",
                        &date[..4],
                        &date[5..7],
                        &date[8..10],
                        &date[11..]
                    );
                } else {
                    let mut year = format!("{:02x}", code[6]).parse::<i32>().unwrap_or(0) + 1900;
                    if year < 1970 {
                        year += 100;
                    }
                    text = format!("{year}-{:02x}-{:02x}T{text}", code[5], code[4]);
                }
                if let Some(offset) = offset {
                    text += &zone_string(offset * 60.0);
                }
            }
            text
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The reference's TimeZoneString for an offset in minutes.
fn zone_string(minutes: f64) -> String {
    let sign = if minutes < 0.0 { '-' } else { '+' };
    let minutes = minutes.abs();
    let hours = (minutes / 60.0).trunc();
    format!("{sign}{hours:02}:{:02}", (minutes - hours * 60.0) as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prints_like_the_reference() {
        assert_eq!(exposure(1.0 / 966.6), "1/967");
        assert_eq!(exposure(0.3), "0.3");
        assert_eq!(exposure(2.0), "2");
        assert_eq!(decode_bits("5", &[(0, "a")]), "a, [2]");
        assert_eq!(decode_bits("0", &[]), "(none)");
        assert_eq!(cfa_pattern("2 2 0 1 1 2"), "[Red,Green][Green,Blue]");
        assert_eq!(gps_time_stamp("12:34:05.1234567"), "12:34:05.123457");
        assert_eq!(gps_time_stamp("12:34:5.12"), "12:34:5.12");
        assert_eq!(
            learning_opt_out("2 1 0 2 1"),
            "Non-Generative AI/ML Training; Opt-out; Generative AI/ML Training; Opt-in"
        );
        assert_eq!(numify("undef"), 0.0);
        assert_eq!(numify("-1.5e3x"), -1500.0);
    }
}
