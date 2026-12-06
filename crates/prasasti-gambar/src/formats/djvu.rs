//! DjVu IFF headers and plain or BZZ-compressed annotations.

use std::io::{Read, Seek, SeekFrom};
use std::ops::Range;

use super::{blocks, boxes};
use crate::{Diagnostic, Error, Group, Metadata, ReadOptions, Tag, Value, xmp};

pub(super) fn detect(head: &[u8]) -> bool {
    head.starts_with(b"AT&TFORM") && matches!(head.get(12..16), Some(b"DJVU" | b"DJVM"))
}

pub(super) fn read(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
) -> Result<Metadata, Error> {
    let file_end = input.seek(SeekFrom::End(0))?;
    let mut reader = Reader {
        options,
        budget: options.max_metadata_bytes,
        output: Metadata::default(),
    };
    let header = blocks::bytes(input, 4..16, &mut reader.budget)?;
    let end = 12 + u64::from(boxes::u32be(&header[4..]));
    if end < 16 || end > file_end {
        return Err(Error::InvalidContainer("invalid DjVu FORM length"));
    }
    let kind = if &header[8..] == b"DJVM" {
        "DJVU (multi-page)"
    } else {
        "DJVU"
    };
    reader.output = blocks::file(kind, "DJVU", "image/vnd.djvu");
    reader.scan(input, 16..end, 0)?;
    Ok(reader.output)
}

struct Reader<'a> {
    options: &'a ReadOptions,
    budget: u64,
    output: Metadata,
}

impl Reader<'_> {
    fn scan(
        &mut self,
        input: &mut (impl Read + Seek),
        span: Range<u64>,
        depth: usize,
    ) -> Result<(), Error> {
        if depth >= 64 {
            return Err(Error::LimitExceeded("DjVu FORM nesting"));
        }
        let mut at = span.start;
        while at < span.end {
            if span.end - at < 8 {
                return Err(Error::InvalidContainer("truncated DjVu chunk"));
            }
            let header = blocks::bytes(input, at..at + 8, &mut self.budget)?;
            let size = u64::from(boxes::u32be(&header[4..]));
            let start = at + 8;
            if size > span.end - start {
                return Err(Error::InvalidContainer("DjVu chunk exceeds its FORM"));
            }
            let end = start + size;
            match &header[..4] {
                b"FORM" if size >= 4 => {
                    let kind = blocks::bytes(input, start..start + 4, &mut self.budget)?;
                    let display = match kind.as_slice() {
                        b"DJVU" => Some("Single-page image"),
                        b"DJVM" => Some("Multi-page document"),
                        b"PM44" => Some("Color IW44"),
                        b"BM44" => Some("Grayscale IW44"),
                        b"DJVI" => Some("Shared component"),
                        b"THUM" => Some("Thumbnail image"),
                        _ => None,
                    };
                    self.tag(
                        "SubfileType",
                        String::from_utf8_lossy(&kind).as_ref(),
                        display,
                    );
                    self.scan(input, start + 4..end, depth + 1)?;
                }
                b"INFO" => {
                    let data = blocks::bytes(input, start..start + size.min(10), &mut self.budget)?;
                    self.info(&data);
                }
                b"INCL" => {
                    let data = blocks::bytes(input, start..end, &mut self.budget)?;
                    self.tag(
                        "IncludedFileID",
                        String::from_utf8_lossy(&data).as_ref(),
                        None,
                    );
                }
                b"ANTa" | b"ANTz" => {
                    let data = blocks::bytes(input, start..end, &mut self.budget)?;
                    if &header[..4] == b"ANTz" {
                        if let Ok(decoded) = djvu_bzz::bzz_decode(&data) {
                            self.budget = self
                                .budget
                                .checked_sub(decoded.len() as u64)
                                .ok_or(Error::LimitExceeded("metadata bytes"))?;
                            self.annotations(&decoded, start)?;
                        } else {
                            self.warn(start, "Error decoding CompressedAnnotation");
                        }
                    } else {
                        self.annotations(&data, start)?;
                    }
                }
                _ => {}
            }
            at = end.saturating_add(size & 1);
        }
        Ok(())
    }

    fn tag(&mut self, name: &str, value: impl Into<Value>, display: Option<&str>) {
        let mut tag = Tag::new(Group::DjVu, name, value.into());
        tag.display = display.map(str::to_owned);
        tag.priority = 0;
        self.output.tags.push(tag);
    }

    fn info(&mut self, data: &[u8]) {
        for (at, name) in [(0, "ImageWidth"), (2, "ImageHeight")] {
            if let Some(bytes) = data.get(at..at + 2) {
                self.tag(
                    name,
                    u32::from(u16::from_be_bytes([bytes[0], bytes[1]])),
                    None,
                );
            }
        }
        if let Some(&minor) = data.get(4) {
            let major = data.get(5).copied().unwrap_or(0);
            self.tag("DjVuVersion", format!("{major}.{minor}"), None);
        }
        if let Some(bytes) = data.get(6..8) {
            self.tag(
                "SpatialResolution",
                u32::from(u16::from_le_bytes([bytes[0], bytes[1]])),
                None,
            );
        }
        if let Some(&gamma) = data.get(8) {
            self.tag("Gamma", f64::from(gamma) / 10.0, None);
        }
        if let Some(&flags) = data.get(9) {
            let orientation = flags & 7;
            let display = match orientation {
                1 => "Horizontal (normal)".into(),
                2 => "Rotate 180".into(),
                5 => "Rotate 90 CW".into(),
                6 => "Rotate 270 CW".into(),
                other => format!("Unknown ({other})"),
            };
            self.tag("Orientation", u32::from(orientation), Some(&display));
        }
    }

    fn annotations(&mut self, mut bytes: &[u8], offset: u64) -> Result<(), Error> {
        while let Some(token) = token(&mut bytes, 0)? {
            let Token::List(list) = token else { continue };
            match list.as_slice() {
                [Token::Text(key), Token::Text(value), ..] if key == b"xmp" => {
                    blocks::Family::Xmp.extract(value, offset, &mut self.output, self.options);
                }
                [Token::Text(key), items @ ..] if key == b"metadata" => {
                    for item in items {
                        if let Token::List(pair) = item
                            && let [Token::Text(key), Token::Text(value), ..] = pair.as_slice()
                            && let Some(tag) = metadata_tag(key, value)
                        {
                            self.output.tags.push(tag);
                        } else {
                            self.warn(offset, "Ignored invalid metadata entry(s)");
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn warn(&mut self, offset: u64, message: &str) {
        self.output.diagnostics.push(Diagnostic {
            offset,
            message: message.into(),
            location: None,
        });
    }
}

enum Token {
    Text(Vec<u8>),
    List(Vec<Token>),
}

fn token(input: &mut &[u8], depth: usize) -> Result<Option<Token>, Error> {
    if depth >= 64 {
        return Err(Error::LimitExceeded("DjVu annotation nesting"));
    }
    *input = input.trim_ascii_start();
    let Some((&first, rest)) = input.split_first() else {
        return Ok(None);
    };
    match first {
        b')' => {
            *input = rest;
            Ok(None)
        }
        b'(' => {
            *input = rest;
            let mut items = Vec::new();
            while let Some(item) = token(input, depth + 1)? {
                items.push(item);
            }
            Ok(Some(Token::List(items)))
        }
        b'"' => {
            *input = rest;
            let mut chars = Vec::new();
            while let Some((&byte, rest)) = input.split_first() {
                *input = rest;
                match byte {
                    b'"' => return Ok(Some(Token::Text(chars))),
                    b'\\' => {
                        let Some((&escaped, rest)) = input.split_first() else {
                            break;
                        };
                        *input = rest;
                        let escaped = match escaped {
                            b'a' => 7,
                            b'b' => 8,
                            b'f' => 12,
                            b'n' => b'\n',
                            b'r' => b'\r',
                            b't' => b'\t',
                            b'\\' | b'"' => escaped,
                            _ => {
                                chars.push(b'\\');
                                escaped
                            }
                        };
                        chars.push(escaped);
                    }
                    _ => chars.push(byte),
                }
            }
            Ok(None)
        }
        _ => {
            let length = input
                .iter()
                .position(|&byte| byte.is_ascii_whitespace() || matches!(byte, b'(' | b')' | b'"'))
                .unwrap_or(input.len());
            let (word, rest) = input.split_at(length);
            *input = rest;
            Ok(Some(Token::Text(word.to_vec())))
        }
    }
}

fn metadata_tag(key: &[u8], value: &[u8]) -> Option<Tag> {
    let mut value = String::from_utf8_lossy(value).into_owned();
    let name = match key {
        b"annote" => "Annotation".into(),
        b"booktitle" => "BookTitle".into(),
        b"crossref" => "CrossRef".into(),
        b"eprint" => "EPrint".into(),
        b"howpublished" => "HowPublished".into(),
        b"url" => "URL".into(),
        b"CreationDate" | b"ModDate" => {
            value = xmp::convert_date(&value, false).unwrap_or(value);
            if key == b"CreationDate" {
                "CreateDate"
            } else {
                "ModifyDate"
            }
            .into()
        }
        b"Trapped" => {
            if value.starts_with('/') {
                value.remove(0);
            }
            "Trapped".into()
        }
        _ => {
            let key = key
                .iter()
                .copied()
                .filter(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'));
            let mut name: Vec<_> = key.collect();
            name.first_mut()?.make_ascii_uppercase();
            String::from_utf8(name).expect("ASCII DjVu metadata key")
        }
    };
    let mut tag = Tag::new(Group::DjVu, name, value.into());
    tag.location = Some("DjVu-Meta".into());
    Some(tag)
}
