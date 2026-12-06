//! Number formatting that matches Perl's default stringification.

/// Formats like Perl's `%.15g`, which the reference uses for computed values.
pub(crate) fn perl(value: f64) -> String {
    general(value, 15)
}

/// The reference's `ConvertUnixTime` with whole seconds.
pub(crate) fn unix_time(seconds: f64) -> String {
    if seconds == 0.0 {
        return "0000:00:00 00:00:00".into();
    }
    let mut whole = seconds.floor();
    let fraction = seconds - whole;
    // `%.0f` rounds half to even
    if fraction > 0.5 {
        whole += 1.0;
    }
    let days = (whole / 86400.0).floor() as i64;
    let rest = whole as i64 - days * 86400;
    let (year, month, day) = civil(days);
    format!(
        "{year:4}:{month:02}:{day:02} {:02}:{:02}:{:02}",
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

/// Days since 1970-01-01 to a proleptic Gregorian date.
fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}

/// Formats like C's `%.{precision}g`.
pub(crate) fn general(value: f64, precision: usize) -> String {
    let precision = precision.max(1);
    if value == 0.0 {
        return "0".into();
    }
    if !value.is_finite() {
        return value.to_string();
    }
    let scientific = format!("{value:.*e}", precision - 1);
    let (mantissa, exponent) = scientific.split_once('e').expect("exponent form");
    let exponent: i32 = exponent.parse().expect("integer exponent");
    if exponent < -4 || exponent >= precision as i32 {
        let mantissa = mantissa.trim_end_matches('0').trim_end_matches('.');
        let sign = if exponent < 0 { '-' } else { '+' };
        return format!("{mantissa}e{sign}{:02}", exponent.abs());
    }
    let decimals = usize::try_from(precision as i32 - 1 - exponent).unwrap_or(0);
    let fixed = format!("{value:.decimals$}");
    if fixed.contains('.') {
        fixed.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        fixed
    }
}

/// The reference's `Rationalize`, up to `max` (`0xffffffff` for unsigned
/// rationals, `0x7fffffff` for signed ones).
pub(crate) fn rationalize(value: f64, max: u32) -> (i64, i64) {
    let max = f64::from(max);
    if value == 0.0 {
        return (0, 1);
    }
    let sign = if value < 0.0 { -1 } else { 1 };
    let value = value.abs();
    let mut fractions: Vec<f64> = Vec::new();
    let mut frac = value;
    let mut best: Option<(f64, f64)> = None;
    loop {
        let (mut n, mut d) = ((frac + 0.5).trunc(), 1.0);
        for f in &fractions {
            (n, d) = (f * n + d, n);
        }
        if n > max || d > max {
            if best.is_some() {
                break;
            }
            return if value < 1.0 {
                (sign, max as i64)
            } else {
                (sign * max as i64, 1)
            };
        }
        best = Some((n, d));
        if ((n / d - value) / value).abs() < 1e-8 {
            break;
        }
        let whole = frac.trunc();
        fractions.insert(0, whole);
        frac -= whole;
        if frac == 0.0 {
            break;
        }
        frac = 1.0 / frac;
    }
    let (n, d) = best.expect("one candidate");
    (sign * n as i64, d as i64)
}

/// The reference's `IsFloat`.
pub(crate) fn is_float(text: &str) -> bool {
    let body = text.strip_prefix(['+', '-']).unwrap_or(text);
    let (mantissa, exponent) = match body.find(['e', 'E']) {
        Some(at) => (&body[..at], Some(&body[at + 1..])),
        None => (body, None),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = |part: &str| part.bytes().all(|b| b.is_ascii_digit());
    let starts = whole.bytes().next().is_some_and(|b| b.is_ascii_digit())
        || (whole.is_empty() && fraction.bytes().next().is_some_and(|b| b.is_ascii_digit()));
    starts
        && digits(whole)
        && digits(fraction)
        && exponent.is_none_or(|e| {
            let e = e.strip_prefix(['+', '-']).unwrap_or(e);
            !e.is_empty() && digits(e)
        })
}

/// Perl's numeric value of a string: its leading number, or zero.
pub(crate) fn numify(text: &str) -> f64 {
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

/// Perl's `%.Nd`: at least `digits` digits, zero-padded after the sign.
pub(crate) fn precision_int(value: i64, digits: usize) -> String {
    let sign = if value < 0 { "-" } else { "" };
    format!("{sign}{:0digits$}", value.unsigned_abs())
}

#[cfg(test)]
mod tests {
    use super::perl;

    #[test]
    fn matches_perl() {
        assert_eq!(perl(0.00999 * 100.0), "0.999");
        assert_eq!(perl(-0.0), "0");
        assert_eq!(perl(72.0), "72");
        assert_eq!(perl(1e-5), "1e-05");
        assert_eq!(perl(1.5e20), "1.5e+20");
        assert_eq!(perl(2.0 / 3.0), "0.666666666666667");
        assert_eq!(super::general(0.0456, 2), "0.046");
        assert_eq!(super::general(123.0, 2), "1.2e+02");
    }
}
