//! Canon maker notes: an IFD whose offsets count from the TIFF header.

mod tables;

use std::f64::consts::LN_2;
use std::sync::LazyLock;

use super::{Tags, entries};
use crate::number::perl;
use crate::{ByteOrder, Value};

/// What the generated readers see while reading one maker note.
pub(super) struct Context<'a> {
    model: &'a str,
    state: tables::State,
}

pub(super) fn read(data: &[u8], at: u64, order: ByteOrder, model: &str, out: &mut Tags) {
    let mut cx = Context {
        model,
        state: tables::State::default(),
    };
    for entry in entries(data, at, order) {
        tables::main(&entry, &mut cx, out);
    }
}

/// Canon's EV code: 1/32 steps, where 0x0c and 0x14 mean thirds.
fn ev(code: f64) -> f64 {
    let magnitude = code.abs() as i64;
    let fraction = match magnitude & 0x1f {
        0x0c => 32.0 / 3.0,
        0x14 => 64.0 / 3.0,
        other => other as f64,
    };
    code.signum() * ((magnitude & !0x1f) as f64 + fraction) / 32.0
}

fn aperture(code: f64) -> f64 {
    (ev(code) * LN_2 / 2.0).exp()
}

fn exposure(code: f64) -> f64 {
    (-ev(code) * LN_2).exp()
}

fn iso(code: f64) -> f64 {
    (code / 32.0 * LN_2).exp() * 100.0
}

fn camera_iso(code: i64) -> Option<Value> {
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

fn self_timer(code: i64) -> String {
    if code == 0 {
        return "Off".into();
    }
    let custom = if code & 0x4000 != 0 { ", Custom" } else { "" };
    format!("{} s{custom}", perl((code & 0xfff) as f64 / 10.0))
}

fn optical_zoom(code: i64) -> String {
    if code == 8 {
        "n/a".into()
    } else {
        code.to_string()
    }
}

/// Whether a target exposure time is a real one: zero only counts on
/// cameras that write it.
fn target_exposure_known(code: i64, model: &str) -> bool {
    let writes_zero = ["EOS", "PowerShot", "IXUS", "IXY"]
        .iter()
        .any(|name| model.contains(name));
    code > -1000 && (code != 0 || writes_zero)
}

/// The first firmware version string and its offset.
fn firmware(data: &[u8]) -> Option<String> {
    static VERSION: LazyLock<regex::bytes::Regex> = LazyLock::new(|| {
        regex::bytes::Regex::new(r"(?-u)(\d+\.\d+\.\d+)[ \x00]([0-9A-F]{2}(?:[.(][.)a-zA-Z0-9]+)?)")
            .expect("valid pattern")
    });
    let found = VERSION.captures(data)?;
    let version = found.get(1)?;
    Some(format!(
        "{} {} at offset 0x{:x}",
        String::from_utf8_lossy(version.as_bytes()),
        String::from_utf8_lossy(&found[2]),
        version.start()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_like_the_reference() {
        assert_eq!(aperture(128.0), 4.0);
        assert_eq!(ev(-0x2c as f64), -(1.0 + 1.0 / 3.0));
        assert_eq!(self_timer(0), "Off");
        assert_eq!(self_timer(0x4000 | 100), "10 s, Custom");
        assert_eq!(camera_iso(0), Some("n/a".into()));
        assert!(target_exposure_known(0, "Canon PowerShot S30"));
        assert!(!target_exposure_known(0, "Canon DC10"));
        assert_eq!(
            firmware(b"x1.1.1 00(1)"),
            Some("1.1.1 00(1) at offset 0x1".into())
        );
    }
}
