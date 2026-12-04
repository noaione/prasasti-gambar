//! Character coding for IIM text records.

pub(super) const DESIGNATION: (u8, u8) = (1, 90);
pub(super) const UTF8: &str = "\x1b%G";

const LATIN: [char; 32] = [
    '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}',
    '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
];

#[derive(Default, Clone, Copy)]
pub(super) enum Charset {
    #[default]
    Latin,
    Utf8,
    Unrecognized,
}

fn warn(warnings: &mut Vec<String>, message: &str) {
    if !warnings.iter().any(|item| item == message) {
        warnings.push(message.to_owned());
    }
}

impl Charset {
    pub(super) fn is_latin(self) -> bool {
        matches!(self, Self::Latin)
    }

    pub(super) fn from_designation(data: &[u8]) -> Self {
        match data {
            bytes if bytes == UTF8.as_bytes() => Self::Utf8,
            bytes if bytes.starts_with(b"\x1b%") => Self::Unrecognized,
            _ => Self::Latin,
        }
    }

    pub(super) fn decode(&mut self, data: &[u8], warnings: &mut Vec<String>) -> String {
        if data.is_ascii() {
            return String::from_utf8_lossy(data).into_owned();
        }
        match self {
            Self::Latin if data.iter().any(|b| matches!(b, 0x14 | 0x15 | 0x1b)) => {
                warn(
                    warnings,
                    "Some IPTC characters not converted (ISO 2022 shifting not supported)",
                );
            }
            Self::Latin => {
                return data
                    .iter()
                    .map(|&b| match b {
                        0x80..=0x9f => LATIN[usize::from(b - 0x80)],
                        _ => char::from(b),
                    })
                    .collect();
            }
            Self::Unrecognized => self.unsupported(warnings),
            Self::Utf8 => {}
        }
        utf8(data)
    }

    pub(super) fn encode(&mut self, text: &str, warnings: &mut Vec<String>) -> Vec<u8> {
        if text.is_ascii() {
            return text.as_bytes().to_vec();
        }
        match self {
            Self::Unrecognized => self.unsupported(warnings),
            Self::Latin => {
                return text
                    .chars()
                    .map(|ch| {
                        if (ch as u32) < 0x80 || matches!(ch, '\u{a0}'..='\u{ff}') {
                            ch as u8
                        } else if let Some(index) = LATIN.iter().position(|&c| c == ch) {
                            0x80 + index as u8
                        } else {
                            warn(warnings, "Some character(s) could not be encoded in Latin");
                            b'?'
                        }
                    })
                    .collect();
            }
            Self::Utf8 => {}
        }
        text.as_bytes().to_vec()
    }

    fn unsupported(&mut self, warnings: &mut Vec<String>) {
        warn(
            warnings,
            "Some IPTC characters not converted (unsupported CodedCharacterSet)",
        );
        *self = Self::Utf8;
    }
}

pub(super) fn utf8(data: &[u8]) -> String {
    let mut text = String::new();
    for chunk in data.utf8_chunks() {
        text.push_str(chunk.valid());
        if !chunk.invalid().is_empty() {
            text.push('?');
        }
    }
    text
}

pub(super) fn displayed_designation(text: &str) -> String {
    if text == UTF8 {
        return "UTF8".into();
    }
    let mut display = String::new();
    for ch in text.chars() {
        if ch == '\x1b' {
            if !display.is_empty() {
                display.push_str(", ");
            }
            display.push_str("ESC");
        } else {
            if !display.is_empty() {
                display.push(' ');
            }
            display.push(ch);
        }
    }
    display
}

pub(super) fn written_designation(text: &str) -> String {
    if text.eq_ignore_ascii_case("UTF8") || text.eq_ignore_ascii_case("UTF-8") {
        return UTF8.into();
    }
    let mut result = String::new();
    for part in text.split(',') {
        let part = part.trim();
        if part
            .get(..3)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("ESC"))
        {
            result.push('\x1b');
            result.extend(part[3..].chars().filter(|&ch| ch != ' '));
        } else {
            return text.to_owned();
        }
    }
    result
}
