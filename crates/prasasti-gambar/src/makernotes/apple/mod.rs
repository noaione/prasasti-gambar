//! Apple maker notes.

mod tables;

pub(super) use tables::read;

use super::convert::numbers;

/// The nearer and farther focus distance, in metres.
fn distance_range(value: &Value) -> String {
    let mut range = numbers(value);
    range.truncate(2);
    if range.len() == 2 && range[0] > range[1] {
        range.reverse();
    }
    match range[..] {
        [near, far] => format!("{near:.2} - {far:.2} m"),
        _ => value.to_string(),
    }
}

use crate::Value;
