//! Canon maker notes: an IFD whose offsets count from the TIFF header.

mod tables;

pub(super) use tables::{LENS_TYPE, read};

use std::f64::consts::LN_2;
use std::io::{Read, Seek, SeekFrom};
use std::sync::LazyLock;

use crate::makernotes::convert::exposure_time;
use crate::makernotes::{Block, Tags, label};
use crate::number::{general, perl};
use crate::{Group, Metadata, Tag, TagSelector, Value};

/// Canon's EV code: 1/32 steps, where 0x0c and 0x14 mean thirds.
pub(super) fn ev(code: f64) -> f64 {
    let magnitude = code.abs() as i64;
    let fraction = match magnitude & 0x1f {
        0x0c => 32.0 / 3.0,
        0x14 => 64.0 / 3.0,
        other => other as f64,
    };
    code.signum() * ((magnitude & !0x1f) as f64 + fraction) / 32.0
}

pub(super) fn aperture(code: f64) -> f64 {
    (ev(code) * LN_2 / 2.0).exp()
}

pub(super) fn exposure(code: f64) -> f64 {
    (-ev(code) * LN_2).exp()
}

pub(super) fn iso(code: f64) -> f64 {
    (code / 32.0 * LN_2).exp() * 100.0
}

pub(super) fn camera_info_timestamp(words: &[i64]) -> Option<String> {
    let &[low, high, millis] = words else {
        return None;
    };
    let seconds = low + (high << 16);
    (seconds != 0 && millis < 1000).then(|| {
        let time = crate::number::unix_time(seconds as f64);
        format!("{time}.{millis:03}")
    })
}

fn long_table(value: Value) -> Value {
    let words = value.to_string();
    if words.len() > 64 {
        Value::Bytes(words.into_bytes())
    } else {
        value
    }
}

fn print_af_points_1d(data: &[u8]) -> String {
    let Some((&selected, mask)) = data.split_first().filter(|(_, mask)| mask.len() == 7) else {
        return "Unknown".into();
    };
    const POINTS: &[u8] = &[
        0, 0, 0x04, 0x06, 0x08, 0x0a, 0x0c, 0x0e, 0x10, 0, 0, 0x21, 0x23, 0x25, 0x27, 0x29, 0x2b,
        0x2d, 0x2f, 0x31, 0x33, 0x40, 0x42, 0x44, 0x46, 0x48, 0x4a, 0x4c, 0x4d, 0x50, 0x52, 0x54,
        0x61, 0x63, 0x65, 0x67, 0x69, 0x6b, 0x6d, 0x6f, 0x71, 0x73, 0, 0, 0x84, 0x86, 0x88, 0x8a,
        0x8c, 0x8e, 0x90, 0, 0, 0, 0, 0,
    ];
    let mut row = b'\0';
    let mut column = 0;
    let mut active = Vec::new();
    let mut focusing = if selected == 0xff {
        "Auto".into()
    } else {
        format!("Unknown (0x{selected:02x})")
    };
    for (bit, (&point, &next_row)) in POINTS
        .iter()
        .zip(b"  AAAAAAA  BBBBBBBBBBCCCCCCCCCCCDDDDDDDDDD  EEEEEEE     ")
        .enumerate()
    {
        if row != next_row {
            row = next_row;
            column = 0;
        }
        column += 1;
        if point == selected {
            focusing = format!("{}{column}", char::from(row));
        }
        if mask[bit / 8] & (1 << (bit % 8)) != 0 {
            active.push(format!("{}{column}", char::from(row)));
        }
    }
    format!("{focusing} ({})", active.join(","))
}

pub(super) fn camera_iso(code: i64) -> Option<Value> {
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

pub(super) fn self_timer(code: i64) -> String {
    if code == 0 {
        return "Off".into();
    }
    let custom = if code & 0x4000 != 0 { ", Custom" } else { "" };
    format!("{} s{custom}", perl((code & 0xfff) as f64 / 10.0))
}

pub(super) fn optical_zoom(code: i64) -> String {
    if code == 8 {
        "n/a".into()
    } else {
        code.to_string()
    }
}

/// `CanonCustom2`'s ShutterSpeedRange: three words are an on/off switch and
/// two APEX codes in eighths, four or six are times in 1/2400 stops.
pub(super) fn shutter_speed_range(words: &[i64]) -> (Value, String) {
    let limits: &[&str] = match words.len() {
        3 => &["", "Hi", "Lo"],
        4 => &["Manual: Hi", "Lo", "Auto: Hi", "Lo"],
        _ => &[
            "Mech Shutter: Hi",
            "Lo",
            "Elec 1st Curtain: Hi",
            "Lo",
            "Elec Shutter: Hi",
            "Lo",
        ],
    };
    let seconds = |code: i64| match words.len() {
        3 => (-(code as f64 / 8.0 - 7.0) * LN_2).exp(),
        _ => (-(code as f64) / (1600.0 * LN_2)).exp(),
    };
    range(words, limits, seconds, exposure_time)
}

/// ApertureRange, laid out as ShutterSpeedRange is.
pub(super) fn aperture_range(words: &[i64]) -> (Value, String) {
    let limits: &[&str] = match words.len() {
        3 => &["", "Closed", "Open"],
        _ => &["Manual: Closed", "Open", "Auto: Closed", "Open"],
    };
    let number = |code: i64| match words.len() {
        3 => ((code as f64 / 8.0 - 1.0) * LN_2 / 2.0).exp(),
        _ => (code as f64 / 2400.0).exp(),
    };
    range(words, limits, number, |value| general(value, 2))
}

/// The value and the print of a list of limits; one with no label is the
/// on/off switch.
fn range(
    words: &[i64],
    labels: &[&str],
    convert: impl Fn(i64) -> f64,
    show: impl Fn(f64) -> String,
) -> (Value, String) {
    let (values, printed): (Vec<Value>, Vec<String>) = words
        .iter()
        .zip(labels)
        .map(|(&word, &label)| {
            if label.is_empty() {
                let switch = match word {
                    0 => "Disable".into(),
                    1 => "Enable".into(),
                    other => format!("Unknown ({other})"),
                };
                (Value::Signed(word), switch)
            } else {
                let value = convert(word);
                (Value::Float(value), format!("{label} {}", show(value)))
            }
        })
        .unzip();
    (Value::List(values), printed.join("; "))
}

const AF_TARGETS: [&str; 6] = ["n/a", "None", "Head", "Body", "Face", "Eye"];

fn af_target(code: u8) -> String {
    AF_TARGETS
        .get(usize::from(code))
        .map_or_else(|| format!("Unknown ({code})"), |name| (*name).to_owned())
}

fn ring_word(record: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([record[at], record[at + 1]])
}

fn signed_word(record: &[u8], at: usize) -> i16 {
    ring_word(record, at) as i16
}

fn long(record: &[u8], at: usize) -> u32 {
    u32::from(ring_word(record, at)) | u32::from(ring_word(record, at + 2)) << 16
}

fn history(entries: Vec<String>) -> Option<Value> {
    (!entries.is_empty()).then(|| Value::List(entries.into_iter().map(Value::Text).collect()))
}

/// The reference's AFTrackingHistory: a ring of 168-byte records, newest
/// first, one entry per filled record.
pub(super) fn af_tracking_history(data: &[u8]) -> Option<Value> {
    let mut first = None;
    let mut entries = Vec::new();
    for record in data.as_chunks::<168>().0 {
        if record[..2] != [0x15, 0] && record[..2] != [0x15, 1] {
            continue;
        }
        if record[0x57] != 0 || record[0x78] != 0 {
            continue;
        }
        let time = i64::from(long(record, 8) as i32);
        let since = (time - *first.get_or_insert(time)) as f64 / 1000.0;
        let eye = match record[0x9d] & 3 {
            1 => "; Left eye",
            2 => "; Right eye",
            3 => "; Unresolved eye",
            _ => "",
        };
        let mask = (ring_word(record, 0x92) & 0x7c) >> 2;
        let parts: Vec<_> = ["Head", "Body", "Face", "Eye", "Both Eyes"]
            .iter()
            .enumerate()
            .filter(|(bit, _)| mask & (1 << bit) != 0)
            .map(|(_, part)| *part)
            .collect();
        let distance = match ring_word(record, 0x58) {
            0 => "n/a".to_owned(),
            65500.. => "inf".to_owned(),
            millimetres => format!("{millimetres} mm"),
        };
        entries.push(format!(
            "{since:+.1} ms: {} {}x{} at ({} {}){eye}; parts {}; raw centre {:+} {:+}; \
             focus {distance} {:+}; samples {:+} {:+} {:+}; timers {} {} ms",
            af_target(record[0x8f] & 0x0f),
            ring_word(record, 0x98),
            ring_word(record, 0x9a),
            ring_word(record, 0x94),
            ring_word(record, 0x96),
            if parts.is_empty() {
                "none".to_owned()
            } else {
                parts.join("+")
            },
            signed_word(record, 0x70),
            signed_word(record, 0x72),
            signed_word(record, 0x0e),
            signed_word(record, 0x60),
            signed_word(record, 0x62),
            signed_word(record, 0x68),
            ring_word(record, 0x6e),
            ring_word(record, 0x6c),
        ));
    }
    history(entries)
}

/// The rings of the bodies with shorter records: layout 0 is the EOS R3, 1
/// the R5 and R6, 2 the R10 (64 bytes, no tracked area).
pub(super) fn af_tracking_history128(data: &[u8], layout: u8) -> Option<Value> {
    let size = if layout == 2 { 64 } else { 128 };
    let (mut first, mut previous) = (None, None);
    let mut entries = Vec::new();
    for record in data.chunks_exact(size) {
        if layout == 0 && !matches!(record[0], 0x05 | 0x0d) {
            break;
        }
        let time = long(record, if layout == 1 { 0x0c } else { 8 });
        // newest first, so the time must not increase
        if previous.is_some_and(|previous| time > previous || previous - time > 1_000_000) {
            break;
        }
        let mut since = || (f64::from(time) - f64::from(*first.get_or_insert(time))) / 1000.0;
        if layout == 2 {
            let (x, y) = (signed_word(record, 0x30), signed_word(record, 0x32));
            if x.unsigned_abs() > 4000 || y.unsigned_abs() > 4000 {
                continue;
            }
            previous = Some(time);
            entries.push(format!("{:+.1} ms: raw centre {x:+} {y:+}", since()));
            continue;
        }
        let at = if layout == 0 { 0x4e } else { 0x46 };
        let [x, y, width, height] = [0, 2, 4, 6].map(|part| ring_word(record, at + part));
        // the R50 and R8 have records of another layout
        if [x, y, width, height].iter().any(|&part| part >= 8192) || width == 0 || height == 0 {
            continue;
        }
        previous = Some(time);
        let area = format!("{width}x{height} at ({x} {y})");
        entries.push(if layout == 0 {
            format!(
                "{:+.1} ms: {} {area}; raw centre {:+} {:+}",
                since(),
                af_target(record[0x42]),
                signed_word(record, 0x70),
                signed_word(record, 0x72),
            )
        } else {
            format!("{:+.1} ms: {area}", since())
        });
    }
    history(entries)
}

/// Whether a target exposure time is a real one: zero only counts on
/// cameras that write it.
pub(super) fn target_exposure_known(code: i64, model: &str) -> bool {
    let writes_zero = ["EOS", "PowerShot", "IXUS", "IXY"]
        .iter()
        .any(|name| model.contains(name));
    code > -1000 && (code != 0 || writes_zero)
}

/// The first firmware version string and its offset.
pub(super) fn firmware(data: &[u8]) -> Option<String> {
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

/// Perl truth of a value as text.
/// BatteryType's `/^.{4}([^\0]+)/s`: the text after a 4-byte length, up
/// to its first NUL; nothing when that is empty.
fn after_length(data: &[u8]) -> Option<String> {
    let text = data.get(4..)?;
    let text = &text[..text.iter().position(|&b| b == 0).unwrap_or(text.len())];
    (!text.is_empty()).then(|| text.iter().map(|&b| char::from(b)).collect())
}

/// `$val > 1800 and $val -= 3600`: a tenth-degree angle past 180 is negative.
fn level_angle(tenths: f64) -> f64 {
    if tenths > 1800.0 {
        tenths - 3600.0
    } else {
        tenths
    }
}

/// `TimeZoneString`: minutes east of UTC as `+hh:mm`.
fn time_zone(minutes: f64) -> String {
    crate::exif::zone_string(minutes)
}

fn truthy(text: &str) -> bool {
    !text.is_empty() && text != "0"
}

/// The reference's PrintFocalRange.
fn focal_range(short: f64, long: f64, scale: f64) -> String {
    if short == long {
        format!("{:.1} mm", short * scale)
    } else {
        format!("{:.1} - {:.1} mm", short * scale, long * scale)
    }
}

/// The reference's Canon Composite tags, by their table keys. `scale` is
/// the ScaleFactor35efl composite's value.
pub(super) fn composites(output: &Metadata, scale: Option<f64>) -> Vec<(&'static str, Tag)> {
    let any = |name: &str| output.get(&TagSelector::named(name));
    let canon = |name: &str| output.get(&TagSelector::named(name).in_location("Canon"));
    let text = |tag: &Tag| tag.value().to_string();
    let number = |tag: &Tag| crate::number::numify(&tag.value().to_string());
    let new = |name: &str, value: Value, display: String| {
        let mut tag = Tag::new(Group::Composite, name, value);
        tag.display = Some(display);
        tag
    };
    let mut tags = Vec::new();
    if let (Some(continuous), Some(timer)) = (any("ContinuousDrive"), any("SelfTimer")) {
        let mode = if truthy(&text(continuous)) {
            0
        } else if truthy(&text(timer)) {
            1
        } else {
            2
        };
        let display = [
            "Continuous Shooting",
            "Self-timer Operation",
            "Single-frame Shooting",
        ][mode];
        tags.push((
            "Canon-DriveMode",
            new("DriveMode", Value::Unsigned(mode as u64), display.into()),
        ));
    }
    let (short, long) = (canon("MinFocalLength"), canon("MaxFocalLength"));
    if let (Some(short), Some(long)) = (short, long) {
        let (low, high) = (number(short), number(long));
        let lens_print = focal_range(low, high, 1.0);
        tags.push((
            "Canon-Lens",
            new("Lens", short.value().clone(), lens_print.clone()),
        ));
        let scale = scale.filter(|scale| *scale != 0.0);
        let value = low * scale.unwrap_or(1.0);
        let display = match scale {
            Some(scale) => format!(
                "{lens_print} (35 mm equivalent: {})",
                focal_range(low, high, scale)
            ),
            None => lens_print,
        };
        tags.push((
            "Canon-Lens35efl",
            new("Lens35efl", Value::Float(value), display),
        ));
    }
    if let (Some(exposure), Some(easy)) = (any("CanonExposureMode"), any("EasyMode")) {
        let bulb = any("BulbDuration").is_some_and(|tag| truthy(&text(tag)));
        let mode = text(exposure);
        let value = if truthy(&mode) {
            if mode == "4" && bulb {
                "7".to_owned()
            } else {
                mode.clone()
            }
        } else {
            crate::number::perl(number(easy) + 10.0)
        };
        let display = if value == "7" {
            "Bulb".to_owned()
        } else if truthy(&mode) {
            exposure.display_value()
        } else {
            easy.display_value()
        };
        let value = value
            .parse::<i64>()
            .map_or_else(|_| Value::Text(value.clone()), Value::Signed);
        tags.push(("Canon-ShootingMode", new("ShootingMode", value, display)));
    }
    let flash_bits = any("FlashBits").filter(|tag| truthy(&text(tag)));
    if let Some(bits) = flash_bits {
        let external = (number(bits) as i64) & (1 << 14) != 0;
        tags.push((
            "Canon-FlashType",
            new(
                "FlashType",
                Value::Unsigned(u64::from(external)),
                if external {
                    "External"
                } else {
                    "Built-In Flash"
                }
                .into(),
            ),
        ));
        if let Some(mode) = any("CanonFlashMode") {
            let on = matches!(number(mode) as i64, 3 | 4 | 6);
            tags.push((
                "Canon-RedEyeReduction",
                new(
                    "RedEyeReduction",
                    Value::Unsigned(u64::from(on)),
                    if on { "On" } else { "Off" }.into(),
                ),
            ));
        }
        if let Some(compensation) = any("FlashExposureComp") {
            tags.push((
                "Canon-ConditionalFEC",
                new(
                    "ConditionalFEC",
                    compensation.value().clone(),
                    compensation.display_value(),
                ),
            ));
        }
        let second = any("ShutterCurtainSync").is_some_and(|tag| number(tag) == 1.0);
        tags.push((
            "Canon-ShutterCurtainHack",
            new(
                "ShutterCurtainHack",
                any("ShutterCurtainSync").map_or(Value::Unsigned(0), |tag| tag.value().clone()),
                if second {
                    "2nd-curtain sync"
                } else {
                    "1st-curtain sync"
                }
                .into(),
            ),
        ));
    }
    if let Some(balance) = canon("WhiteBalance") {
        const PRESETS: [Option<&str>; 12] = [
            None,
            None,
            Some("WB_RGGBLevelsAuto"),
            Some("WB_RGGBLevelsDaylight"),
            Some("WB_RGGBLevelsCloudy"),
            Some("WB_RGGBLevelsTungsten"),
            Some("WB_RGGBLevelsFluorescent"),
            Some("WB_RGGBLevelsFlash"),
            Some("WB_RGGBLevelsCustom"),
            None,
            Some("WB_RGGBLevelsShade"),
            Some("WB_RGGBLevelsKelvin"),
        ];
        let levels = any("WB_RGGBLevelsAsShot")
            .filter(|tag| truthy(&text(tag)))
            .or_else(|| {
                let index = usize::try_from(number(balance) as i64 + 2).ok()?;
                any((*PRESETS.get(index)?)?)
            });
        if let Some(levels) = levels {
            let value = text(levels);
            tags.push((
                "Canon-WB_RGGBLevels",
                new("WB_RGGBLevels", Value::Text(value.clone()), value),
            ));
        }
    }
    let camera_iso = canon("CameraISO").map(text);
    let iso = match camera_iso {
        Some(iso) if truthy(&iso) && iso.bytes().all(|b| b.is_ascii_digit()) => {
            Some(crate::number::numify(&iso))
        }
        _ => match (canon("BaseISO"), canon("AutoISO")) {
            (Some(base), Some(auto)) if truthy(&text(base)) && truthy(&text(auto)) => {
                Some(number(base) * number(auto) / 100.0)
            }
            _ => None,
        },
    };
    if let Some(iso) = iso {
        let value = if iso.fract() == 0.0 {
            Value::Signed(iso as i64)
        } else {
            Value::Float(iso)
        };
        let mut tag = new("ISO", value, format!("{iso:.0}"));
        tag.priority = -1;
        tags.push(("Canon-ISO", tag));
    }
    if let (Some(source), Some(target), Some(zoom)) = (
        canon("ZoomSourceWidth"),
        canon("ZoomTargetWidth"),
        canon("DigitalZoom"),
    ) {
        let (source, target) = (number(source), number(target));
        if number(zoom) == 3.0 && source != 0.0 && target != 0.0 {
            let ratio = target / source;
            tags.push((
                "Canon-DigitalZoom",
                new("DigitalZoom", Value::Float(ratio), format!("{ratio:.2}x")),
            ));
        }
    }
    if let (Some(directory), Some(file)) = (any("DirectoryIndex"), any("FileIndex")) {
        let (mut directory, mut file) = (number(directory) as i64, number(file) as i64);
        // the indexes are the previous image's, so a file index of 10000 wraps
        if file == 10000 {
            file = 1;
            directory += 1;
        }
        let value = format!("{directory:03}{file:04}");
        let split = value.len() - 4;
        let display = format!("{}-{}", &value[..split], &value[split..]);
        tags.push((
            "Canon-FileNumber",
            new("FileNumber", Value::Text(value), display),
        ));
    }
    tags
}

/// The reference's ReadODD: the original decision data record at `offset` of
/// the file, or the warning to give when there is none.
pub(crate) fn original_decision_data(
    input: &mut (impl Read + Seek),
    offset: u64,
) -> std::io::Result<Result<Vec<u8>, String>> {
    let invalid = || Ok(Err("Invalid original decision data".to_owned()));
    let mut data = Vec::new();
    input.seek(SeekFrom::Start(offset))?;
    // appends the next `len` bytes; false when the file ends first
    let mut take = |data: &mut Vec<u8>, len: u64| -> std::io::Result<bool> {
        Ok(input.by_ref().take(len).read_to_end(data)? as u64 == len)
    };
    if !take(&mut data, 8)? || data[..4] != [0xff; 4] || data[5..7] != [0, 0] {
        return invalid();
    }
    let word = |data: &[u8], at: usize, big: bool| {
        let bytes = data[at..at + 4].try_into().expect("four bytes");
        if big {
            u32::from_be_bytes(bytes)
        } else {
            u32::from_le_bytes(bytes)
        }
    };
    // the 1Ds writes big-endian, the others little-endian
    let big = word(&data, 4, false) > 20;
    match word(&data, 4, big) {
        // SHA-1, a record count and 32 bytes a record
        1 | 2 => {
            if !take(&mut data, 24)? {
                return invalid();
            }
            let count = u64::from(word(&data, 28, big));
            if count == 0 || count >= 20 || !take(&mut data, count * 32)? {
                return invalid();
            }
        }
        // three blocks, each after its length
        3 => {
            for block in 0..3 {
                let at = data.len();
                if !take(&mut data, 4)? {
                    return invalid();
                }
                let mut len = word(&data, at, big);
                // the third length counts itself
                if block == 2 && len >= 4 {
                    len -= 4;
                }
                if len > 0x10000 || !take(&mut data, len.into())? {
                    return invalid();
                }
            }
        }
        version => {
            return Ok(Err(format!(
                "Unsupported original decision data version {version}"
            )));
        }
    }
    Ok(Ok(data))
}

/// The reference's ProcessFilters: the settings of the creative filters, a
/// list of filters that each hold a list of parameters.
fn filter_info(r: Block, out: &mut Tags) {
    let word = |at| r.u32(at).and_then(|word| usize::try_from(word).ok());
    let Some(filters) = word(4) else { return };
    let mut at = 8;
    for filter in 0..filters {
        // the filter's number, its size from there, and a parameter count
        let (Some(size), Some(parameters)) = (word(at + 4), word(at + 8)) else {
            out.warn(&format!("[minor] Truncated data for filter {filter}"));
            return;
        };
        let next = (at + 4).saturating_add(size);
        if next > r.len() {
            out.warn(&format!(
                "[minor] Invalid size ({size}) for filter {filter}"
            ));
            return;
        }
        at += 12;
        for parameter in 0..parameters {
            let truncated =
                |what| format!("[minor] Truncated {what} for filter {filter} param {parameter}");
            // the reference wants room for one value before reading the head
            if at + 12 > r.len() {
                out.warn(&truncated("data"));
                return;
            }
            let (Some(id), Some(count)) = (word(at), word(at + 4)) else {
                return;
            };
            at += 8;
            let Some(value) = r.values(at, count, 4, Block::i32) else {
                out.warn(&truncated("value"));
                return;
            };
            at += 4 * count;
            filter_parameter(id, value.into(), out);
        }
        at = next;
    }
}

fn filter_parameter(id: usize, value: Value, out: &mut Tags) {
    let name = match id {
        0x101 => "GrainyBWFilter",
        0x201 => "SoftFocusFilter",
        0x301 => "ToyCameraFilter",
        0x401 => "MiniatureFilter",
        0x402 => "MiniatureFilterOrientation",
        0x403 => "MiniatureFilterPosition",
        0x404 => "MiniatureFilterParameter",
        0x501 => "FisheyeFilter",
        0x601 => "PaintingFilter",
        0x701 => "WatercolorFilter",
        _ => return,
    };
    let text = value.to_string();
    let printed = match (id, text.as_str()) {
        (0x403 | 0x404, _) => None,
        (0x402, "0") => Some("Horizontal".to_owned()),
        (0x402, "1") => Some("Vertical".to_owned()),
        (0x402, other) => Some(format!("Unknown ({other})")),
        (_, "-1") => Some("Off".to_owned()),
        (_, other) => Some(format!("On ({other})")),
    };
    let tag = out.add(name, value);
    if let Some(printed) = printed {
        tag.set_print(printed);
    }
}

/// Where a lens-correction packet keeps each curve: (int16 offset, count) of
/// the vignetting, axis, distortion and second distortion curves.
type Curves = [Option<(usize, usize)>; 4];

/// The reference's SetupVignettingCorr. The version byte does not say which of
/// the four layouts a packet has, so each is recognized by its structure and
/// the 16384 center of its distortion curve.
fn curves(r: Block, model: &str) -> Option<Curves> {
    let size = r.len();
    if size < 200 {
        return None;
    }
    let word = |index: usize| r.u16(index * 2).and_then(|v| usize::try_from(v).ok());
    let center = |index: usize| word(index) == Some(16384);
    let stored = word(1) == Some(size);
    let gap = word(8) == Some(0);
    let flat = if word(2) == Some(352) && center(545) {
        Some((246, 523, 545, 22))
    } else if stored && !gap && center(366) {
        Some((67, 183, 366, 40))
    } else if stored && gap && center(368) {
        Some((69, 185, 368, 16))
    } else {
        None
    };
    if let Some((vignetting, axis, distortion, most)) = flat {
        // the knot count varies: count the ascending run of the axis
        let mut knots = 0;
        let mut previous = 0;
        while knots < most
            && let Some(knot) = word(axis + knots)
            && knot > previous
        {
            previous = knot;
            knots += 1;
        }
        if knots < 4 || (distortion + knots + 1) * 2 > size {
            return None;
        }
        return Some([
            Some((vignetting, knots + 1)),
            Some((axis, knots)),
            Some((distortion, knots + 1)),
            None,
        ]);
    }
    // the original EOS R6 with an adapted EF lens: a count, two distortion
    // curves and the axis, separated by zero padding
    if !(model.ends_with("EOS R6")
        && word(0).is_some_and(|v| v & 0xff == 96)
        && stored
        && center(416))
    {
        return None;
    }
    let count = word(415).filter(|count| (5..=25).contains(count))?;
    let skip_zeros = |mut index: usize| {
        while word(index) == Some(0) {
            index += 1;
        }
        index
    };
    let second = skip_zeros(416 + count);
    let axis = skip_zeros(second + count);
    let knots = count - 1;
    let ascending = word(axis)? > 0 && word(axis + 1)? > word(axis)?;
    (center(second) && (axis + knots) * 2 <= size && ascending).then_some([
        None,
        Some((axis, knots)),
        Some((416, count)),
        Some((second, count)),
    ])
}

/// Canon's VignettingCorr (`known`) and VignettingCorrUnknown (tag 0x4015).
fn vignetting_corr(r: Block, model: &str, known: bool, out: &mut Tags) {
    if let Some(v) = r.u8(0) {
        out.add("VignettingCorrVersion", v);
    }
    if known {
        for (at, name) in [
            (4, "PeripheralLighting"),
            (6, "DistortionCorrection"),
            (8, "ChromaticAberrationCorr"),
            (10, "ChromaticAberrationCorr"),
        ] {
            if let Some(v) = r.i16(at) {
                let off_on = match v {
                    0 => Some("Off"),
                    1 => Some("On"),
                    _ => None,
                };
                out.add(name, v).set_print(label(off_on, v));
            }
        }
        for (at, name) in [
            (12, "PeripheralLightingValue"),
            (18, "DistortionCorrectionValue"),
            (22, "OriginalImageWidth"),
            (24, "OriginalImageHeight"),
        ] {
            if let Some(v) = r.i16(at) {
                out.add(name, v);
            }
        }
    }
    let Some(curves) = curves(r, model) else {
        return;
    };
    let names = [
        "VignettingCorrParams",
        "DistortionCorrAxis",
        "DistortionCorrParams",
        "DistortionCorrParams2",
    ];
    // only the unknown table has the second distortion curve
    let tags = if known { 3 } else { 4 };
    for (name, curve) in names.into_iter().zip(curves).take(tags) {
        let Some((at, count)) = curve else {
            continue;
        };
        // a curve cut short by the end of the packet keeps the words it has
        let count = count.min(r.len().saturating_sub(at * 2) / 2);
        if let Some(words) = r.values(at * 2, count, 2, Block::i16)
            && !words.is_empty()
        {
            out.add(name, words);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_lens_correction_curves() {
        // a FLAT2 packet of six knots: its own size at word 1, a nonzero word
        // 8, the axis at word 183 and the distortion center at word 366
        let mut packet = vec![0u8; 800];
        let mut set = |index: usize, value: u16| {
            packet[index * 2..index * 2 + 2].copy_from_slice(&value.to_le_bytes());
        };
        set(1, 800);
        set(8, 1);
        for knot in 0..6 {
            set(183 + knot, 300 * (knot as u16 + 1));
        }
        set(366, 16384);
        let block = Block::new(&packet, crate::ByteOrder::Little);
        assert_eq!(
            curves(block, "Canon EOS R7"),
            Some([Some((67, 7)), Some((183, 6)), Some((366, 7)), None])
        );
        assert_eq!(
            curves(Block::new(&packet[..198], crate::ByteOrder::Little), ""),
            None
        );
    }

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
        // BatteryType skips its 4-byte length and stops at the NUL
        assert_eq!(
            after_length(b"L\0\0\0LP-E6NH\0\x01"),
            Some("LP-E6NH".into())
        );
        assert_eq!(after_length(b"L\0\0\0\0LP"), None);
        // RollAngle 3566 is 3.4 degrees clockwise
        assert_eq!(-level_angle(3566.0) / 10.0, 3.4);
        assert_eq!(level_angle(2.0) / 10.0, 0.2);
        assert_eq!(time_zone(-480.0), "-08:00");
    }

    #[test]
    fn a_tracking_ring_lists_its_filled_records() {
        let mut ring = [0; 256];
        for (record, time) in ring.chunks_mut(128).zip([5000u32, 3000]) {
            record[0x0c..0x10].copy_from_slice(&time.to_le_bytes());
            record[0x46..0x4e].copy_from_slice(&[1, 0, 2, 0, 3, 0, 4, 0]);
        }
        let entries = ["+0.0 ms: 3x4 at (1 2)", "-2.0 ms: 3x4 at (1 2)"];
        let entries = entries.map(|entry| Value::Text(entry.into()));
        assert_eq!(
            af_tracking_history128(&ring, 1),
            Some(Value::List(entries.into()))
        );
        assert_eq!(af_tracking_history128(&[0; 128], 1), None);
        assert_eq!(af_tracking_history(&[0; 336]), None);
    }
}
