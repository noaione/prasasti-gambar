//! Rust ports of the reference's conversion snippets. `gen_makernotes.py`
//! maps each snippet's source text to one of these through its `PORTS`.

use super::table::Facts;
use crate::Value;
use crate::number::{general, perl};

fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Text(text) => text.trim().parse().ok(),
        other => other.as_f64(),
    }
}

fn float(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() < 9e15 {
        Value::Signed(value as i64)
    } else {
        Value::Float(value)
    }
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Text(text) => !(text.is_empty() || text == "0"),
        Value::List(items) => !items.is_empty(),
        other => other.as_f64().is_none_or(|value| value != 0.0),
    }
}

pub(super) fn nonzero(value: &Value, _: &Facts) -> Option<Value> {
    truthy(value).then(|| value.clone())
}

pub(super) fn exposure_time(value: &Value, _: &Facts) -> Option<Value> {
    Some(crate::xmp::print_exposure_time(number(value)?).into())
}

pub(super) fn sprintf_2g(value: &Value, _: &Facts) -> Option<Value> {
    Some(general(number(value)?, 2).into())
}

pub(super) fn sprintf_0f(value: &Value, _: &Facts) -> Option<Value> {
    Some(format!("{:.0}", number(value)?).into())
}

pub(super) fn sprintf_2f(value: &Value, _: &Facts) -> Option<Value> {
    Some(format!("{:.2}", number(value)?).into())
}

/// `s/(\d+)(\d{4})/$1-$2/`: a dash before the last four digits.
pub(super) fn file_number(value: &Value, _: &Facts) -> Option<Value> {
    let text = value.to_string();
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    if digits < 5 {
        return Some(text.into());
    }
    let start = text.len() - text.trim_start_matches(|c: char| !c.is_ascii_digit()).len();
    let split = start + digits - 4;
    Some(format!("{}-{}", &text[..split], &text[split..]).into())
}

pub(super) fn serial_10(value: &Value, _: &Facts) -> Option<Value> {
    Some(format!("{:010}", number(value)? as u64).into())
}

pub(super) fn serial_6(value: &Value, _: &Facts) -> Option<Value> {
    Some(format!("{:06}", number(value)? as u64).into())
}

pub(super) fn focus_distance(value: &Value, _: &Facts) -> Option<Value> {
    let distance = number(value)?;
    Some(if distance > 655.345 {
        "inf".into()
    } else {
        format!("{} m", perl(distance)).into()
    })
}

/// `DecodeBits($val, undef, 16)`: the set bit numbers of each 16-bit word,
/// or `(none)`.
pub(super) fn decode_bits_16(value: &Value, _: &Facts) -> Option<Value> {
    let words: Vec<u64> = match value {
        Value::List(items) => items
            .iter()
            .map(|item| number(item).unwrap_or(0.0) as i64 as u64)
            .collect(),
        other => vec![number(other)? as i64 as u64],
    };
    let bits: Vec<String> = words
        .iter()
        .enumerate()
        .flat_map(|(word, bits)| {
            (0..16)
                .filter(move |bit| bits >> bit & 1 != 0)
                .map(move |bit| (word * 16 + bit).to_string())
        })
        .collect();
    Some(if bits.is_empty() {
        "(none)".into()
    } else {
        bits.join(",").into()
    })
}

/// `PrintParameter`: a plus sign on positive values, and 16-bit values
/// above 0xfff0 read as negative.
pub(super) fn print_parameter(value: &Value, _: &Facts) -> Option<Value> {
    let number = number(value)?;
    Some(if number > 65520.0 {
        float(number - 65536.0)
    } else if number > 0.0 {
        format!("+{value}").into()
    } else {
        value.clone()
    })
}

pub(super) fn plus_sign(value: &Value, _: &Facts) -> Option<Value> {
    Some(if number(value)? > 0.0 {
        format!("+{value}").into()
    } else {
        value.clone()
    })
}

pub(super) fn sprintf_2f_mm(value: &Value, _: &Facts) -> Option<Value> {
    Some(format!("{:.2} mm", number(value)?).into())
}

/// Canon's EV code: 1/32 steps, with 0x0c and 0x14 meaning thirds.
fn canon_ev(value: f64) -> f64 {
    let sign = if value < 0.0 { -1.0 } else { 1.0 };
    let value = value.abs() as i64;
    let fraction = match value & 0x1f {
        0x0c => 32.0 / 3.0,
        0x14 => 64.0 / 3.0,
        other => other as f64,
    };
    sign * ((value & !0x1f) as f64 + fraction) / 32.0
}

pub(super) fn canon_aperture(value: &Value, _: &Facts) -> Option<Value> {
    Some(float((canon_ev(number(value)?) * 2f64.ln() / 2.0).exp()))
}

pub(super) fn canon_exposure(value: &Value, _: &Facts) -> Option<Value> {
    Some(float((-canon_ev(number(value)?) * 2f64.ln()).exp()))
}

pub(super) fn canon_exposure_20d(value: &Value, _: &Facts) -> Option<Value> {
    Some(float(
        (-canon_ev(number(value)?) * 2f64.ln()).exp() * 1000.0 / 32.0,
    ))
}

pub(super) fn canon_auto_iso(value: &Value, _: &Facts) -> Option<Value> {
    Some(float((number(value)? / 32.0 * 2f64.ln()).exp() * 100.0))
}

pub(super) fn canon_base_iso(value: &Value, _: &Facts) -> Option<Value> {
    Some(float(
        (number(value)? / 32.0 * 2f64.ln()).exp() * 100.0 / 32.0,
    ))
}

pub(super) fn canon_camera_iso(value: &Value, _: &Facts) -> Option<Value> {
    let code = number(value)? as i64;
    if code == 0x7fff {
        return None;
    }
    if code & 0x4000 != 0 {
        return Some(Value::Signed(code & 0x3fff));
    }
    Some(match code {
        0 => "n/a".into(),
        14 => "Auto High".into(),
        15 => "Auto".into(),
        16 => Value::Signed(50),
        17 => Value::Signed(100),
        18 => Value::Signed(200),
        19 => Value::Signed(400),
        20 => Value::Signed(800),
        _ => format!("Unknown ({code})").into(),
    })
}

pub(super) fn canon_self_timer(value: &Value, _: &Facts) -> Option<Value> {
    let code = number(value)? as i64;
    if code == 0 {
        return Some("Off".into());
    }
    let custom = if code & 0x4000 != 0 { ", Custom" } else { "" };
    Some(format!("{} s{custom}", perl((code & 0xfff) as f64 / 10.0)).into())
}

pub(super) fn canon_optical_zoom(value: &Value, _: &Facts) -> Option<Value> {
    Some(if number(value)? == 8.0 {
        "n/a".into()
    } else {
        value.clone()
    })
}

pub(super) fn canon_target_exposure(value: &Value, facts: &Facts) -> Option<Value> {
    let code = number(value)?;
    let camera = ["EOS", "PowerShot", "IXUS", "IXY"]
        .iter()
        .any(|name| facts.model.contains(name));
    (code > -1000.0 && (code != 0.0 || camera)).then(|| value.clone())
}

/// `FindFirmVer` without a lookup: the first firmware version string and
/// its offset, or `undef`.
pub(super) fn canon_firmware(value: &Value, _: &Facts) -> Option<Value> {
    static VERSION: std::sync::LazyLock<regex::bytes::Regex> = std::sync::LazyLock::new(|| {
        regex::bytes::Regex::new(r"(?-u)(\d+\.\d+\.\d+)[ \x00]([0-9A-F]{2}(?:[.(][.)a-zA-Z0-9]+)?)")
            .expect("valid pattern")
    });
    let Value::Bytes(bytes) = value else {
        return None;
    };
    let found = VERSION.captures(bytes)?;
    let version = found.get(1)?;
    Some(
        format!(
            "{} {} at offset 0x{:x}",
            String::from_utf8_lossy(version.as_bytes()),
            String::from_utf8_lossy(&found[2]),
            version.start()
        )
        .into(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const FACTS: Facts = Facts { model: "" };

    #[test]
    fn ports_match_the_reference() {
        assert_eq!(
            file_number(&Value::Unsigned(1181861), &FACTS),
            Some("118-1861".into())
        );
        assert_eq!(
            serial_10(&Value::Unsigned(560018150), &FACTS),
            Some("0560018150".into())
        );
        assert_eq!(
            focus_distance(&Value::Float(5.46), &FACTS),
            Some("5.46 m".into())
        );
        assert_eq!(
            focus_distance(&Value::Float(655.35), &FACTS),
            Some("inf".into())
        );
        assert_eq!(
            decode_bits_16(&Value::List(vec![Value::Signed(0)]), &FACTS),
            Some("(none)".into())
        );
        assert_eq!(
            decode_bits_16(&Value::List(vec![Value::Signed(5)]), &FACTS),
            Some("0,2".into())
        );
        assert_eq!(nonzero(&Value::Signed(0), &FACTS), None);
        assert_eq!(
            canon_aperture(&Value::Signed(128), &FACTS),
            Some(Value::Signed(4))
        );
        assert_eq!(
            print_parameter(&Value::Signed(1), &FACTS),
            Some("+1".into())
        );
    }
}
