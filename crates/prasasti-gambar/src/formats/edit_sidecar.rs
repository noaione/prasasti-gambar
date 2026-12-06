//! Apple Photos adjustment plists and ON1 presets.

use std::io::{Cursor, Read};
use std::sync::LazyLock;

use flate2::read::DeflateDecoder;
use plist::Value as Plist;
use regex::bytes::Regex;

use super::blocks;
use crate::{Diagnostic, Error, Group, Metadata, ReadOptions, Tag, Value, xmp};

pub(super) fn is_onp(data: &[u8]) -> bool {
    static KEY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#""settings[A-Za-z0-9_]{8}(-[A-Za-z0-9_]{4}){3}-[A-Za-z0-9_]{12}(Data|Metadata[^"]+)"\s*:"#)
            .expect("ON1 settings key")
    });
    data.trim_ascii_start().starts_with(b"{") && KEY.is_match(data)
}

pub(super) fn read_aae(data: &[u8], options: &ReadOptions) -> Result<Metadata, Error> {
    let mut budget = options.max_metadata_bytes.saturating_sub(data.len() as u64);
    let binary = data.starts_with(b"bplist00");
    let value = plist(data)?;
    let Plist::Dictionary(dictionary) = value else {
        return Err(Error::InvalidContainer("invalid AAE settings dictionary"));
    };
    if !dictionary.contains_key("adjustmentBaseVersion") {
        return Err(Error::UnsupportedFormat);
    }
    let mut output = blocks::file(
        "AAE",
        "AAE",
        if binary {
            "application/x-plist"
        } else {
            "application/vnd.apple.photos"
        },
    );
    let mut location = (!binary).then_some("XML");
    for (key, value) in dictionary {
        if key == "adjustmentData"
            && let Plist::Data(data) = value
        {
            // Photos stores an embedded plist directly or in a raw DEFLATE stream.
            let decoded = if data.starts_with(b"bplist00") {
                Some(data)
            } else {
                let mut bytes = Vec::new();
                let mut stream =
                    DeflateDecoder::new(data.as_slice()).take(budget.saturating_add(1));
                match stream.read_to_end(&mut bytes) {
                    Ok(_) => Some(bytes),
                    Err(_) => {
                        output.diagnostics.push(Diagnostic {
                            offset: 0,
                            message: "Error inflating PLIST::AdjustmentData".into(),
                            location: None,
                        });
                        None
                    }
                }
            };
            if let Some(decoded) = decoded {
                charge(&mut budget, decoded.len())?;
                if decoded.trim_ascii_start().starts_with(b"{") {
                    let document: serde_json::Value = serde_json::from_slice(&decoded)
                        .map_err(|_| Error::InvalidContainer("invalid adjustment JSON"))?;
                    json_tags(document, "", &mut output, &mut budget)?;
                } else {
                    nested_plist(&decoded, &mut output)?;
                    location = Some("XML");
                }
            }
        } else {
            plist_tags(value, &key, &mut output, location, 0)?;
        }
    }
    Ok(output)
}

pub(super) fn read_onp(data: &[u8], options: &ReadOptions) -> Result<Metadata, Error> {
    let document: serde_json::Value = serde_json::from_slice(data)
        .map_err(|_| Error::InvalidContainer("invalid ON1 preset JSON"))?;
    if !document.is_object() {
        return Err(Error::InvalidContainer("invalid ON1 preset dictionary"));
    }
    let mut budget = options.max_metadata_bytes.saturating_sub(data.len() as u64);
    let mut output = blocks::file("ONP", "ONP", "application/on1");
    json_tags(document, "", &mut output, &mut budget)?;
    Ok(output)
}

fn json_tags(
    value: serde_json::Value,
    name: &str,
    output: &mut Metadata,
    budget: &mut u64,
) -> Result<(), Error> {
    use serde_json::Value as Json;
    let value = match value {
        Json::Object(fields) => {
            for (key, value) in fields {
                let path = format!("{name}{}", capitalize(&key));
                json_tags(value, &path, output, budget)?;
            }
            return Ok(());
        }
        Json::Array(items) => {
            for item in items {
                json_tags(item, name, output, budget)?;
                if let Some(last) = output.tags.last_mut().filter(|tag| tag.name() == name) {
                    last.list = true;
                }
            }
            return Ok(());
        }
        Json::Null => return Ok(()),
        Json::Bool(value) => Value::Text(value.to_string()),
        Json::Number(value) => Value::Text(value.to_string()),
        Json::String(value) => value.into(),
    };
    let settings = name
        .strip_prefix("Settings")
        .and_then(|tail| tail.split_at_checked(36))
        .filter(|(id, _)| {
            id.as_bytes().get(8) == Some(&b'-') && id.as_bytes().get(23) == Some(&b'-')
        });
    if let Some((_, suffix)) =
        settings.filter(|(_, suffix)| *suffix == "Data" || suffix.starts_with("Metadata"))
    {
        if suffix == "Data"
            && let Value::Text(text) = value
        {
            let data = xmp::decode_base64(&text);
            charge(budget, data.len())?;
            return nested_plist(&data, output);
        }
        output.tags.push(Tag::new(
            Group::Json,
            format!("ON1_Settings{suffix}"),
            value,
        ));
    } else {
        let name = normalize(name);
        let value = match (name.as_str(), value) {
            ("AdjustmentsSettingsStatisticsLightMap", Value::Text(text)) => {
                Value::Bytes(xmp::decode_base64(&text))
            }
            (_, value) => value,
        };
        output.tags.push(Tag::new(Group::Json, name, value));
    }
    Ok(())
}

fn plist(data: &[u8]) -> Result<Plist, Error> {
    Plist::from_reader(Cursor::new(data))
        .map_err(|_| Error::InvalidContainer("invalid property list"))
}

fn nested_plist(data: &[u8], output: &mut Metadata) -> Result<(), Error> {
    let location = (!data.starts_with(b"bplist00")).then_some("XML");
    plist_tags(plist(data)?, "", output, location, 0)
}

fn charge(budget: &mut u64, length: usize) -> Result<(), Error> {
    *budget = budget
        .checked_sub(length as u64)
        .ok_or(Error::LimitExceeded("metadata bytes"))?;
    Ok(())
}

fn plist_tags(
    value: Plist,
    path: &str,
    output: &mut Metadata,
    location: Option<&str>,
    depth: usize,
) -> Result<(), Error> {
    if depth >= 64 {
        return Err(Error::LimitExceeded("property list nesting"));
    }
    let raw = match value {
        Plist::Dictionary(fields) => {
            for (key, entry) in fields {
                let nested = if path.is_empty() {
                    key
                } else {
                    format!("{path}/{key}")
                };
                plist_tags(entry, &nested, output, location, depth + 1)?;
            }
            return Ok(());
        }
        Plist::Array(items) => {
            for item in items {
                plist_tags(item, path, output, location, depth + 1)?;
            }
            if path != "slowMotion/regions" {
                return Ok(());
            }
            Value::List(Vec::new())
        }
        Plist::Boolean(value) => if value { "True" } else { "False" }.into(),
        Plist::Data(value) => Value::Bytes(value),
        Plist::Date(value) => {
            let xml = value.to_xml_format();
            xmp::convert_date(&xml, false).unwrap_or(xml).into()
        }
        Plist::Integer(value) => value
            .as_signed()
            .map(Value::Signed)
            .or_else(|| value.as_unsigned().map(Value::Unsigned))
            .expect("plist integer"),
        Plist::Real(value) => value.into(),
        Plist::String(value) => value.into(),
        Plist::Uid(value) => Value::Unsigned(value.get()),
        _ => return Ok(()),
    };
    let name = match path.strip_prefix("slowMotion/regions/timeRange/") {
        Some("start/timescale") => "SlowMotionRegionsStartTimeScale".into(),
        Some("duration/timescale") => "SlowMotionRegionsDurationTimeScale".into(),
        Some(part) => {
            normalize(&format!("SlowMotionRegions/{part}").replace("/start/", "/StartTime/"))
        }
        None => normalize(path),
    };
    let mut tag = Tag::new(Group::Plist, &name, raw);
    tag.location = location.map(Into::into);
    tag.list = matches!(tag.raw_value(), Value::List(_));
    if matches!(
        name.as_str(),
        "SlowMotionRegionsStartTimeFlags" | "SlowMotionRegionsDurationFlags"
    ) && let Some(flags) = tag.raw_value().as_u64()
    {
        tag.display = Some(blocks::bits(
            &[
                (0, "Valid"),
                (1, "Has been rounded"),
                (2, "Positive infinity"),
                (3, "Negative infinity"),
                (4, "Indefinite"),
            ],
            "(none)",
            flags as u32,
        ));
    }
    if let Some(previous) = output.tags.last_mut().filter(|previous| {
        previous.name() == tag.name()
            && previous.group() == tag.group()
            && previous.location() == tag.location()
    }) {
        if let Value::List(items) = &mut previous.raw {
            items.push(tag.raw);
        } else {
            previous.raw = Value::List(vec![previous.raw.clone(), tag.raw]);
            previous.list = true;
        }
    } else {
        output.tags.push(tag);
    }
    Ok(())
}

fn capitalize(value: &str) -> String {
    let mut chars = value.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().collect::<String>() + chars.as_str()
    })
}

fn normalize(text: &str) -> String {
    let mut name = String::new();
    let mut upper = true;
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            name.push(if upper { ch.to_ascii_uppercase() } else { ch });
            upper = !ch.is_ascii_alphabetic();
        } else {
            if matches!(ch, '-' | '_') {
                name.push(ch);
            }
            upper = true;
        }
    }
    name
}
