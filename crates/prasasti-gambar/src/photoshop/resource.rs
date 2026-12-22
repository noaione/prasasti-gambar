use crate::{Group, Metadata, Tag, TagId, Value};

use super::hex;

fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(data.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

fn f32_at(data: &[u8], at: usize) -> Option<f64> {
    u32_at(data, at).map(|bits| f32::from_bits(bits).into())
}

/// Reads a UTF-16BE string prefixed by its length in code units. Returns the
/// string and the number of bytes consumed.
fn unicode(data: &[u8], at: usize) -> Option<(String, usize)> {
    let units = usize::try_from(u32_at(data, at)?).ok()?;
    let bytes = data.get(at + 4..at + 4 + units.checked_mul(2)?)?;
    let text: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_be_bytes(*pair))
        .collect();
    let text = String::from_utf16_lossy(&text);
    Some((text.trim_end_matches('\0').to_owned(), 4 + bytes.len()))
}

pub(super) struct Out<'a>(pub &'a mut Metadata, pub u16);

impl Out<'_> {
    fn push(&mut self, name: &'static str, raw: Value, display: Option<String>) {
        let mut tag = Tag::new(Group::Photoshop, name, raw);
        tag.id = TagId::Photoshop(self.1);
        tag.display = display;
        self.0.tags.push(tag);
    }

    fn mapped(&mut self, name: &'static str, value: u64, names: &[(u64, &str)]) {
        let display = names.iter().find(|(key, _)| *key == value).map_or_else(
            || format!("Unknown ({value})"),
            |(_, name)| (*name).to_owned(),
        );
        self.push(name, Value::Unsigned(value), Some(display));
    }
}

fn resolution(out: &mut Out<'_>, data: &[u8]) {
    const UNITS: &[(u64, &str)] = &[(1, "inches"), (2, "cm")];
    for (at, name, units) in [
        (0, "XResolution", "DisplayedUnitsX"),
        (4, "YResolution", "DisplayedUnitsY"),
    ] {
        let Some(fixed) = u32_at(data, at * 2) else {
            return;
        };
        let value = f64::from(fixed) / 65536.0;
        out.push(
            name,
            Value::Float(value),
            Some(((value * 100.0 + 0.5).floor() / 100.0).to_string()),
        );
        if let Some(unit) = u16_at(data, at * 2 + 4) {
            out.mapped(units, unit.into(), UNITS);
        }
    }
}

pub(super) fn resource(out: &mut Out<'_>, data: &[u8]) -> Option<()> {
    match out.1 {
        0x03ed => resolution(out, data),
        0x03ee => {
            let mut names = Vec::new();
            let mut input = data;
            while let Some((&len, tail)) = input.split_first() {
                let Some((name, remaining)) = tail.split_at_checked(usize::from(len)) else {
                    break;
                };
                names.push(name.iter().copied().map(char::from).collect::<String>());
                input = remaining;
            }
            out.push("AlphaChannelsNames", names.join(", ").into(), None);
        }
        0x0bb7 => {
            let (&len, tail) = data.split_first()?;
            let (name, rest) = tail.split_at_checked(usize::from(len))?;
            let name: String = name.iter().copied().map(char::from).collect();
            out.push("ClippingPathName", name.into(), None);
            // some software leaves out the flatness and the fill rule
            if let Some(fixed) = u32_at(rest, 0) {
                let flatness = (f64::from(fixed.cast_signed()) / 65536.0 * 1e5).round() / 1e5;
                out.push("ClippingPathFlatness", Value::Float(flatness), None);
            }
            if let Some(rule) = u16_at(rest, 4) {
                out.mapped(
                    "ClippingPathFillRule",
                    rule.into(),
                    &[(0, "Same as Path"), (1, "Even-odd"), (2, "Nonzero Winding")],
                );
            }
        }
        0x0406 => {
            let quality = u16_at(data, 0)? as i16;
            out.push(
                "PhotoshopQuality",
                Value::Signed(quality.into()),
                Some((i32::from(quality) + 4).to_string()),
            );
            let format = u16_at(data, 2)?;
            out.mapped(
                "PhotoshopFormat",
                format.into(),
                &[(0, "Standard"), (1, "Optimized"), (0x101, "Progressive")],
            );
            if format == 0x101 {
                out.mapped(
                    "ProgressiveScans",
                    u16_at(data, 4)?.into(),
                    &[(1, "3 Scans"), (2, "4 Scans"), (3, "5 Scans")],
                );
            }
        }
        0x0409 | 0x040c => {
            let name = if out.1 == 0x0409 {
                "PhotoshopBGRThumbnail"
            } else {
                "PhotoshopThumbnail"
            };
            out.push(name, Value::Bytes(data.get(0x1c..)?.to_vec()), None);
        }
        0x040a => {
            let value = if let [flag] = data {
                Value::Unsigned((*flag).into())
            } else {
                let items: Vec<_> = data.iter().map(u8::to_string).collect();
                Value::Text(items.join(" "))
            };
            let display = match value.to_string().as_str() {
                "0" => "False".into(),
                "1" => "True".into(),
                other => format!("Unknown ({other})"),
            };
            out.push("CopyrightFlag", value, Some(display));
        }
        0x040b => {
            let text = String::from_utf8_lossy(data).into_owned();
            out.push("URL", Value::Text(text), None);
        }
        0x040d | 0x0419 => {
            let name = if out.1 == 0x040d {
                "GlobalAngle"
            } else {
                "GlobalAltitude"
            };
            out.push(name, Value::Unsigned(u32_at(data, 0)?.into()), None);
        }
        0x041a => {
            let (name, size) = unicode(data, 20)?;
            out.push("SlicesGroupName", Value::Text(name), None);
            let count = u32_at(data, 20 + size)?;
            out.push("NumSlices", Value::Unsigned(count.into()), None);
        }
        0x041b => out.push("WorkflowURL", Value::Text(unicode(data, 0)?.0), None),
        0x041e => {
            let count = u32_at(data, 0)?;
            let mut items = Vec::new();
            let mut pos = 4;
            for _ in 0..count {
                // each entry has a long and an ID before its string
                pos += 8;
                let Some((text, size)) = unicode(data, pos) else {
                    break;
                };
                items.push(Value::Text(text));
                pos += size;
            }
            out.push("URL_List", Value::List(items), None);
            out.0.tags.last_mut().expect("just pushed").list = true;
        }
        0x0421 => {
            let merged = *data.get(4)?;
            out.mapped("HasRealMergedData", merged.into(), &[(0, "No"), (1, "Yes")]);
            let (writer, size) = unicode(data, 5)?;
            out.push("WriterName", Value::Text(writer), None);
            out.push("ReaderName", Value::Text(unicode(data, 5 + size)?.0), None);
        }
        0x0425 => out.push("IPTCDigest", Value::Text(hex(data)), None),
        0x0426 => {
            out.mapped(
                "PrintStyle",
                u16_at(data, 0)?.into(),
                &[(0, "Centered"), (1, "Size to Fit"), (2, "User Defined")],
            );
            let position = [f32_at(data, 2)?, f32_at(data, 6)?];
            out.push(
                "PrintPosition",
                Value::List(position.map(Value::Float).into()),
                None,
            );
            out.push("PrintScale", Value::Float(f32_at(data, 10)?), None);
        }
        0x0428 => {
            let bits = u64::from_be_bytes(data.get(4..12)?.try_into().ok()?);
            out.push("PixelAspectRatio", Value::Float(f64::from_bits(bits)), None);
        }
        // embedded ICC, EXIF, XMP and IPTC are read by `extract` before this
        _ => {}
    }
    Some(())
}
