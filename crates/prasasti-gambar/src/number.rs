//! Number formatting that matches Perl's default stringification.

/// Formats like Perl's `%.15g`, which the reference uses for computed values.
pub(crate) fn perl(value: f64) -> String {
    general(value, 15)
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
