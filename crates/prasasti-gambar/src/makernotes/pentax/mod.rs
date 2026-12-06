//! Pentax maker notes.

mod tables;

pub(super) use tables::read;

use super::convert::exposure_time;
use super::convert::{integers, word_string};
use crate::Value;
use crate::number::perl;

fn color_temperature(bytes: &[u8]) -> String {
    let &[high, low, _, shift] = bytes else {
        return String::from_utf8_lossy(bytes).into_owned();
    };
    let temperature = 53190 - i32::from(u16::from_be_bytes([high, low]));
    let amber_blue = (shift as i8) << 4 >> 4;
    let green_magenta = (shift as i8) >> 4;
    format!("{temperature} {amber_blue} {green_magenta}")
}

fn print_color_temperature(value: &str) -> String {
    let mut fields = value.split_whitespace();
    let (Some(temperature), Some(ab), Some(gm)) = (fields.next(), fields.next(), fields.next())
    else {
        return value.to_owned();
    };
    let signed = |shift: &str| match shift.parse::<i8>() {
        Ok(0) => " 0".into(),
        Ok(number) => format!("{number:+}"),
        Err(_) => shift.to_owned(),
    };
    format!("{temperature} {} {}", signed(ab), signed(gm))
}

fn kelvin_gains(words: &[i64]) -> String {
    let &[temperature, unknown, red, blue] = words else {
        return word_string(words);
    };
    let temperature = 53190 - temperature;
    let red = perl(red as f64 / 8192.0);
    let blue = perl(blue as f64 / 8192.0);
    format!("{temperature} {unknown} {red} {blue}")
}

fn pentax_date_code(bytes: &[u8]) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.try_into().ok()?))
}

fn pentax_time_code(bytes: &[u8]) -> Option<u32> {
    let [hour, minute, second, rest @ ..] = bytes else {
        return None;
    };
    Some(u32::from_be_bytes([
        *hour,
        *minute,
        *second,
        rest.first().copied().unwrap_or_default(),
    ]))
}

fn date_display(bytes: &[u8]) -> String {
    let [a, b, month, day] = bytes else {
        return format!("Unknown ({})", String::from_utf8_lossy(bytes));
    };
    format!("{:04}:{month:02}:{day:02}", u16::from_be_bytes([*a, *b]))
}

fn time_display(bytes: &[u8]) -> String {
    let [hour, minute, second, ..] = bytes else {
        return format!("Unknown ({})", String::from_utf8_lossy(bytes));
    };
    format!("{hour:02}:{minute:02}:{second:02}")
}

fn shutter_count(value: u32, date: Option<u32>, time: Option<u32>) -> Option<u32> {
    Some(value ^ date? ^ !time?)
}

fn pentax_firmware(bytes: &[u8]) -> String {
    let [a, b, c, d] = bytes else {
        return String::from_utf8_lossy(bytes).into_owned();
    };
    format!("{} {:02} {:02} {:02}", !a, !b, !c, !d)
}

fn pentax_ev(code: i64) -> f64 {
    let trim = match code.unsigned_abs() & 7 {
        3 => 8.0 / 3.0 - 3.0,
        5 => 16.0 / 3.0 - 5.0,
        _ => 0.0,
    };
    (code as f64 + code.signum() as f64 * trim) / 8.0
}

fn exposure_display(seconds: f64) -> String {
    if seconds > 42949.0 {
        return "Unknown (Bulb)".into();
    }
    exposure_time(seconds)
}

fn bracket_values(value: &Value) -> String {
    let values = integers(value);
    let Some((&step, rest)) = values.split_first() else {
        return value.to_string();
    };
    let mut steps = match step {
        ..=9 => perl(step as f64 / 3.0),
        10..=19 => perl(step as f64 - 9.5),
        _ if step & 0x1000 != 0 => format!("{}/2", step - 0x1000),
        _ if step & 0x2000 != 0 => format!("{}/3", step - 0x2000),
        _ => step.to_string(),
    };
    for item in rest {
        steps.push_str(&format!(" {item}"));
    }
    steps
}

fn bracket_display(value: &str) -> String {
    let mut words = value.split_whitespace();
    let ev = words.next().unwrap_or_default();
    let ev = match ev.parse::<f64>() {
        Ok(v) if v != 0.0 => format!("{v:.1}"),
        _ => ev.into(),
    };
    match words.next().and_then(|step| step.parse::<i64>().ok()) {
        None => ev,
        Some(0) => format!("{ev} EV, No Extended Bracket"),
        Some(step) => {
            let kind = step >> 8;
            let name = match kind {
                1 => "WB-BA",
                2 => "WB-GM",
                3 => "Saturation",
                4 => "Sharpness",
                5 => "Contrast",
                6 => "Hue",
                7 => "HighLowKey",
                _ => return format!("{ev} EV, Unknown({kind})+{}", step & 0xff),
            };
            format!("{ev} EV, {name}+{}", step & 0xff)
        }
    }
}

fn relist(words: &str, groups: &[&[usize]]) -> Vec<String> {
    let words: Vec<_> = words.split_whitespace().collect();
    groups
        .iter()
        .map(|group| {
            group
                .iter()
                .filter_map(|&index| words.get(index).copied())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .filter(|word| !word.is_empty())
        .collect()
}

fn metering_display(values: &[i64]) -> String {
    values
        .iter()
        .map(|&v| match v {
            0 => "0".into(),
            255 => "n/a".into(),
            _ => format!("{:.1}", v as f64 / 8.0 - 6.0),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn lens_code(values: &[i64]) -> String {
    let [first, _, high, low] = values else {
        return word_string(values);
    };
    format!("{} {}", first & 15, high * 256 + low)
}

fn half_press_time(seconds: f64) -> String {
    let suffix = if seconds > 254.5 / 60.0 {
        " or longer"
    } else {
        ""
    };
    format!("{seconds:.2} s{suffix}")
}

fn battery_display(value: i64, low: f64, span: f64) -> String {
    let volts = value as f64 * 8.18 / 186.0;
    let percent = ((value as f64 - low) * 100.0 / span) as i64;
    format!("{value} ({volts:.1}V, {percent}%)")
}

fn guide_number(code: i64) -> f64 {
    match code {
        0 => 0.0,
        29 => 2.0_f64.powf(-3.0 / 16.0 + 4.0),
        _ => 2.0_f64.powf(code as f64 / 16.0 + 4.0),
    }
}

fn manufacture_date(value: &str) -> String {
    if value.bytes().all(|byte| byte.is_ascii_digit()) {
        match value.len() {
            8 => return format!("{}:{}:{}", &value[..4], &value[4..6], &value[6..]),
            5 => return format!("200{}:{}:{}", &value[..1], &value[1..3], &value[3..]),
            _ => {}
        }
    }
    format!("Unknown ({value})")
}
