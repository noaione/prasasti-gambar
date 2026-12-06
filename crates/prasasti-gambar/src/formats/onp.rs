//! ON1 preset JSON and embedded adjustment bytes.

use std::sync::LazyLock;

use regex::bytes::Regex;

use super::blocks;
use crate::{Error, Group, Metadata, ReadOptions, Tag, Value, xmp};

pub(super) fn is_onp(data: &[u8]) -> bool {
    static KEY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#""settings[A-Za-z0-9_]{8}(-[A-Za-z0-9_]{4}){3}-[A-Za-z0-9_]{12}(Data|Metadata[^"]+)"\s*:"#)
            .expect("ON1 settings key")
    });
    data.trim_ascii_start().starts_with(b"{") && KEY.is_match(data)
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
        let value = match (suffix, value) {
            ("Data", Value::Text(text)) => {
                let data = xmp::decode_base64(&text);
                charge(budget, data.len())?;
                Value::Bytes(data)
            }
            (_, value) => value,
        };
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

fn charge(budget: &mut u64, length: usize) -> Result<(), Error> {
    *budget = budget
        .checked_sub(length as u64)
        .ok_or(Error::LimitExceeded("metadata bytes"))?;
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
