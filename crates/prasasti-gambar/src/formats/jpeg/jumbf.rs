//! JUMBF boxes carried by JPEG APP11 packets.

use std::collections::BTreeMap;
use std::io::Cursor;

use ciborium::Value as Cbor;
use serde_json::Value as Json;

use crate::formats::boxes;
use crate::photoshop::hex;
use crate::{Diagnostic, Group, Metadata, ReadOptions, Tag, Value};

const MAX_DEPTH: usize = 32;

#[derive(Default)]
pub(super) struct App11 {
    pending: BTreeMap<u16, Packets>,
    documents: usize,
}

struct Packets {
    length: u64,
    header: Vec<u8>,
    payload_bytes: u64,
    chunks: BTreeMap<u32, Vec<u8>>,
}

impl App11 {
    pub(super) fn segment(
        &mut self,
        data: &[u8],
        offset: u64,
        output: &mut Metadata,
        options: &ReadOptions,
    ) {
        let Some(([b'J', b'P', en0, en1, seq @ ..], header)) = data.split_at_checked(8) else {
            return;
        };
        // LBox and TBox are repeated at the start of every fragment.
        let Some((size, tail)) = header.split_first_chunk::<4>() else {
            return;
        };
        let mut length = u64::from(u32::from_be_bytes(*size));
        match tail {
            [b'j', b'u', b'm', b'b', ..] => {}
            [b'b', b'm', b'u', b'j', ..] => {
                warn(
                    output,
                    offset,
                    "Wrong byte order in C2PA APP11 JUMBF header",
                );
                length = u64::from(u32::from_le_bytes(*size));
            }
            _ => return,
        }
        let (length, width) = match length {
            1 if header.len() >= 16 => (u64::from_be_bytes(header[8..16].try_into().unwrap()), 16),
            _ => (length, 8),
        };
        if length < width as u64 {
            warn(output, offset, "Invalid JUMBF segment");
            return;
        }
        let sequence = boxes::u32be(seq);
        if sequence > 10000 {
            warn(output, offset, "Invalid JUMBF sequence number");
            return;
        }

        let instance = u16::from_be_bytes([*en0, *en1]);
        let packets = self.pending.entry(instance).or_insert_with(|| {
            let mut header = header[..width].to_vec();
            if width == 8 {
                header[..4].copy_from_slice(&(length as u32).to_be_bytes());
            }
            header[4..8].copy_from_slice(b"jumb");
            Packets {
                length,
                header,
                payload_bytes: 0,
                chunks: BTreeMap::new(),
            }
        });
        if packets.length != length || packets.header.len() != width {
            warn(output, offset, "Invalid JUMBF segment");
            return;
        }
        if packets.chunks.contains_key(&sequence) {
            warn(output, offset, "Duplicate JUMBF sequence number");
            return;
        }
        if sequence == 0 {
            warn(
                output,
                offset,
                "Incorrect JUMBF sequence numbering (should start from 1, not 0)",
            );
        }
        let chunk = &header[width..];
        packets.payload_bytes += chunk.len() as u64;
        packets.chunks.insert(sequence, chunk.to_vec());
        let first = *packets.chunks.first_key_value().unwrap().0;
        let last = *packets.chunks.last_key_value().unwrap().0;
        if first > 1
            || (last - first + 1) as usize != packets.chunks.len()
            || packets.payload_bytes + width as u64 != length
        {
            return;
        }
        let packets = self.pending.remove(&instance).unwrap();
        let mut bytes = packets.header;
        bytes.reserve(packets.payload_bytes as usize);
        for chunk in packets.chunks.into_values() {
            bytes.extend(chunk);
        }
        self.documents += 1;
        let mut box_reader = Reader {
            output,
            offset,
            unknown_tags: options.unknown_tags,
        };
        box_reader.read(&bytes[width..], &mut vec![self.documents]);
        if options.extract_jumbf_blocks {
            box_reader.tag("JUMBF", "JUMBF", Value::Bytes(bytes), &[]);
        }
    }

    pub(super) fn finish(self, offset: u64, output: &mut Metadata) {
        if !self.pending.is_empty() {
            warn(output, offset, "Invalid JUMBF size or missing JUMBF chunk");
        }
    }
}

fn warn(output: &mut Metadata, offset: u64, message: &str) {
    output.diagnostics.push(Diagnostic {
        offset,
        message: message.into(),
    });
}

struct Reader<'a> {
    output: &'a mut Metadata,
    offset: u64,
    unknown_tags: bool,
}

impl Reader<'_> {
    fn tag(
        &mut self,
        location: &str,
        name: impl Into<String>,
        value: Value,
        path: &[usize],
    ) -> &mut Tag {
        let mut tag = Tag::new(Group::Jumbf, name, value);
        if location != "JUMBF" {
            tag.location = Some(location.into());
        }
        if !path.is_empty() {
            tag.document = Some(path.into());
        }
        self.output.tags.push(tag);
        self.output.tags.last_mut().unwrap()
    }

    fn warn(&mut self, message: &str) {
        warn(self.output, self.offset, message);
    }

    fn read(&mut self, bytes: &[u8], path: &mut Vec<usize>) {
        if path.len() > MAX_DEPTH {
            self.warn("JUMBF nesting limit exceeded");
            return;
        }
        let Ok(children) = boxes::scan(&mut Cursor::new(bytes), 0..bytes.len() as u64) else {
            self.warn("Invalid JUMBF box");
            return;
        };
        let mut child = 0;
        let mut label = String::new();
        for entry in children {
            let data = &bytes[entry.data.start as usize..entry.data.end as usize];
            match &entry.id {
                b"jumb" => {
                    child += 1;
                    path.push(child);
                    self.read(data, path);
                    path.pop();
                }
                b"jumd" => label = self.description(data, path),
                b"bfdb" => {
                    if let Some((_, data)) = data.split_first() {
                        let text = crate::exif::fix_utf8(data);
                        self.binary_tag(
                            &label,
                            "Type",
                            "BinaryDataType",
                            text.trim_end_matches('\0').replacen('\0', ", ", 1).into(),
                            path,
                        );
                    }
                }
                b"bidb" => self.binary_tag(
                    &label,
                    "Data",
                    "BinaryData",
                    Value::Bytes(data.to_vec()),
                    path,
                ),
                b"c2sh" => self.binary_tag(&label, "Salt", "C2PASaltHash", hex(data).into(), path),
                b"json" => match serde_json::from_slice(data) {
                    Ok(value) => self.fields("JSON", json_value(value), path),
                    Err(_) => self.warn("Invalid JUMBF JSON data"),
                },
                b"cbor" => {
                    let mut rest = data;
                    while !rest.is_empty() && rest[0] != 0 {
                        match ciborium::de::from_reader_with_recursion_limit(&mut rest, MAX_DEPTH) {
                            Ok(value) => self.fields("CBOR", cbor_value(value), path),
                            Err(_) => {
                                self.warn("Invalid JUMBF CBOR data");
                                break;
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn binary_tag(
        &mut self,
        label: &str,
        suffix: &str,
        fallback: &str,
        value: Value,
        path: &[usize],
    ) {
        let name = if label.is_empty() {
            fallback.into()
        } else {
            format!("{label}{suffix}")
        };
        self.tag("Jpeg2000", name, value, path);
    }

    fn description(&mut self, data: &[u8], path: &[usize]) -> String {
        let Some((uuid, [flags, rest @ ..])) = data.split_at_checked(16) else {
            self.warn("Truncated JUMD directory");
            return String::new();
        };
        let raw = hex(uuid);
        let fourcc = if uuid[..4].iter().all(u8::is_ascii_alphanumeric) {
            format!("({})", crate::exif::fix_utf8(&uuid[..4]))
        } else {
            raw[..8].into()
        };
        let display = format!("{fourcc}-{}-{}-{}", &raw[8..12], &raw[12..16], &raw[16..]);
        self.tag("JUMBF", "JUMDType", raw.into(), path).display = Some(display);

        if self.unknown_tags {
            let flags = u32::from(*flags);
            let names = [
                (0, "Requestable"),
                (1, "Label"),
                (2, "ID"),
                (3, "Signature"),
            ];
            self.tag("JUMBF", "JUMDToggles", flags.into(), path).display =
                Some(super::app::bits(&names, "(none)", flags));
        }
        let mut rest = rest;
        let mut label = String::new();
        if flags & 2 != 0 {
            let Some(end) = rest.iter().position(|byte| *byte == 0) else {
                self.warn("Missing JUMD label terminator");
                return label;
            };
            let text = crate::exif::fix_utf8(&rest[..end]);
            label = tag_name(&text, true);
            self.tag("JUMBF", "JUMDLabel", text.into(), path);
            rest = &rest[end + 1..];
        }
        if flags & 4 != 0 {
            let Some((id, tail)) = rest.split_at_checked(4) else {
                self.warn("Missing JUMD ID");
                return label;
            };
            self.tag("JUMBF", "JUMDID", boxes::u32be(id).into(), path);
            rest = tail;
        }
        if flags & 8 != 0 {
            let Some((signature, tail)) = rest.split_at_checked(32) else {
                self.warn("Missing JUMD signature");
                return label;
            };
            self.tag(
                "JUMBF",
                "JUMDSignature",
                Value::Bytes(signature.to_vec()),
                path,
            )
            .display = Some(hex(signature));
            rest = tail;
        }
        if !rest.is_empty() {
            match boxes::scan(&mut Cursor::new(rest), 0..rest.len() as u64) {
                Ok(entries) => {
                    for entry in entries {
                        if &entry.id == b"c2sh" {
                            let salt = &rest[entry.data.start as usize..entry.data.end as usize];
                            self.binary_tag(&label, "Salt", "C2PASaltHash", hex(salt).into(), path);
                        }
                    }
                }
                Err(_) => self.warn("Invalid JUMD private box"),
            }
        }
        label
    }

    fn fields(&mut self, location: &str, value: Value, path: &[usize]) {
        let mut lists = BTreeMap::new();
        match value {
            Value::Struct(fields) => {
                for (name, value) in fields {
                    self.field(location, &name, value, path, false, &mut lists);
                }
            }
            Value::List(values) => {
                for (index, value) in values.into_iter().enumerate() {
                    self.field(
                        location,
                        &format!("Item{index}"),
                        value,
                        path,
                        false,
                        &mut lists,
                    );
                }
            }
            _ => {}
        }
        for index in lists.into_values() {
            let tag = &mut self.output.tags[index];
            let Value::List(values) = &tag.raw else {
                unreachable!()
            };
            tag.display = Some(
                values
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", "),
            );
        }
    }

    fn field(
        &mut self,
        location: &str,
        key: &str,
        value: Value,
        path: &[usize],
        list: bool,
        lists: &mut BTreeMap<String, usize>,
    ) {
        // shortcut: limit flattened names to 1024 bytes, revisit for longer registered names.
        if key.len() > 1024 {
            return;
        }
        match value {
            Value::Struct(fields) => {
                for (name, value) in fields {
                    let sep = if key.ends_with(|c: char| c.is_ascii_digit())
                        && name.starts_with(|c: char| c.is_ascii_digit())
                    {
                        "_"
                    } else {
                        ""
                    };
                    let name = capitalize(&name, |_| false);
                    let key =
                        capitalize(&format!("{key}{sep}{name}"), |ch| !ch.is_ascii_alphabetic());
                    self.field(location, &key, value, path, list, lists);
                }
            }
            Value::List(values) => {
                for value in values {
                    self.field(location, key, value, path, true, lists);
                }
            }
            value => {
                let name = match (location, key) {
                    ("CBOR", "dc:title") => "Title".into(),
                    ("CBOR", "dc:format") => "Format".into(),
                    ("CBOR", "documentID") => "DocumentID".into(),
                    ("CBOR", "instanceID") => "InstanceID".into(),
                    ("CBOR", "thumbnailUrl" | "ThumbnailUrl") => "ThumbnailURL".into(),
                    _ => tag_name(key, false),
                };
                if list {
                    if let Some(&index) = lists.get(&name) {
                        let Value::List(values) = &mut self.output.tags[index].raw else {
                            unreachable!()
                        };
                        values.push(value);
                    } else {
                        lists.insert(name.clone(), self.output.tags.len());
                        self.tag(location, name, Value::List(vec![value]), path)
                            .list = true;
                    }
                } else {
                    self.tag(location, name, value, path);
                }
            }
        }
    }
}

fn capitalize(text: &str, capitalize_after: impl Fn(char) -> bool) -> String {
    let mut upper = true;
    text.chars()
        .map(|ch| {
            let result = if upper { ch.to_ascii_uppercase() } else { ch };
            upper = capitalize_after(ch);
            result
        })
        .collect()
}

fn tag_name(text: &str, label: bool) -> String {
    if label && text.is_empty() {
        return String::new();
    }
    let text = if label {
        capitalize(text, |ch| {
            !ch.is_ascii_alphanumeric() && !matches!(ch, '-' | '_')
        })
    } else {
        text.replace(':', "_")
    };
    let text: String = text
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_'))
        .collect();
    let mut name = capitalize(&text, |_| false);
    if label {
        name = name.replacen("__", "_", 1);
    }
    if name
        .get(..4)
        .is_some_and(|start| start.eq_ignore_ascii_case("c2pa"))
    {
        name.replace_range(..4, "C2PA");
    }
    if name.len() < 2 || (!label && name.starts_with(|c: char| c == '-' || c.is_ascii_digit())) {
        name.insert_str(0, "Tag");
    }
    name
}

fn json_value(value: Json) -> Value {
    match value {
        Json::Null => "null".into(),
        Json::Bool(value) => (if value { "true" } else { "false" }).into(),
        Json::Number(value) => value
            .as_u64()
            .map(Value::Unsigned)
            .or_else(|| value.as_i64().map(Value::Signed))
            .unwrap_or_else(|| Value::Float(value.as_f64().unwrap())),
        Json::String(value) => value.into(),
        Json::Array(values) => Value::List(values.into_iter().map(json_value).collect()),
        Json::Object(fields) => Value::Struct(
            fields
                .into_iter()
                .map(|(key, value)| (key, json_value(value)))
                .collect(),
        ),
    }
}

fn cbor_value(value: Cbor) -> Value {
    match value {
        Cbor::Integer(value) => {
            let value = i128::from(value);
            u64::try_from(value)
                .map(Value::Unsigned)
                .or_else(|_| i64::try_from(value).map(Value::Signed))
                .unwrap_or_else(|_| value.to_string().into())
        }
        Cbor::Bytes(value) => Value::Bytes(value),
        Cbor::Float(value) => Value::Float(value),
        Cbor::Text(value) => value.into(),
        Cbor::Bool(value) => (if value { "True" } else { "False" }).into(),
        Cbor::Array(values) => Value::List(values.into_iter().map(cbor_value).collect()),
        Cbor::Map(fields) => Value::Struct(
            fields
                .into_iter()
                .filter_map(|(key, value)| {
                    let key = match key {
                        Cbor::Text(key) => key,
                        Cbor::Integer(key) => i128::from(key).to_string(),
                        _ => return None,
                    };
                    Some((key, cbor_value(value)))
                })
                .collect(),
        ),
        Cbor::Tag(_, value) => cbor_value(*value),
        _ => "null".into(),
    }
}
