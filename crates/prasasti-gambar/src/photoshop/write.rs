//! Rewrites the IPTC resource of an IRB stream. Like the reference, every
//! other resource is re-emitted with its name and even padding.

use super::{DIGEST_RESOURCE, IPTC_RESOURCE, XMP_RESOURCE, md5, resources};
use crate::{Edit, Error, Group, TagSelector, Value, iptc, xmp};

/// Finds the IPTC block inside IRB data. Fails on a stream the reference
/// would refuse to rewrite or on more than one IPTC resource.
pub(crate) fn iptc_block(irb: &[u8]) -> Result<Option<&[u8]>, Error> {
    let (items, warning) = resources(irb);
    if warning.is_some() {
        return Err(Error::UnsafeRewrite("bad Photoshop IRB resource"));
    }
    let mut blocks = items
        .iter()
        .filter(|item| item.kind == b"8BIM" && item.id == IPTC_RESOURCE);
    let first = blocks.next().map(|item| item.data);
    if blocks.next().is_some() {
        return Err(Error::UnsafeRewrite("multiple IPTC resources"));
    }
    Ok(first)
}

/// The standard IPTC resource of a JPEG Photoshop block.
pub(crate) fn first_iptc_block(irb: &[u8]) -> Result<Option<&[u8]>, Error> {
    let (items, warning) = resources(irb);
    if warning.is_some() {
        return Err(Error::UnsafeRewrite("bad Photoshop IRB resource"));
    }
    Ok(items
        .into_iter()
        .find(|item| item.kind == b"8BIM" && item.id == IPTC_RESOURCE)
        .map(|item| item.data))
}

pub(crate) fn push(
    out: &mut Vec<u8>,
    kind: &[u8],
    id: u16,
    name: &[u8],
    data: &[u8],
) -> Result<(), Error> {
    let size = u32::try_from(data.len()).map_err(|_| Error::LimitExceeded("IRB resource size"))?;
    out.extend(kind);
    out.extend(id.to_be_bytes());
    out.extend(name);
    out.extend(size.to_be_bytes());
    out.extend(data);
    if data.len() % 2 == 1 {
        out.push(0);
    }
    Ok(())
}

/// Returns `irb` with its IPTC resource replaced, removed when `iptc` is
/// empty, or appended when it was missing.
pub(crate) fn with_iptc(irb: &[u8], iptc: &[u8]) -> Result<Vec<u8>, Error> {
    let (items, _) = resources(irb);
    let mut out = Vec::with_capacity(irb.len() + iptc.len());
    let mut replaced = false;
    for item in &items {
        if item.kind == b"8BIM" && item.id == IPTC_RESOURCE {
            replaced = true;
            if !iptc.is_empty() {
                push(&mut out, item.kind, item.id, item.name, iptc)?;
            }
        } else {
            push(&mut out, item.kind, item.id, item.name, item.data)?;
        }
    }
    if !replaced && !iptc.is_empty() {
        push(&mut out, b"8BIM", IPTC_RESOURCE, &[0, 0], iptc)?;
    }
    Ok(out)
}

pub(crate) struct ResourceEdit {
    pub bytes: Option<Vec<u8>>,
    pub iptc: Vec<bool>,
    pub xmp: Vec<bool>,
}

/// Applies edits to each IPTC resource independently, preserving the others.
pub(crate) fn edit_iptc_resources(
    irb: &[u8],
    edits: &[&Edit],
    offset_minutes: Option<i16>,
    warnings: &mut Vec<String>,
) -> Result<(Option<Vec<u8>>, Vec<bool>), Error> {
    let edited = edit_tiff_resources(irb, edits, offset_minutes, &[], &[], "", warnings)?;
    Ok((edited.bytes, edited.iptc))
}

/// Applies IPTC and XMP edits to IRB resources (`0x0404` and `0x0424`), keeping
/// all other blocks verbatim.
pub(crate) fn edit_tiff_resources(
    irb: &[u8],
    iptc_edits: &[&Edit],
    offset_minutes: Option<i16>,
    xmp_edits: &[&Edit],
    xmp_edit_only: &[bool],
    toolkit: &str,
    warnings: &mut Vec<String>,
) -> Result<ResourceEdit, Error> {
    let (items, warning) = resources(irb);
    if warning.is_some() {
        return Err(Error::UnsafeRewrite("bad Photoshop IRB resource"));
    }
    let mut output = Vec::with_capacity(irb.len());
    let mut iptc_applied = vec![false; iptc_edits.len()];
    let mut xmp_applied = vec![false; xmp_edits.len()];
    let mut changed = false;
    for item in items {
        let mut data = item.data;
        let replacement;
        // alignment: ExifTool's WritePhotoshop skips EXIF (0x0422) outside PSD
        if item.kind == b"8BIM" && item.id == IPTC_RESOURCE && !iptc_edits.is_empty() {
            let (edited, outcomes) = iptc::apply(Some(data), iptc_edits, offset_minutes, warnings)?;
            for (applied, outcome) in iptc_applied.iter_mut().zip(outcomes) {
                *applied |= outcome;
            }
            replacement = edited;
            if let Some(edited) = &replacement {
                changed = true;
                if edited.is_empty() {
                    continue;
                }
                data = edited;
            }
        } else if item.kind == b"8BIM" && item.id == XMP_RESOURCE && !xmp_edits.is_empty() {
            let (packet, outcomes) = xmp::apply(
                Some(data),
                xmp_edits,
                xmp_edit_only,
                toolkit,
                xmp::Carrier::Embedded,
                warnings,
            )?;
            for (applied, outcome) in xmp_applied.iter_mut().zip(outcomes) {
                *applied |= outcome;
            }
            replacement = packet.map(|rewritten| rewritten.packet);
            if let Some(edited) = &replacement {
                changed = true;
                if edited.is_empty() {
                    continue;
                }
                data = edited;
            }
        }
        push(&mut output, item.kind, item.id, item.name, data)?;
    }
    Ok(ResourceEdit {
        bytes: changed.then_some(output),
        iptc: iptc_applied,
        xmp: xmp_applied,
    })
}

/// The resources the reference writes directly, by name: (id, name, whether
/// a missing resource is created). Fields inside binary resources follow.
const RESOURCES: &[(u16, &str, bool)] = &[
    (0x0409, "PhotoshopBGRThumbnail", true),
    (0x040a, "CopyrightFlag", true),
    (0x040b, "URL", true),
    (0x040c, "PhotoshopThumbnail", true),
    (0x040d, "GlobalAngle", true),
    (0x0419, "GlobalAltitude", true),
    (DIGEST_RESOURCE, "IPTCDigest", true),
];

/// Fields of binary resources, edited only where the resource exists:
/// (resource, byte offset, name).
const FIELDS: &[(u16, usize, &str)] = &[
    (0x03ed, 0, "XResolution"),
    (0x03ed, 4, "DisplayedUnitsX"),
    (0x03ed, 8, "YResolution"),
    (0x03ed, 12, "DisplayedUnitsY"),
    (0x0406, 0, "PhotoshopQuality"),
];

fn named(selector: &TagSelector) -> Option<&'static str> {
    RESOURCES
        .iter()
        .map(|(_, name, _)| *name)
        .chain(FIELDS.iter().map(|(_, _, name)| *name))
        .find(|name| name.eq_ignore_ascii_case(&selector.name))
}

/// Whether a Photoshop resource takes the edit as its home: any writable
/// name in the Photoshop group, and the names only Photoshop has without a
/// group. The resolutions belong to EXIF unless qualified.
pub(crate) fn writes_resource(selector: &TagSelector) -> bool {
    match selector.group {
        Some(Group::Photoshop) => named(selector).is_some(),
        None => named(selector).is_some_and(|name| !name.ends_with("Resolution")),
        _ => false,
    }
}

/// Whether an unqualified edit that EXIF takes also updates an existing
/// Photoshop resolution, as the reference edits a tag in every group that has it.
pub(crate) fn shadows_resource(selector: &TagSelector) -> bool {
    selector.group.is_none()
        && (selector.name.eq_ignore_ascii_case("XResolution")
            || selector.name.eq_ignore_ascii_case("YResolution"))
}

fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Text(text) => text.trim().parse().ok(),
        other => other.as_f64(),
    }
}

/// The JPEG behind a Photoshop thumbnail, prefixed with the reference's
/// 28-byte header.
fn thumbnail(selector: &TagSelector, value: &Value) -> Result<Vec<u8>, Error> {
    let invalid = || Error::InvalidValue {
        tag: selector.clone(),
        reason: "Not a valid JPEG image",
    };
    let Value::Bytes(jpeg) = value else {
        return Err(invalid());
    };
    let metadata =
        crate::read_bytes(jpeg, &crate::ReadOptions::default()).map_err(|_| invalid())?;
    let get = |name| {
        metadata
            .get(&TagSelector::qualified(Group::File, name))
            .map(|tag| tag.value().clone())
    };
    let (Some(Value::Text(kind)), Some(width), Some(height)) =
        (get("FileType"), get("ImageWidth"), get("ImageHeight"))
    else {
        return Err(invalid());
    };
    let (Some(width), Some(height)) = (width.as_u64(), height.as_u64()) else {
        return Err(invalid());
    };
    if kind != "JPEG" || width == 0 || height == 0 {
        return Err(invalid());
    }
    let wide = |value: u64| u32::try_from(value).map_err(|_| invalid());
    let row = (width * 24).div_ceil(32) * 4;
    let mut out = Vec::with_capacity(28 + jpeg.len());
    for word in [1, width, height, row, row * height, jpeg.len() as u64] {
        out.extend(wide(word)?.to_be_bytes());
    }
    out.extend(24u16.to_be_bytes());
    out.extend(1u16.to_be_bytes());
    out.extend(jpeg);
    Ok(out)
}

/// The stored bytes of a directly written resource.
fn encode(id: u16, selector: &TagSelector, value: &Value) -> Result<Vec<u8>, Error> {
    let invalid = |reason| Error::InvalidValue {
        tag: selector.clone(),
        reason,
    };
    match id {
        0x0409 | 0x040c => thumbnail(selector, value),
        0x040a => match value {
            Value::Text(text) if text.eq_ignore_ascii_case("False") => Ok(vec![0]),
            Value::Text(text) if text.eq_ignore_ascii_case("True") => Ok(vec![1]),
            Value::Unsigned(_) | Value::Signed(_) => number(value)
                .filter(|value| (0.0..=255.0).contains(value))
                .map(|value| vec![value as u8])
                .ok_or_else(|| invalid("expected False, True or 0-255")),
            _ => Err(invalid("expected False or True")),
        },
        0x040b => match value {
            Value::Text(text) => Ok(text.as_bytes().to_vec()),
            Value::Bytes(bytes) => Ok(bytes.clone()),
            _ => Err(invalid("expected a string")),
        },
        _ => number(value)
            .filter(|value| value.fract() == 0.0 && (0.0..=f64::from(u32::MAX)).contains(value))
            .map(|value| (value as u32).to_be_bytes().to_vec())
            .ok_or_else(|| invalid("expected an unsigned 32-bit integer")),
    }
}

/// Writes one field of a binary resource in place.
fn encode_field(
    resource: u16,
    offset: usize,
    selector: &TagSelector,
    value: &Value,
    data: &mut [u8],
) -> Result<(), Error> {
    let invalid = |reason| Error::InvalidValue {
        tag: selector.clone(),
        reason,
    };
    let field: Vec<u8> = match (resource, offset) {
        (0x03ed, 0 | 8) => {
            let resolution = number(value).ok_or_else(|| invalid("expected a number"))?;
            let fixed = (resolution * 65536.0 + 0.5).floor();
            if !(0.0..=f64::from(u32::MAX)).contains(&fixed) {
                return Err(invalid("out of range"));
            }
            (fixed as u32).to_be_bytes().to_vec()
        }
        (0x03ed, _) => {
            let units = match value {
                Value::Text(text) if text.eq_ignore_ascii_case("inches") => 1.0,
                Value::Text(text) if text.eq_ignore_ascii_case("cm") => 2.0,
                Value::Unsigned(_) | Value::Signed(_) => number(value).unwrap_or(-1.0),
                _ => return Err(invalid("expected inches or cm")),
            };
            if !(0.0..=65535.0).contains(&units) {
                return Err(invalid("out of range"));
            }
            (units as u16).to_be_bytes().to_vec()
        }
        _ => {
            // printed as the stored value plus 4
            let quality = number(value).ok_or_else(|| invalid("expected a number"))? - 4.0;
            if quality.fract() != 0.0 || !(-32768.0..=32767.0).contains(&quality) {
                return Err(invalid("out of range"));
            }
            (quality as i16).to_be_bytes().to_vec()
        }
    };
    let Some(slot) = data.get_mut(offset..offset + field.len()) else {
        return Err(Error::UnsafeRewrite("short Photoshop resource"));
    };
    slot.copy_from_slice(&field);
    Ok(())
}

/// Applies Photoshop resource edits as the reference's `WritePhotoshop`:
/// changed resources stay in place, deleted ones go, and new ones follow
/// in numerical order. The IPTC digest is always rewritten last, from `old`
/// and `new` (the original and edited standard IPTC blocks).
pub(crate) fn apply_resources(
    irb: &[u8],
    edits: &[(&TagSelector, Option<&Value>)],
    before: Option<&[u8]>,
    after: Option<&[u8]>,
) -> Result<(Option<Vec<u8>>, Vec<bool>), Error> {
    if edits.is_empty() {
        return Ok((None, Vec::new()));
    }
    let (items, warning) = resources(irb);
    if warning.is_some() {
        return Err(Error::UnsafeRewrite("bad Photoshop IRB resource"));
    }
    let checksum = |block: Option<&[u8]>| block.filter(|block| !block.is_empty()).map(md5);
    let present = |id: u16| {
        items
            .iter()
            .any(|item| item.kind == b"8BIM" && item.id == id)
    };
    // the last edit of each resource wins: Some(bytes) to write, None to delete
    let mut direct: Vec<(u16, Option<Vec<u8>>)> = Vec::new();
    let mut fields: Vec<(u16, usize, &TagSelector, &Value)> = Vec::new();
    let mut applied = Vec::with_capacity(edits.len());
    for (selector, value) in edits {
        let name = named(selector).ok_or_else(|| Error::UnsupportedTag((*selector).clone()))?;
        if let Some(&(resource, offset, _)) = FIELDS.iter().find(|(_, _, field)| *field == name) {
            // binary fields are neither created nor deleted
            match value {
                Some(value) if present(resource) => {
                    fields.push((resource, offset, selector, value));
                    applied.push(true);
                }
                _ => applied.push(false),
            }
            continue;
        }
        let id = RESOURCES
            .iter()
            .find_map(|(id, resource, _)| (*resource == name).then_some(*id))
            .expect("named resource");
        let bytes = match value {
            None => None,
            Some(value) if id == DIGEST_RESOURCE => {
                let invalid = || Error::InvalidValue {
                    tag: (*selector).clone(),
                    reason: "expected 'new', 'old' or 32 hexadecimal digits",
                };
                match value {
                    Value::Text(text) if text.eq_ignore_ascii_case("new") => {
                        checksum(after).map(|digest| digest.to_vec())
                    }
                    Value::Text(text) if text.eq_ignore_ascii_case("old") => {
                        checksum(before).map(|digest| digest.to_vec())
                    }
                    Value::Text(text)
                        if text.len() == 32
                            && text.bytes().all(|byte| byte.is_ascii_hexdigit()) =>
                    {
                        Some(
                            (0..16)
                                .map(|index| {
                                    u8::from_str_radix(&text[index * 2..index * 2 + 2], 16)
                                })
                                .collect::<Result<_, _>>()
                                .map_err(|_| invalid())?,
                        )
                    }
                    _ => return Err(invalid()),
                }
            }
            Some(value) => Some(encode(id, selector, value)?),
        };
        applied.push(present(id) || bytes.is_some());
        direct.retain(|(existing, _)| *existing != id);
        direct.push((id, bytes));
    }
    if !applied.contains(&true) {
        return Ok((None, applied));
    }
    let mut out = Vec::with_capacity(irb.len());
    let mut added: Vec<(u16, Vec<u8>)> = Vec::new();
    for item in &items {
        let mut data = item.data.to_vec();
        if item.kind == b"8BIM" {
            if let Some(at) = direct.iter().position(|(id, _)| *id == item.id) {
                let (id, bytes) = direct.remove(at);
                match bytes {
                    // the digest moves to the end so it sees the edited IPTC
                    Some(bytes) if id == DIGEST_RESOURCE => {
                        added.push((id, bytes));
                        continue;
                    }
                    Some(bytes) => data = bytes,
                    None => continue,
                }
            }
            for (resource, offset, selector, value) in &fields {
                if *resource == item.id {
                    encode_field(*resource, *offset, selector, value, &mut data)?;
                }
            }
        }
        push(&mut out, item.kind, item.id, item.name, &data)?;
    }
    added.extend(
        direct
            .into_iter()
            .filter_map(|(id, bytes)| bytes.map(|bytes| (id, bytes))),
    );
    added.sort_by_key(|(id, _)| *id);
    for (id, data) in added {
        push(&mut out, b"8BIM", id, &[0, 0], &data)?;
    }
    Ok((Some(out), applied))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_appends_and_removes_iptc() {
        let mut irb = b"8BIM\x04\x0d\x03abc\0\0\0\x04\0\0\0\x1e".to_vec();
        irb.extend(b"8BIM\x04\x04\0\0\0\0\0\x01x\0");
        let replaced = with_iptc(&irb, b"yz").unwrap();
        assert_eq!(iptc_block(&replaced).unwrap(), Some(&b"yz"[..]));
        assert!(replaced.starts_with(&irb[..18]));
        let removed = with_iptc(&irb, b"").unwrap();
        assert_eq!(removed, irb[..18]);
        let added = with_iptc(&removed, b"q").unwrap();
        assert_eq!(
            added,
            irb[..18]
                .iter()
                .chain(b"8BIM\x04\x04\0\0\0\0\0\x01q\0")
                .copied()
                .collect::<Vec<_>>()
        );
    }
}
