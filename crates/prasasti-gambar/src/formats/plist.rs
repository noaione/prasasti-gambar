//! XML property lists, which Hasselblad keeps in IFD0 tag 0xc519. Binary
//! property lists are not read.

use crate::{Group, Metadata, Tag, Value, xmp};

/// Tags are named after the keys that lead to each value.
pub(super) fn extract(data: &[u8], output: &mut Metadata) {
    let mut keys: Vec<String> = Vec::new();
    // the last tag added, which the next value of the same key joins
    let mut last: Option<(String, usize)> = None;
    for (props, text) in xmp::elements(data) {
        // plist/dict/key and deeper
        let Some(kind) = props.last().filter(|_| props.len() >= 3) else {
            continue;
        };
        if kind == "key" {
            keys.resize(props.len() - 3, String::new());
            keys.push(text);
            continue;
        }
        if keys.is_empty() {
            continue;
        }
        let id = keys.join("/");
        let value = match kind.as_str() {
            "data" => Value::Bytes(xmp::decode_base64(&text)),
            "date" => Value::Text(xmp::convert_date(&text, false).unwrap_or(text)),
            "true" => Value::Text("True".into()),
            "false" => Value::Text("False".into()),
            _ => Value::Text(text),
        };
        if let Some((previous, at)) = &last
            && *previous == id
        {
            let tag: &mut Tag = &mut output.tags[*at];
            match &mut tag.raw {
                Value::List(items) => items.push(value),
                first => *first = Value::List(vec![first.clone(), value]),
            }
            continue;
        }
        let mut tag = Tag::new(Group::Xml, name(&id), value);
        tag.family = Some("PLIST".into());
        last = Some((id, output.tags.len()));
        output.tags.push(tag);
    }
}

/// `ImageSettings//applyCC` is `ImageSettingsApplyCC`: words are capitalized
/// and punctuation goes.
fn name(id: &str) -> String {
    let mut out = String::new();
    let mut boundary = true;
    for ch in id.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_') {
            out.push(if boundary {
                ch.to_ascii_uppercase()
            } else {
                ch
            });
        }
        boundary = !ch.is_ascii_alphabetic();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_values_after_their_keys() {
        let data = br#"<?xml version="1.0"?>
<plist version="1.0"><dict>
  <key>currentIx</key><integer>6</integer>
  <key>Settings</key>
  <array><dict>
    <key>image-correction</key><dict><key>applyCC</key><true/></dict>
    <key>Name</key><string>a &amp; b</string>
    <key>Curve</key><data>AAEC</data>
    <key>Points</key><array><integer>1</integer><integer>2</integer></array>
  </dict></array>
</dict></plist>"#;
        let mut found = Metadata::default();
        extract(data, &mut found);
        let tags: Vec<_> = found
            .tags
            .iter()
            .map(|tag| (tag.family(), tag.name(), tag.value().clone()))
            .collect();
        let text = |text: &str| Value::Text(text.into());
        assert_eq!(
            tags,
            [
                ("PLIST", "CurrentIx", text("6")),
                ("PLIST", "SettingsImage-CorrectionApplyCC", text("True")),
                ("PLIST", "SettingsName", text("a & b")),
                ("PLIST", "SettingsCurve", Value::Bytes(vec![0, 1, 2])),
                (
                    "PLIST",
                    "SettingsPoints",
                    Value::List(vec![text("1"), text("2")])
                ),
            ]
        );
    }
}
