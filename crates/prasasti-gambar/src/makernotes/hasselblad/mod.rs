//! Hasselblad maker notes.

mod tables;

pub(super) use tables::read;

/// AF mode from the text of the AF debug block: 0 is manual, 1 autofocus.
fn af_debug_focus(text: &[u8]) -> Option<i64> {
    if text.starts_with(b"AF_DEBUG_INFO: no valid AF debug info, maybe MF") {
        Some(0)
    } else {
        text.starts_with(b"AF_DEBUG_INFO: focus point").then_some(1)
    }
}

/// The seven words of an AF box, labelled.
fn print_af_box(value: &str) -> String {
    match value.split(' ').collect::<Vec<_>>()[..] {
        [a, b, c, d, e, f, g]
            if [a, b, c, d, e, f, g]
                .iter()
                .all(|w| !w.is_empty() && w.bytes().all(|b| b.is_ascii_digit())) =>
        {
            format!("Count={a} Center={b},{c} Size={d},{e} Unknown={f},{g}")
        }
        _ => value.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_af_box_and_debug_text() {
        assert_eq!(
            print_af_box("1 5000 5000 300 400 0 0"),
            "Count=1 Center=5000,5000 Size=300,400 Unknown=0,0"
        );
        assert_eq!(print_af_box("1 2"), "1 2");
        assert_eq!(af_debug_focus(b"AF_DEBUG_INFO: focus point 3"), Some(1));
        assert_eq!(af_debug_focus(b"GAIN"), None);
    }
}
