//! JVC maker notes.

mod tables;

pub(super) use tables::read;

/// NUL-separated parts, joined with commas.
fn nul_list(text: &str) -> String {
    text.split('\0')
        .map(str::trim_end)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    #[test]
    fn joins_nul_separated_parts() {
        assert_eq!(
            super::nul_list("CPU1 2.00\x000\0CPU2 0496\x000\0\0"),
            "CPU1 2.00, 0, CPU2 0496, 0"
        );
    }
}
