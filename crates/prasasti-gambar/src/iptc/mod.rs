//! IPTC-IIM datasets (records 1 and 2), independent of the carrier.

mod catalog;
mod charset;
mod shift;
mod write;

use crate::{Group, Metadata, Tag, TagId, Value};

use self::catalog::Format::{Digits, Int, Text};
use self::catalog::{Format, dataset, display, is_date, is_time};
use self::charset::{Charset, DESIGNATION, utf8};

pub(crate) use catalog::label_index;
pub(crate) use write::{apply, writes};

/// Reads another non-standard IPTC block, keeping its distinct group.
pub(crate) fn extract_numbered(
    data: &[u8],
    output: &mut Metadata,
    count: &mut usize,
    unknown_tags: bool,
) -> Vec<String> {
    let first = output.tags.len();
    let warnings = extract(data, output, unknown_tags);
    *count += 1;
    let location: Box<str> = format!("IPTC{}", *count + 1).into();
    for tag in &mut output.tags[first..] {
        tag.location = Some(location.clone());
    }
    warnings
}

fn warn(warnings: &mut Vec<String>, message: &str) {
    if !warnings.iter().any(|item| item == message) {
        warnings.push(message.to_owned());
    }
}

/// Adds the reference's IPTC date/time composites and the EXIF
/// `DateTimeOriginal` fallback it builds from them.
pub(crate) fn composites(output: &mut Metadata) {
    let value = |name: &str| {
        output
            .get(&crate::TagSelector::qualified(Group::Iptc, name))
            .map(|tag| tag.value().to_string())
    };
    let pair = |date: &str, time: &str| Some(format!("{} {}", value(date)?, value(time)?));
    let created = pair("DateCreated", "TimeCreated");
    let digital = pair("DigitalCreationDate", "DigitalCreationTime");
    let original = output
        .get(&crate::TagSelector::named("DateTimeOriginal"))
        .is_none()
        .then(|| created.clone())
        .flatten();
    for (name, value) in [
        ("DateTimeCreated", created),
        ("DigitalCreationDateTime", digital),
        ("DateTimeOriginal", original),
    ] {
        if let Some(value) = value {
            output
                .tags
                .push(Tag::new(Group::Composite, name, Value::Text(value)));
        }
    }
}

/// Reformats `YYYYMMDD` dates and `HHMMSS+HHMM` times with colons.
fn convert(record: u8, id: u8, text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let digits = |range: std::ops::Range<usize>| {
        bytes
            .get(range)
            .is_some_and(|part| part.iter().all(u8::is_ascii_digit))
    };
    match (record, id) {
        _ if is_date(record, id) && bytes.len() == 8 && digits(0..8) => {
            Some(format!("{}:{}:{}", &text[..4], &text[4..6], &text[6..]))
        }
        _ if is_time(record, id) && digits(0..6) => {
            let mut time = format!("{}:{}:{}", &text[..2], &text[2..4], &text[4..6]);
            let zone = &text[6..];
            if zone.len() == 5
                && matches!(zone.as_bytes()[0], b'+' | b'-')
                && zone[1..].bytes().all(|byte| byte.is_ascii_digit())
            {
                time.push_str(&format!("{}:{}", &zone[..3], &zone[3..]));
            } else {
                time.push_str(zone);
            }
            Some(time)
        }
        _ => None,
    }
}

fn trim_nul(data: &[u8]) -> &[u8] {
    let end = data
        .iter()
        .rposition(|byte| *byte != 0)
        .map_or(0, |i| i + 1);
    &data[..end]
}

fn decode(format: Format, data: &[u8]) -> Value {
    match format {
        Int if data.len() <= 8 => Value::Unsigned(
            data.iter()
                .fold(0, |value, byte| (value << 8) | u64::from(*byte)),
        ),
        Text | Digits => Value::Text(utf8(trim_nul(data))),
        // the reference keeps an over-long integer as its bytes, which
        // read as text when they are printable
        Int if let Ok(text) = std::str::from_utf8(data)
            && !text
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r')) =>
        {
            Value::Text(text.to_owned())
        }
        _ => Value::Bytes(data.to_vec()),
    }
}

/// One dataset in stored order.
pub(crate) struct Field<'a> {
    pub record: u8,
    pub id: u8,
    pub data: &'a [u8],
    /// The header and data as stored.
    pub raw: &'a [u8],
}

/// Splits an IIM block into datasets. Stops at the first malformed dataset and
/// reports it, as the reference does; trailing NUL padding is accepted.
pub(crate) fn fields(bytes: &[u8]) -> (Vec<Field<'_>>, Option<String>) {
    let mut fields = Vec::new();
    let mut pos = 0;
    while pos + 5 <= bytes.len() {
        let [marker, record, id, high, low] = bytes[pos..pos + 5] else {
            unreachable!()
        };
        let start = pos;
        if marker != 0x1c {
            if marker == 0 && bytes[pos..].iter().all(|byte| *byte == 0) {
                break;
            }
            return (
                fields,
                Some(format!("Bad IPTC data tag (marker 0x{marker:x})")),
            );
        }
        pos += 5;
        let mut size = usize::from(u16::from_be_bytes([high, low]));
        if size & 0x8000 != 0 {
            let width = size & 0x7fff;
            let Some(extended) = bytes.get(pos..pos + width).filter(|_| width <= 8) else {
                break;
            };
            size = extended.iter().fold(0usize, |value, byte| {
                value.saturating_mul(256) | usize::from(*byte)
            });
            pos += width;
        }
        let Some(data) = pos.checked_add(size).and_then(|end| bytes.get(pos..end)) else {
            break;
        };
        fields.push(Field {
            record,
            id,
            data,
            raw: &bytes[start..pos + size],
        });
        pos += size;
    }
    (fields, None)
}

fn unknown(field: &Field<'_>) -> Option<Tag> {
    let table = match field.record {
        1 => "EnvelopeRecord",
        2 => "ApplicationRecord",
        3 => "NewsPhoto",
        7 => "PreObjectData",
        8 => "ObjectData",
        9 => "PostObjectData",
        240 => "FotoStation",
        _ => return None,
    };
    let data = field.data;
    let value = if matches!(data.len(), 1 | 2 | 4) && data.iter().any(|byte| *byte <= 8) {
        decode(Int, data)
    } else {
        Value::Text(utf8(data).replace('\0', ""))
    };
    let mut tag = Tag::new(Group::Iptc, format!("IPTC_{table}_{}", field.id), value);
    tag.id = TagId::Iptc(field.record, field.id);
    Some(tag)
}

pub(crate) fn extract(bytes: &[u8], output: &mut Metadata, unknown_tags: bool) -> Vec<String> {
    let (fields, warning) = fields(bytes);
    let first = output.tags.len();
    let mut warnings = Vec::new();
    let mut charset = Charset::default();
    for field in fields {
        let Some(&(record, id, name, format, list, ..)) = dataset(field.record, field.id) else {
            if unknown_tags {
                output.tags.extend(unknown(&field));
            }
            continue;
        };
        let mut raw = if format == Text && (2..7).contains(&record) {
            Value::Text(charset.decode(trim_nul(field.data), &mut warnings))
        } else {
            decode(format, field.data)
        };
        if (record, id) == DESIGNATION {
            charset = Charset::from_designation(trim_nul(field.data));
        }
        let converted = match &raw {
            Value::Text(text) => convert(record, id, text).map(Value::Text),
            _ => None,
        };
        if list {
            let item = converted.unwrap_or(raw);
            if let Some(existing) = output.tags[first..]
                .iter_mut()
                .find(|tag| tag.id == TagId::Iptc(record, id))
            {
                if let Value::List(items) = &mut existing.raw {
                    items.push(item);
                }
                continue;
            }
            raw = Value::List(vec![item]);
            let mut tag = Tag::new(Group::Iptc, name, raw);
            tag.id = TagId::Iptc(record, id);
            tag.list = true;
            output.tags.push(tag);
            continue;
        }
        let mut tag = Tag::new(Group::Iptc, name, raw);
        tag.id = TagId::Iptc(record, id);
        tag.display = if (record, id) == DESIGNATION {
            Some(charset::displayed_designation(&tag.raw.to_string()))
        } else {
            display(record, id, converted.as_ref().unwrap_or(&tag.raw))
        };
        tag.converted = converted;
        output.tags.push(tag);
    }
    warnings.extend(warning);
    warnings
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_integers_keep_printable_text() {
        assert_eq!(
            decode(Int, b"Custom Field 01"),
            Value::Text("Custom Field 01".into())
        );
        assert_eq!(decode(Int, &[0; 9]), Value::Bytes(vec![0; 9]));
    }

    #[test]
    fn lists_merge_and_dates_convert() {
        let mut block = Vec::new();
        for (id, data) in [
            (0u8, &b"\0\x02"[..]),
            (25, b"a"),
            (55, b"20040226"),
            (60, b"103055+0500"),
            (25, b"b\0"),
        ] {
            block.extend([0x1c, 2, id, 0, data.len() as u8]);
            block.extend(data);
        }
        block.extend([0; 3]);
        let mut metadata = Metadata::default();
        assert!(extract(&block, &mut metadata, false).is_empty());
        let values: Vec<_> = metadata
            .tags
            .iter()
            .map(|tag| tag.value().clone())
            .collect();
        assert_eq!(
            values,
            [
                Value::Unsigned(2),
                Value::List(vec!["a".into(), "b".into()]),
                "2004:02:26".into(),
                "10:30:55+05:00".into(),
            ]
        );
    }

    #[test]
    fn reads_declared_and_default_character_sets() {
        let datasets = |declaration: Option<&[u8]>| {
            let mut block = Vec::new();
            if let Some(declaration) = declaration {
                block.extend([0x1c, 1, 90, 0, u8::try_from(declaration.len()).unwrap()]);
                block.extend(declaration);
            }
            block.extend(b"\x1c\x02\x05\0\x03\xc3\xa9\x80");
            block
        };
        for (declaration, object_name, warning) in [
            (None, "Ã©€", None),
            (Some(charset::UTF8.as_bytes()), "é?", None),
            (
                Some(b"\x1b%Q".as_slice()),
                "é?",
                Some("Some IPTC characters not converted (unsupported CodedCharacterSet)"),
            ),
        ] {
            let mut metadata = Metadata::default();
            let warnings = extract(&datasets(declaration), &mut metadata, false);
            assert_eq!(warnings.first().map(String::as_str), warning);
            assert_eq!(
                metadata.tags.last().unwrap().value(),
                &Value::from(object_name)
            );
        }
    }

    #[test]
    fn bad_marker_is_reported() {
        let mut metadata = Metadata::default();
        let warning = extract(b"\x1c\x02\x05\x00\x01xZZZZZ", &mut metadata, false);
        assert_eq!(warning, ["Bad IPTC data tag (marker 0x5a)"]);
        assert_eq!(metadata.tags.len(), 1);
    }
}
