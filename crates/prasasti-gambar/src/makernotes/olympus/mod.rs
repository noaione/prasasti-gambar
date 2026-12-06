//! Olympus maker notes.

mod tables;

use std::sync::LazyLock;

use regex::Regex;

use super::convert::integers;
use super::detect::Table;
use super::{Layout, Tags, bits, int, label};
use crate::Value;
use crate::number::perl;

pub(super) fn read(
    table: Table,
    data: &[u8],
    at: u64,
    layout: &Layout,
    model: &str,
    out: &mut Tags,
) {
    tables::read(table, data, at, layout, model, out);
    let tags = &mut out.output.tags[out.first..];
    // The camera type follows Quality in the IFD.
    let camera_type = tags
        .iter()
        .rev()
        .find(|tag| tag.name() == "CameraType")
        .map(|tag| tag.raw_value().to_string())
        .unwrap_or_default();
    for tag in tags.iter_mut().filter(|tag| tag.name() == "Quality") {
        if let Some(value) = int(tag.raw_value()) {
            tag.set_print(quality(value, &camera_type));
        }
    }
}

fn quality(value: i64, camera: &str) -> String {
    static EARLY: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(SX|D4322)").expect("Olympus camera pattern"));
    static EXCEPTION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^SX151\b").expect("Olympus camera exception"));
    let name = if EARLY.is_match(camera) && !EXCEPTION.is_match(camera) {
        match value {
            0 => Some("SQ (Low)"),
            1 => Some("HQ (Normal)"),
            2 => Some("SHQ (Fine)"),
            6 => Some("RAW"),
            _ => None,
        }
    } else {
        match value {
            1 => Some("SQ (Low)"),
            2 => Some("HQ (Normal)"),
            3 => Some("SHQ (Fine)"),
            4 => Some("RAW"),
            5 => Some("Medium-Fine"),
            6 => Some("Small-Fine"),
            33 => Some("Uncompressed"),
            _ => None,
        }
    };
    label(name, value)
}

fn text_info(data: &[u8], camera_type: fn(&str) -> Option<&'static str>, out: &mut Tags) {
    static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\[[^\]\r\n]*\]|([\w#-]+)=").expect("Olympus text info tokens")
    });
    let data = String::from_utf8_lossy(data);
    let mut tokens = TOKEN.captures_iter(&data).peekable();
    while let Some(token) = tokens.next() {
        let Some(key) = token.get(1) else { continue };
        let start = token.get(0).expect("whole match").end();
        let end = tokens
            .peek()
            .map_or(data.len(), |next| next.get(0).expect("whole match").start());
        let value = data[start..end]
            .split(['\r', '\n', '\0'])
            .next()
            .unwrap_or_default()
            .trim_end();
        if value.is_empty() {
            continue;
        }
        if key.as_str() == "Type" {
            out.add("CameraType", value)
                .set_print(label(camera_type(value), value));
        } else {
            let mut name = key.as_str().to_owned();
            if let Some(first) = name.get_mut(..1) {
                first.make_ascii_uppercase();
            }
            out.add(&name, value);
        }
    }
}

fn orientation(mode: i64) -> String {
    let name = match mode {
        0 => Some("(none)"),
        1 => Some("Left to Right"),
        2 => Some("Right to Left"),
        3 => Some("Bottom to Top"),
        4 => Some("Top to Bottom"),
        _ => None,
    };
    label(name, mode)
}

fn special_mode(value: &Value) -> String {
    let words = integers(value);
    let [mode, sequence, direction, ..] = words.as_slice() else {
        return value.to_string();
    };
    let name = match mode {
        0 => Some("Normal"),
        2 => Some("Fast"),
        3 => Some("Panorama"),
        _ => None,
    };
    format!(
        "{}, Sequence: {sequence}, Panorama: {}",
        label(name, mode),
        orientation(*direction)
    )
}

fn zoom_display(value: f64) -> String {
    let mut zoom = perl(value);
    if !zoom.contains('.') {
        zoom.push_str(".0");
    }
    zoom
}

fn balance(value: &Value) -> f64 {
    integers(value).first().copied().unwrap_or_default() as f64 / 256.0
}

fn firmware_version(value: i64) -> String {
    let mut version = format!("{value:x}");
    if version.len() >= 3 {
        version.insert(version.len() - 3, '.');
    }
    version
}

fn lens_id(value: &Value, lens: bool) -> String {
    let words = integers(value);
    let get = |index: usize| words.get(index).copied().unwrap_or_default();
    let mut id = format!("{:x} {:02x}", get(0), get(2));
    if lens {
        id.push_str(&format!(" {:02x}", get(3)));
    }
    id
}

fn aperture(value: f64) -> f64 {
    if value == 0.0 {
        0.0
    } else {
        std::f64::consts::SQRT_2.powf(value / 256.0)
    }
}

fn af_areas(value: &Value) -> String {
    let points: Vec<_> = integers(value)
        .into_iter()
        .filter(|&word| word != 0)
        .map(|word| {
            let prefix = match word {
                0x36794285 => "Left ",
                0x79798585 => "Center ",
                0xbd79c985 => "Right ",
                _ => "",
            };
            let [x, y, right, bottom] = (word as u32).to_be_bytes();
            format!("{prefix}({x},{y})-({right},{bottom})")
        })
        .collect();
    if points.is_empty() {
        "none".into()
    } else {
        points.join(", ")
    }
}

fn setting_range(value: &Value, relative: bool) -> String {
    let words = integers(value);
    let [setting, min, max, ..] = words.as_slice() else {
        return value.to_string();
    };
    if relative {
        format!("CS{} (min CS0, max CS{})", setting - min, max - min)
    } else {
        format!("{setting} (min {min}, max {max})")
    }
}

fn gradation(value: &Value) -> String {
    let words = integers(value);
    let [a, b, c, ..] = words.as_slice() else {
        return value.to_string();
    };
    let name = match (a, b, c) {
        (-1, -1, 1) => Some("Low Key"),
        (0, -1, 1) => Some("Normal"),
        (1, -1, 1) => Some("High Key"),
        (0, 0, 0) => Some("n/a"),
        _ => None,
    };
    let mut result = label(name, format!("{a} {b} {c}"));
    if let Some(choice) = words.get(3) {
        let name = match choice {
            0 => Some("User-Selected"),
            1 => Some("Auto-Override"),
            _ => None,
        };
        result.push_str("; ");
        result.push_str(&label(name, choice));
    }
    result
}

fn drive_display(value: &Value) -> String {
    let words = integers(value);
    let mode = words.first().copied().unwrap_or_default();
    let name = match (
        mode,
        words.get(2),
        words.get(5).copied().unwrap_or_default(),
    ) {
        (5, Some(mask), _) => format!(
            "{} Bracketing",
            bits(
                *mask,
                &[
                    (0, "AE"),
                    (1, "WB"),
                    (2, "FL"),
                    (3, "MF"),
                    (4, "ISO"),
                    (5, "AE Auto"),
                    (6, "Focus")
                ]
            )
            .replace(", ", "+")
        ),
        (_, _, modern) if modern != 0 => {
            let name = match modern {
                0x01 | 0x11 | 0x21 => Some("Single Shot"),
                0x02 | 0x12 | 0x22 => Some("Sequential L"),
                0x03 | 0x13 | 0x23 => Some("Sequential H"),
                0x07 | 0x17 | 0x27 => Some("Sequential"),
                0x14 | 0x25 => Some("Self-Timer 12 sec"),
                0x15 | 0x24 => Some("Self-Timer 2 sec"),
                0x16 | 0x26 => Some("Custom Self-Timer"),
                0x28 => Some("Sequential SH1"),
                0x29 => Some("Sequential SH2"),
                0x30 => Some("HighRes Shot"),
                0x41 => Some("ProCap H"),
                0x42 => Some("ProCap L"),
                0x43 => Some("ProCap"),
                0x48 => Some("ProCap SH1"),
                0x49 => Some("ProCap SH2"),
                _ => None,
            };
            label(name, modern)
        }
        _ => {
            let name = match mode {
                0 => Some("Single Shot"),
                1 => Some("Continuous Shooting"),
                2 => Some("Exposure Bracketing"),
                3 => Some("White Balance Bracketing"),
                4 => Some("Exposure+WB Bracketing"),
                _ => None,
            };
            label(name, mode)
        }
    };
    let mut result = name;
    if let Some(&shot) = words.get(1).filter(|&&shot| shot != 0) {
        result.push_str(&format!(", Shot {shot}"));
    }
    if let Some(&shutter) = words.get(4).filter(|&&shutter| shutter != 4) {
        let name = match shutter {
            0 => Some("Mechanical shutter"),
            2 => Some("Anti-shock"),
            _ => None,
        };
        result.push_str("; ");
        result.push_str(&label(name, shutter));
    }
    result
}

fn panorama_mode(value: &Value) -> String {
    let words = integers(value);
    let direction = words.first().copied().unwrap_or_default();
    if direction == 0 {
        return "Off".into();
    }
    let shot = words.get(1).map(i64::to_string).unwrap_or_default();
    format!("{}, Shot {shot}", orientation(direction))
}

fn manometer(value: &Value) -> String {
    integers(value)
        .into_iter()
        .map(|word| perl(word as f64 / 10.0))
        .collect::<Vec<_>>()
        .join(" ")
}

fn manometer_display(value: &str) -> String {
    let Some((metres, feet)) = value.split_once(' ') else {
        return value.to_owned();
    };
    format!("{metres} m, {feet} ft")
}

fn focus_distance_metres(words: &[i64]) -> f64 {
    match words.first() {
        None | Some(0xffff_ffff) => 0.0,
        Some(&millimetres) => millimetres as f64 / 1000.0,
    }
}

/// The reference's ExtenderStatus: 0 when no extender is reported, 2 when
/// an EC-14 is reported but the lens's maximum aperture shows it was
/// removed, otherwise 1.
pub(super) fn extender_status(extender: &str, lens: &str, max_aperture: f64) -> u64 {
    let info: Vec<&str> = extender.split_whitespace().collect();
    if info.len() < 2 || u64::from_str_radix(info[1], 16).unwrap_or(0) == 0 {
        return 0;
    }
    if info[0] != "0" || info[1] != "04" {
        return 1;
    }
    static APERTURE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r" F(\d+(?:\.\d+)?)").expect("aperture pattern"));
    let Some(lens_max) = APERTURE
        .captures(lens)
        .and_then(|found| found[1].parse::<f64>().ok())
    else {
        return 1;
    };
    if max_aperture - lens_max > 0.2 { 1 } else { 2 }
}

/// AFPointSelected's print: the two corners as whole percentages.
fn af_point_selected(value: &str) -> String {
    if value.contains("undef") {
        return "n/a".into();
    }
    let mut percent = value
        .split_whitespace()
        .map(|part| (crate::number::numify(part) * 100.0).trunc() as i64);
    let mut next = || percent.next().unwrap_or(0);
    let (a, b, c, d) = (next(), next(), next(), next());
    format!("({a}%,{b}%) ({c}%,{d}%)")
}

/// ManualFlash's print: off, or on with its strength.
fn manual_flash(value: &str) -> String {
    let mut parts = value.split_whitespace().map(crate::number::numify);
    if parts.next().unwrap_or(0.0) == 0.0 {
        return "Off".into();
    }
    let strength = match parts.next().unwrap_or(0.0) {
        1.0 => "Full".to_owned(),
        b => format!("1/{}", crate::number::perl(b)),
    };
    format!("On ({strength} strength)")
}

/// AFPointDetails' fields, unpacked from the word's bits.
fn af_point_bits(word: i64) -> String {
    [
        (13, 7),
        (12, 1),
        (11, 1),
        (8, 3),
        (7, 1),
        (5, 1),
        (4, 1),
        (3, 1),
        (0, 7),
    ]
    .iter()
    .map(|(shift, mask)| ((word >> shift) & mask).to_string())
    .collect::<Vec<_>>()
    .join(" ")
}

fn sensor_temperature(value: &str) -> String {
    format!("{} C", value.strip_suffix(" 0 0").unwrap_or(value))
}

fn stabilization(value: &[u8]) -> String {
    if value.starts_with(&[0; 4]) {
        "Off"
    } else if value.get(44).is_some_and(|byte| byte & 1 != 0) {
        "On, Mode 1"
    } else {
        "On, Mode 2"
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prints_flash_and_af_point_values_as_the_reference() {
        // values the reference printed for the native 2857.ori capture
        assert_eq!(af_point_bits(0), "0 0 0 0 0 0 0 0 0");
        assert_eq!(af_point_bits(0xffff), "7 1 1 3 1 1 1 1 7");
        assert_eq!(
            af_point_selected("0.4984375 0.4979166667 0.4984375 0.4979166667"),
            "(49%,49%) (49%,49%)"
        );
        assert_eq!(af_point_selected("undef undef undef undef"), "n/a");
        assert_eq!(manual_flash("0 0"), "Off");
        assert_eq!(manual_flash("1 1"), "On (Full strength)");
        assert_eq!(manual_flash("1 4"), "On (1/4 strength)");
        assert_eq!(
            extender_status("0 00", "Olympus Zuiko 14-54mm F2.8-3.5", 3.5),
            0
        );
        assert_eq!(
            extender_status("0 04", "Olympus Zuiko 14-54mm F2.8-3.5", 5.0),
            1
        );
        assert_eq!(
            extender_status("0 04", "Olympus Zuiko 14-54mm F2.8-3.5", 2.9),
            2
        );
        assert_eq!(
            extender_status("0 08", "Olympus Zuiko 14-54mm F2.8-3.5", 3.5),
            1
        );
    }
}
