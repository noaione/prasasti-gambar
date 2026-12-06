//! Portable bitmaps, graymaps and pixmaps (P1 through P6).

use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};

use crate::{
    Edit, EditOutcome, Error, Group, Metadata, ReadOptions, Tag, Value, WriteReport, exif,
};

use super::blocks;

pub(crate) fn detect(head: &[u8]) -> bool {
    matches!(head, [b'P', b'1'..=b'6', space, ..] if space.is_ascii_whitespace())
}

struct Header {
    digit: u8,
    dimensions: [String; 2],
    max: Option<String>,
    comment: Option<String>,
    end: u64,
}

fn peek(reader: &mut impl BufRead) -> Result<Option<u8>, Error> {
    Ok(reader.fill_buf()?.first().copied())
}

fn separators(reader: &mut impl BufRead, comments: &mut Vec<String>) -> Result<(), Error> {
    while let Some(byte) = peek(reader)? {
        if byte.is_ascii_whitespace() {
            reader.consume(1);
        } else if byte == b'#' {
            reader.consume(1);
            let mut text = Vec::new();
            reader.read_until(b'\n', &mut text)?;
            let text = String::from_utf8_lossy(&text).into_owned();
            let text = text.strip_prefix(' ').unwrap_or(&text);
            comments.push(text.trim_end_matches(['\n', '\r']).to_owned());
        } else {
            break;
        }
    }
    Ok(())
}

fn number(reader: &mut impl BufRead) -> Result<String, Error> {
    let mut value = String::new();
    while let Some(byte) = peek(reader)?.filter(u8::is_ascii_digit) {
        value.push(char::from(byte));
        reader.consume(1);
    }
    if value.parse::<u64>().is_err() || !peek(reader)?.is_some_and(|b| b.is_ascii_whitespace()) {
        return Err(Error::InvalidContainer("invalid Netpbm header field"));
    }
    Ok(value)
}

fn scan(input: &mut (impl Read + Seek), limit: u64) -> Result<Header, Error> {
    input.rewind()?;
    let mut reader = BufReader::new(input.take(limit));
    let mut prefix = [0; 3];
    reader.read_exact(&mut prefix)?;
    if !detect(&prefix) {
        return Err(Error::UnsupportedFormat);
    }
    let digit = prefix[1];
    let mut comments = Vec::new();
    separators(&mut reader, &mut comments)?;
    let width = number(&mut reader)?;
    separators(&mut reader, &mut comments)?;
    let height = number(&mut reader)?;
    let max = if matches!(digit, b'1' | b'4') {
        reader.consume(1);
        None
    } else {
        separators(&mut reader, &mut comments)?;
        let max = number(&mut reader)?;
        reader.consume(1);
        Some(max)
    };
    let end = limit - reader.get_ref().limit() - reader.buffer().len() as u64;
    Ok(Header {
        digit,
        dimensions: [width, height],
        max,
        comment: (!comments.is_empty()).then(|| comments.join("\n")),
        end,
    })
}

pub(crate) fn read(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
) -> Result<Metadata, Error> {
    let header = scan(input, options.max_metadata_bytes)?;
    let (kind, mime) = match header.digit {
        b'1' | b'4' => ("PBM", "image/x-portable-bitmap"),
        b'2' | b'5' => ("PGM", "image/x-portable-graymap"),
        _ => ("PPM", "image/x-portable-pixmap"),
    };
    let mut output = blocks::file(kind, kind, mime);
    if let Some(comment) = header.comment {
        if comment.starts_with("<seal seal=") {
            crate::xmp::extract_seal(comment.as_bytes(), &mut output);
        } else {
            let mut tag = Tag::new(Group::File, "Comment", comment.into());
            tag.priority = 0;
            output.tags.push(tag);
        }
    }
    for (name, number) in ["ImageWidth", "ImageHeight", "MaxVal"]
        .into_iter()
        .zip(header.dimensions.into_iter().chain(header.max))
    {
        let number = number.parse::<u64>().expect("validated decimal number");
        output
            .tags
            .push(Tag::new(Group::File, name, Value::Unsigned(number)));
    }
    exif::composites(&mut output);
    Ok(output)
}

pub(crate) fn rewrite(
    input: &mut (impl Read + Seek),
    output: &mut impl Write,
    edits: &[Edit],
) -> Result<WriteReport, Error> {
    let mut header = scan(input, ReadOptions::default().max_metadata_bytes)?;
    let mut outcomes = vec![EditOutcome::Absent; edits.len()];
    for (edit, outcome) in edits.iter().zip(&mut outcomes) {
        if edit.is_clear_all() {
            if header.comment.take().is_some() {
                *outcome = EditOutcome::Applied;
            }
            continue;
        }
        let Some(selector) = edit.selector() else {
            continue;
        };
        if edit.on_items()
            || selector.group.is_some_and(|group| group != Group::File)
            || !selector.name.eq_ignore_ascii_case("Comment")
        {
            return Err(Error::UnsupportedTag(selector.clone()));
        }
        let value = match edit {
            Edit::Set(_, Value::Text(value)) => Some(value.clone()),
            Edit::Set(..) => {
                return Err(Error::InvalidValue {
                    tag: selector.clone(),
                    reason: "a Netpbm comment takes a string",
                });
            }
            _ => None,
        };
        if header.comment.is_some() || value.is_some() {
            header.comment = value;
            *outcome = EditOutcome::Applied;
        }
    }
    let changed = outcomes.contains(&EditOutcome::Applied);
    if changed {
        writeln!(output, "P{}", char::from(header.digit))?;
        if let Some(comment) = header.comment {
            writeln!(output, "# {}", comment.replace('\n', "\n# "))?;
        }
        let [width, height] = header.dimensions;
        writeln!(output, "{width} {height}")?;
        if let Some(max) = header.max {
            writeln!(output, "{max}")?;
        }
    }
    input.seek(SeekFrom::Start(if changed { header.end } else { 0 }))?;
    io::copy(input, output)?;
    Ok(WriteReport {
        outcomes,
        warnings: Vec::new(),
    })
}
