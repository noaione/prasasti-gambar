//! Calendar and clock shifts for IPTC date-only and time-only datasets.

use std::sync::LazyLock;

use jiff::{SignedDuration, civil::Date};
use regex::Regex;

pub(super) struct CalendarShift {
    date: [f64; 3],
    clock: [f64; 3],
    zone_minutes: f64,
}

impl CalendarShift {
    pub(super) fn parse(input: &str, date_only: bool, subtract: bool) -> Option<Self> {
        static PARTS: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^\s*(?:([0-9.:]+)(?:\s+([0-9.:]+))?)?\s*(?:([+-])([0-9.:]+))?\s*$")
                .expect("shift pattern")
        });
        let parts = PARTS.captures(input)?;
        let (first, second, zone) = (parts.get(1), parts.get(2), parts.get(4));
        if first.is_none() && zone.is_none() {
            return None;
        }
        let mut date = [0.0; 3];
        let mut clock = [0.0; 3];
        let mut offset = [0.0; 2];
        if let Some(first) = first {
            if second.is_some() || date_only {
                components(first.as_str(), &mut date, true)?;
            } else {
                components(first.as_str(), &mut clock, false)?;
            }
        }
        if let Some(second) = second {
            components(second.as_str(), &mut clock, false)?;
        }
        if let Some(zone) = zone {
            components(zone.as_str(), &mut offset, false)?;
        }
        let direction = if subtract { -1.0 } else { 1.0 };
        let zone_direction = if parts.get(3).is_some_and(|sign| sign.as_str() == "-") {
            -direction
        } else {
            direction
        };
        Some(Self {
            date: date.map(|part| direction * part),
            clock: clock.map(|part| direction * part),
            zone_minutes: zone_direction * (offset[0] * 60.0 + offset[1]),
        })
    }

    pub(super) fn date(&self, date: &str) -> Option<String> {
        let year = parse(date.get(..4)?)?;
        let month = parse(date.get(4..6)?)?;
        let day = parse(date.get(6..8)?)?;
        if date.len() != 8 || year == 0 {
            return None;
        }
        let [year, month, day] = shifted([year, month, day], self.date, [12.0, 28.0]);
        let month_index = year.checked_mul(12)?.checked_add(month.checked_sub(1)?)?;
        let year = month_index.div_euclid(12);
        let month = (month_index.rem_euclid(12) + 1) as i8;
        // Gregorian cycles let us preserve ExifTool's four-digit year wrap.
        const DAYS_PER_CYCLE: i64 = 146_097;
        let days = day.checked_sub(1)?;
        let cycle_year = 400 + year.rem_euclid(400) as i16;
        let start = Date::new(cycle_year, month, 1).ok()?;
        let duration = SignedDuration::from_secs(days.rem_euclid(DAYS_PER_CYCLE) * 86_400);
        let date = start.checked_add(duration).ok()?;
        let cycles = days.div_euclid(DAYS_PER_CYCLE).rem_euclid(25);
        let year = (year.rem_euclid(10_000) + 400 * cycles + i64::from(date.year() - cycle_year))
            .rem_euclid(10_000);
        Some(format!("{year:04}{:02}{:02}", date.month(), date.day()))
    }

    pub(super) fn time(&self, time: &str) -> Option<String> {
        let hour = parse(time.get(..2)?)?;
        let minute = parse(time.get(2..4)?)?;
        let second = parse(time.get(4..6)?)?;
        let [hour, minute, second] = shifted([hour, minute, second], self.clock, [60.0, 60.0]);
        let clock = hour
            .checked_mul(3600)?
            .checked_add(minute.checked_mul(60)?)?
            .checked_add(second)?
            .rem_euclid(86_400);
        let mut result = format!("{:02}{:02}{:02}", clock / 3600, clock / 60 % 60, clock % 60,);
        match time.as_bytes().get(6..) {
            Some([]) => {}
            Some([sign @ (b'+' | b'-'), _, _, _, _]) => {
                let zone_hour = parse(time.get(7..9)?)?;
                let zone_minute = parse(time.get(9..11)?)?;
                let minutes = (zone_hour * 60 + zone_minute) * if *sign == b'-' { -1 } else { 1 };
                let new = (minutes as f64 + self.zone_minutes).round() as i64;
                if new == minutes {
                    result.push_str(&time[6..]);
                } else {
                    let sign = if new < 0 { '-' } else { '+' };
                    let absolute = new.unsigned_abs();
                    if absolute / 60 > 99 {
                        return None;
                    }
                    result.push_str(&format!("{sign}{:02}{:02}", absolute / 60, absolute % 60));
                }
            }
            _ => return None,
        }
        Some(result)
    }
}

fn parse(text: &str) -> Option<i64> {
    text.bytes()
        .all(|byte| byte.is_ascii_digit())
        .then(|| text.parse().ok())
        .flatten()
}

fn components(input: &str, values: &mut [f64], right_align: bool) -> Option<()> {
    let count = input.bytes().filter(|&byte| byte == b':').count() + 1;
    if count > values.len() {
        return None;
    }
    let start = if right_align { values.len() - count } else { 0 };
    for (value, part) in values[start..].iter_mut().zip(input.split(':')) {
        *value = if part.is_empty() {
            0.0
        } else {
            part.parse().ok()?
        };
        if !value.is_finite() {
            return None;
        }
    }
    Some(())
}

/// Fractions carry to the next component before the lowest component is rounded.
fn shifted(base: [i64; 3], shift: [f64; 3], scale: [f64; 2]) -> [i64; 3] {
    let first = base[0] as f64 + shift[0];
    let second = base[1] as f64 + shift[1] + first.fract() * scale[0];
    let third = base[2] as f64 + shift[2] + second.fract() * scale[1];
    let final_component = if scale[1] == 60.0 {
        third.round()
    } else {
        third.trunc()
    };
    [first as i64, second as i64, final_component as i64]
}
