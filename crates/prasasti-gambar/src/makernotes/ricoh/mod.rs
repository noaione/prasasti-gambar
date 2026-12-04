//! Ricoh maker notes.

mod tables;

pub(super) use tables::read;

/// `Rev0104` as `1.04`; other text unchanged.
fn revision(text: &str) -> String {
    match text.strip_prefix("Rev").map(str::parse::<u32>) {
        Some(Ok(number)) => format!("{:.2}", f64::from(number) / 100.0),
        _ => text.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn prints_revisions() {
        assert_eq!(super::revision("Rev0104"), "1.04");
        assert_eq!(super::revision("V1.0"), "V1.0");
    }
}
