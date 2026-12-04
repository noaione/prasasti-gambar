//! Date and time shifts, ported from the reference's `Shift.pl`.

use std::sync::LazyLock;

use regex::Regex;

/// A number as the reference's shift strings and values hold them.
static NUMBER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\d+(?:\.\d*)?|\.\d+").expect("number pattern"));

/// Split date and time components: year, month, day, hour, minute, second,
/// then the timezone hours and minutes. `len` mirrors the length of the
/// reference's array, which decides whether a timezone is present.
#[derive(Clone, Default)]
struct Parts {
    values: [Option<f64>; 8],
    year: Option<String>,
    second: Option<String>,
}

impl Parts {
    fn len(&self) -> usize {
        self.values
            .iter()
            .rposition(Option::is_some)
            .map_or(0, |at| at + 1)
    }

    fn get(&self, index: usize) -> f64 {
        self.values[index].unwrap_or(0.0)
    }
}

/// The reference's `SplitTime`; `time` is the value a shift string applies to.
fn split(value: &str, time: Option<&Parts>) -> Option<Parts> {
    static MISSING_BEFORE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(^|[-+:\s]):").expect("missing before"));
    static MISSING_AFTER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r":([:\s]|$)").expect("missing after"));
    static XMP_DATE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(\d{4})-(\d{2})-(\d{2})").expect("xmp date"));
    let mut value = value.to_owned();
    if time.is_some() {
        // insert zeros where the shift string leaves a component out; the
        // reference's global substitutions do not revisit what they insert
        value = MISSING_BEFORE.replace_all(&value, "${1}0:").into_owned();
        value = MISSING_AFTER.replace_all(&value, ":0$1").into_owned();
    }
    if XMP_DATE.is_match(&value) {
        value = XMP_DATE.replace(&value, "$1:$2:$3").replace('T', " ");
    }
    if let Some(at) = value.find(['+', '-']) {
        value.insert(at, ' ');
    }
    let words: Vec<&str> = value.split_whitespace().collect();
    let mut parts = Parts::default();
    let mut error = true;
    for (index, word) in words.iter().enumerate() {
        let numbers: Vec<&str> = NUMBER.find_iter(word).map(|found| found.as_str()).collect();
        if numbers.is_empty() {
            break;
        }
        let number = |text: &str| text.parse::<f64>().unwrap_or(0.0);
        let defined = |parts: &Parts, at: usize| parts.values[at].is_some();
        if let Some(sign) = word.strip_prefix(['+', '-']).map(|_| word.starts_with('-')) {
            if defined(&parts, 6) || numbers.len() > 2 {
                error = true;
                break;
            }
            let sign = if sign { -1.0 } else { 1.0 };
            parts.values[6] = Some(sign * number(numbers[0]));
            parts.values[7] = Some(sign * numbers.get(1).map_or(0.0, |text| number(text)));
        } else if words
            .get(index + 1)
            .is_some_and(|next| next.starts_with(|c: char| c.is_ascii_digit()))
            || (time.is_none()
                && numbers[0].len() >= 3
                && numbers[0][..3].bytes().all(|b| b.is_ascii_digit()))
            || time.is_some_and(|time| time.values[3].is_none()) && !defined(&parts, 0)
        {
            // a date, which comes first
            if parts.len() > 0 || numbers.len() > 3 || (time.is_none() && numbers.len() != 3) {
                error = true;
                break;
            }
            let mut numbers = numbers;
            let day = numbers.pop().expect("one number");
            parts.values[2] = Some(number(day));
            parts.values[1] = Some(numbers.pop().map_or(0.0, number));
            let year = numbers.pop();
            parts.values[0] = Some(year.map_or(0.0, number));
            parts.year = year.map(str::to_owned);
        } else {
            // a time, which cannot follow the timezone
            if defined(&parts, 3)
                || defined(&parts, 6)
                || numbers.len() > 3
                || (time.is_none() && !matches!(numbers.len(), 2 | 3))
            {
                error = true;
                break;
            }
            parts.values[3] = Some(number(numbers[0]));
            parts.values[4] = Some(numbers.get(1).map_or(0.0, |text| number(text)));
            parts.values[5] = Some(numbers.get(2).map_or(0.0, |text| number(text)));
            parts.second = numbers.get(2).map(|text| (*text).to_owned());
        }
        error = false;
    }
    if error || parts.len() == 0 {
        return None;
    }
    if let Some(time) = time {
        for (start, end) in [(0, 3), (3, 6), (6, 8)] {
            if time.values[start].is_some() && parts.values[start].is_none() {
                for value in &mut parts.values[start..end] {
                    *value = Some(0.0);
                }
            }
        }
    }
    Some(parts)
}

fn days_in_month(month: f64, year: f64) -> f64 {
    const DAYS: [f64; 12] = [31., 28., 31., 30., 31., 30., 31., 31., 30., 31., 30., 31.];
    let (mut month, mut year) = (month, year);
    while month < 1.0 {
        month += 12.0;
        year -= 1.0;
    }
    while month > 12.0 {
        month -= 12.0;
        year += 1.0;
    }
    if month != 2.0 || year % 4.0 != 0.0 {
        return DAYS[month as usize - 1];
    }
    if year % 100.0 != 0.0 || year % 400.0 == 0.0 {
        29.0
    } else {
        28.0
    }
}

fn sign(value: f64) -> f64 {
    if value > 0.0 {
        1.0
    } else if value < 0.0 {
        -1.0
    } else {
        0.0
    }
}

/// The reference's `ShiftComponents`.
fn shift_components(
    time: &Parts,
    shift: &Parts,
    direction: f64,
    decimals: i32,
) -> [Option<f64>; 8] {
    const MIN: [f64; 6] = [0., 1., 1., 0., 0., 0.];
    const MAX: [f64; 6] = [10000., 12., 28., 24., 60., 60.];
    let mut to = [None; 8];
    let mut carry = 0.0;
    for index in 0..time.len() {
        let mut value = time.get(index) + direction * shift.get(index) + carry;
        // fractions propagate down to the next component
        if value != value.trunc() && index < 5 {
            let whole = value.trunc();
            carry = (value - whole) * MAX[index + 1];
            value = whole;
        } else {
            carry = 0.0;
        }
        to[index] = Some(value);
    }
    if let Some(second) = to[5]
        && second != second.trunc()
    {
        let scale = 10f64.powi(decimals);
        to[5] = Some((second * scale + 0.5 * sign(second)).trunc() / scale);
    }
    let mut carry = 0.0;
    for index in (0..6).rev() {
        if time.values[index].is_none() {
            carry = 0.0;
            continue;
        }
        let Some(mut value) = to[index].map(|value| value + carry) else {
            continue;
        };
        carry = 0.0;
        let (min, max) = (MIN[index], MAX[index]);
        let month = |to: &[Option<f64>; 8], carry: f64| to[1].unwrap_or(0.0) + carry;
        let year = |to: &[Option<f64>; 8]| to[0].unwrap_or(0.0);
        if value < min {
            if index == 2 {
                loop {
                    carry -= 1.0;
                    value += days_in_month(month(&to, carry), year(&to));
                    if value >= 1.0 {
                        break;
                    }
                }
            } else {
                let fraction = (value - min) / max;
                carry = fraction.trunc();
                if carry > fraction {
                    carry -= 1.0;
                }
                value -= carry * max;
            }
        } else if value >= max + min {
            if index == 2 {
                loop {
                    let days = days_in_month(month(&to, carry), year(&to));
                    if value <= days {
                        break;
                    }
                    value -= days;
                    carry += 1.0;
                    if value <= 28.0 {
                        break;
                    }
                }
            } else {
                let fraction = (value - max - min) / max;
                carry = fraction.trunc();
                if carry <= fraction {
                    carry += 1.0;
                }
                value -= carry * max;
            }
        }
        to[index] = Some(value);
    }
    if let (Some(hours), Some(minutes)) = (to[6], to[7]) {
        let mut total = hours * 60.0 + minutes;
        total += 0.5 * sign(total);
        let hours = (total / 60.0).trunc();
        to[6] = Some(hours);
        to[7] = Some((total - hours * 60.0).trunc());
    }
    to
}

/// Whether a shift string is valid for a date/time tag, as the reference's
/// `CheckShift` tests it. `shift` carries its direction sign.
pub(crate) fn check_time(shift: &str) -> Result<(), String> {
    if !shift.starts_with(['+', '-']) {
        return Err("No shift direction".into());
    }
    time("2005:11:02 09:00:13.25-04:00", shift).map(|_| ())
}

/// Shifts a date/time in the reference's `YYYY:mm:dd HH:MM:SS` form by a
/// shift string that starts with its direction, keeping the layout of the
/// value. The reference's `ShiftTime` without a saved offset.
// shortcut: each value gets its own shift; the reference reuses the first
// value's offset for later items of the same tag, which only lists of dates
// would show. Upgrade with a date list that shifts across a month end.
pub(crate) fn time(value: &str, shift: &str) -> Result<String, String> {
    let (direction, shift) = match shift.strip_prefix('-') {
        Some(rest) => (-1.0, rest),
        None => (1.0, shift.strip_prefix('+').unwrap_or(shift)),
    };
    let invalid = || format!("Invalid time string ({value})");
    let mut time = split(value, None).ok_or_else(invalid)?;
    if time.year.as_deref() == Some("0000") {
        return Err("Can't shift from year 0000".into());
    }
    let decimals = time
        .second
        .as_deref()
        .and_then(|second| second.split_once('.'))
        .map_or(0, |(_, fraction)| fraction.len() as i32);
    let parts =
        split(shift, Some(&time)).ok_or_else(|| format!("Invalid shift string ({shift})"))?;
    let mut value = value.to_owned();
    // a 'Z' zone becomes +00:00 only when the zone itself shifts
    if parts.len() > 6 && time.len() <= 6 && value.ends_with('Z') {
        value.pop();
        value.push_str("+00:00");
        time.values[6] = Some(0.0);
        time.values[7] = Some(0.0);
    }
    let mut to = shift_components(&time, &parts, direction, decimals);

    // put the shifted components back in place of the old numbers
    static SIGNED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"[+-](?:\d+(?:\.\d*)?|\.\d+)").expect("signed number pattern")
    });
    let mut position = 0;
    for index in 0..to.len() {
        let (Some(old), Some(new)) = (time.values[index], to[index]) else {
            continue;
        };
        let (found, prefix) = if index == 6 {
            if old == new && time.values[7] == to[7] {
                break;
            }
            let Some(found) = SIGNED.find_at(&value, position) else {
                break;
            };
            let minutes = to[7].unwrap_or(0.0);
            let prefix = if new >= 0.0 && minutes >= 0.0 {
                "+"
            } else {
                to[6] = Some(-new);
                to[7] = Some(-minutes);
                "-"
            };
            (found, prefix)
        } else {
            let Some(found) = NUMBER.find_at(&value, position) else {
                break;
            };
            if old == new {
                position = found.end();
                continue;
            }
            (found, "")
        };
        let number = to[index].expect("shifted component");
        let text = found.as_str();
        let width = text.len() - prefix.len();
        let decimals = text.split_once('.').map(|(_, fraction)| fraction.len());
        let formatted = match decimals {
            Some(decimals) if decimals > 0 => format!("{prefix}{number:0width$.decimals$}"),
            _ => format!("{prefix}{:0width$}", number.trunc() as i64),
        };
        let range = found.range();
        position = range.start + formatted.len();
        value.replace_range(range, &formatted);
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shifts_like_the_reference() {
        // results the reference gives for the same values and shifts
        let cases = [
            (
                "2020:01:31 10:20:30.5+01:00",
                "+1",
                "2020:01:31 11:20:30.5+01:00",
            ),
            (
                "2020:01:31 10:20:30.5+01:00",
                "+0:0:1 1:0:0",
                "2020:02:01 11:20:30.5+01:00",
            ),
            (
                "2020:01:31 10:20:30.5+01:00",
                "+0:0:0 0:0:0+2:00",
                "2020:01:31 10:20:30.5+03:00",
            ),
            (
                "2020:01:31 10:20:30.5+01:00",
                "+0:0:0.25",
                "2020:01:31 10:20:30.8+01:00",
            ),
            (
                "2020:01:31 10:20:30.5+01:00",
                "-1:1:1",
                "2020:01:31 09:19:29.5+01:00",
            ),
            ("2020:01:01", "+1", "2020:01:02"),
            ("2020:01:01", "+1:0:0", "2021:01:01"),
            ("2020:01:01", "-1:0:0", "2019:01:01"),
            ("2020:02:28 23:59:59Z", "+0:0:1", "2020:02:29 00:00:00Z"),
            (
                "2020:02:28 23:59:59Z",
                "+1:0:0 0+1:00",
                "2021:02:28 23:59:59+01:00",
            ),
            ("2020:01:01", "-2020:01:01", "9999:11:30"),
        ];
        for (value, shift, expected) in cases {
            assert_eq!(
                time(value, shift).as_deref(),
                Ok(expected),
                "{value} {shift}"
            );
        }
        assert!(check_time("+1:0:0").is_ok());
        assert!(check_time("+x").is_err());
        assert!(check_time("1").is_err());
        assert_eq!(
            time("0000:01:01", "+1").unwrap_err(),
            "Can't shift from year 0000"
        );
    }
}
