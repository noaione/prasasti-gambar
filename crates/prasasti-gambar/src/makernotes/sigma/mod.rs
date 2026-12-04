//! Sigma maker notes.

mod tables;

pub(crate) use tables::lens_type;
pub(super) use tables::read;

fn note_version(data: &[u8]) -> f64 {
    if data.starts_with(b"SIGMA\0\0\0") {
        return data.get(9).copied().map(f64::from).unwrap_or(-1.0);
    }
    -1.0
}

fn strip_field(value: &str, field: &str) -> String {
    match value.split_once(field) {
        Some((before, after)) => format!(
            "{before}{}",
            after.trim_start_matches(|ch: char| ch.is_ascii_whitespace())
        ),
        None => value.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_binary_header_version() {
        assert_eq!(note_version(b"SIGMA\0\0\0\x01\x04"), 4.0);
        assert_eq!(note_version(b"FOVEON\0\0\x01\x03"), -1.0);
        assert_eq!(note_version(b"SIGMA\0\0\0"), -1.0);
    }
}
