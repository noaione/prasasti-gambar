//! Primary FITS header cards, including the long-string convention.

use std::io::{ErrorKind, Read};
use std::sync::LazyLock;

use regex::Regex;

use super::blocks;
use crate::{Diagnostic, Error, Group, Metadata, ReadOptions, Tag};

const CARD: usize = 80;

pub(super) fn detect(data: &[u8]) -> bool {
    data.starts_with(b"SIMPLE  =                    T")
}

pub(super) fn read(input: &mut impl Read, options: &ReadOptions) -> Result<Metadata, Error> {
    static NUMBER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:[ED][+-]?\d+)?$").expect("FITS number")
    });
    let mut card = [0; CARD];
    if options.max_metadata_bytes < CARD as u64 {
        return Err(Error::LimitExceeded("metadata bytes"));
    }
    input.read_exact(&mut card)?;
    let mut output = blocks::file("FITS", "FITS", "image/fits");
    let mut pending: Option<(String, String)> = None;
    let mut offset = CARD as u64;
    loop {
        if offset + CARD as u64 > options.max_metadata_bytes {
            return Err(Error::LimitExceeded("metadata bytes"));
        }
        match input.read_exact(&mut card) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::UnexpectedEof => {
                warning(&mut output, offset, "Truncated FITS header");
                break;
            }
            Err(error) => return Err(error.into()),
        }
        let record = String::from_utf8_lossy(&card[..8]);
        let key = record.trim_end_matches(' ');
        let continuing = key == "CONTINUE";
        if !continuing {
            if let Some((name, value)) = pending.take() {
                push(&mut output, name, value + "&", false);
            }
            if key == "END" {
                break;
            }
            if !key
                .bytes()
                .all(|byte| matches!(byte, b'-' | b'_' | b'A'..=b'Z' | b'0'..=b'9'))
            {
                warning(&mut output, offset, "Format error in FITS header");
                break;
            }
        }
        let at = offset;
        offset += CARD as u64;
        if matches!(key, "COMMENT" | "HISTORY") {
            let text = String::from_utf8_lossy(&card[8..]);
            push(
                &mut output,
                tag_name(key),
                text.trim_end_matches(' ').into(),
                true,
            );
            continue;
        }
        if continuing && pending.is_none() {
            warning(&mut output, at, "Unexpected FITS CONTINUE keyword");
            continue;
        }
        if !continuing && card[8..10] != *b"= " {
            continue;
        }
        let text = String::from_utf8_lossy(&card[10..]);
        if let Some(value) = quoted(&text) {
            let (name, mut combined) = pending
                .take()
                .unwrap_or_else(|| (tag_name(key), String::new()));
            if let Some(part) = value.strip_suffix('&') {
                combined.push_str(part);
                pending = Some((name, combined));
            } else {
                combined.push_str(&value);
                push(&mut output, name, combined, false);
            }
        } else if continuing {
            warning(&mut output, at, "Invalid FITS CONTINUE value");
        } else {
            let value = text.split('/').next().unwrap_or_default().trim_matches(' ');
            if !value.is_empty() {
                let value = if NUMBER.is_match(value) {
                    value.replace(['D', 'E'], "e")
                } else {
                    value.into()
                };
                push(&mut output, tag_name(key), value, false);
            }
        }
    }
    Ok(output)
}

fn quoted(value: &str) -> Option<String> {
    let mut rest = value.strip_prefix('\'')?;
    let mut output = String::new();
    loop {
        let (piece, end) = rest.split_once('\'')?;
        output.push_str(piece);
        let Some(next) = end.strip_prefix('\'') else {
            output.truncate(output.trim_end_matches(' ').len());
            return Some(output);
        };
        output.push('\'');
        rest = next;
    }
}

fn tag_name(key: &str) -> String {
    let name = match key {
        "TELESCOP" => "Telescope",
        "BACKGRND" => "Background",
        "INSTRUME" => "Instrument",
        "DATE" => "CreateDate",
        "REFERENC" => "Reference",
        "DATE-OBS" => "ObservationDate",
        "TIME-OBS" => "ObservationTime",
        "DATE-END" => "ObservationDateEnd",
        "TIME-END" => "ObservationTimeEnd",
        _ => {
            let mut result = String::new();
            let mut upper = true;
            for ch in key.chars() {
                if ch == '_' {
                    upper = true;
                } else {
                    result.push(if upper { ch } else { ch.to_ascii_lowercase() });
                    upper = false;
                }
            }
            return result;
        }
    };
    name.into()
}

fn push(output: &mut Metadata, name: String, value: String, comment: bool) {
    let display = comment.then(|| value.trim_start_matches(' ').to_owned());
    let mut tag = Tag::new(Group::Fits, name, value.into());
    tag.display = display;
    output.tags.push(tag);
}

fn warning(output: &mut Metadata, offset: u64, message: &str) {
    output.diagnostics.push(Diagnostic {
        offset,
        message: message.into(),
        location: None,
    });
}
