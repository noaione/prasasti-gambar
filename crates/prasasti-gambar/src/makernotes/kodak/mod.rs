//! Kodak maker notes.

mod tables;

pub(super) use tables::read;

fn month_day(words: &[i64]) -> String {
    let [month, day] = words else {
        return String::new();
    };
    format!("{month:02}:{day:02}")
}

fn time_created(words: &[i64]) -> String {
    let [hour, minute, second, fraction] = words else {
        return String::new();
    };
    format!("{hour:02}:{minute:02}:{second:02}.{fraction:02}")
}

fn stamp_mode(code: i64) -> String {
    if code == 0 {
        return "Off".into();
    }
    format!("Mode {code}")
}
