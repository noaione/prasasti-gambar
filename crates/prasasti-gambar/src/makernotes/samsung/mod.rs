//! Samsung maker notes and the integer fields encoded with the camera's key.

mod tables;

pub(super) use tables::read;

use super::convert::integers;
use crate::Value;

fn first_number(value: &Value) -> f64 {
    crate::number::numify(&value.to_string())
}

fn crypt(value: &Value, key: &[i64], format: &str, salts: &[(usize, bool)]) -> Option<Value> {
    let (min, max) = match format {
        "int16u" => (0, i64::from(u16::MAX)),
        "int16s" => (i64::from(i16::MIN), i64::from(i16::MAX)),
        "int32u" => (0, i64::from(u32::MAX)),
        "int32s" => (i64::from(i32::MIN), i64::from(i32::MAX)),
        _ => return None,
    };
    if key.is_empty() {
        return None;
    }
    let mut values = integers(value);
    let multiple = salts.len() > 1;
    let start = usize::from(multiple);
    let step = if multiple {
        let count = usize::try_from(*values.first()?).ok()?;
        if count == 0 { values.len() } else { count }
    } else {
        values.len().max(1)
    };
    for (index, value) in values.iter_mut().skip(start).enumerate() {
        // the last salt covers the rest, its key position still counting up
        let segment = (index / step).min(salts.len() - 1);
        let (salt, subtract) = salts[segment];
        let change = key[(salt + index - segment * step) % key.len()];
        let change = if subtract { -change } else { change };
        *value = (*value - min + change).rem_euclid(max - min + 1) + min;
    }
    match values.as_slice() {
        [value] => Some((*value).into()),
        _ => Some(values.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::crypt;
    use crate::Value;

    #[test]
    fn decrypts_as_the_reference() {
        let key = [10, 20, 30, 40, 50, 60, 70];
        let list = |values: &[i64]| Value::from(values.to_vec());
        // two salts: the second, subtracted, covers the rest of the array
        assert_eq!(
            crypt(
                &list(&[2, 1, 2, 3, 4, 5, 6, 7, 8]),
                &key,
                "int16u",
                &[(1, false), (2, true)]
            ),
            Some(list(&[2, 21, 32, 65509, 65500, 65491, 65482, 65473, 65534]))
        );
        assert_eq!(
            crypt(&list(&[65530, 3, 7]), &key, "int16u", &[(4, false)]),
            Some(list(&[44, 63, 77]))
        );
        // a zero count leaves the first salt over everything
        assert_eq!(
            crypt(
                &list(&[0, 5, 6, 7]),
                &key,
                "int16s",
                &[(3, false), (5, false)]
            ),
            Some(list(&[0, 45, 56, 67]))
        );
    }
}
