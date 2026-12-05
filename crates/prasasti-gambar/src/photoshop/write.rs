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

fn push(out: &mut Vec<u8>, kind: &[u8], id: u16, name: &[u8], data: &[u8]) -> Result<(), Error> {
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

pub(crate) fn writes_digest(selector: &TagSelector) -> bool {
    selector.group.is_none_or(|group| group == Group::Photoshop)
        && selector.name.eq_ignore_ascii_case("IPTCDigest")
}

/// Explicit digest edits leave the IPTC block alone and write the digest last.
/// `old` and `new` refer to the original and edited standard IPTC blocks.
pub(crate) fn apply_digest(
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
    let is_digest = |item: &super::Resource| item.kind == b"8BIM" && item.id == DIGEST_RESOURCE;
    let present = items.iter().any(is_digest);
    let checksum = |block: Option<&[u8]>| block.filter(|block| !block.is_empty()).map(md5);
    let mut digest = None;
    let mut applied = Vec::with_capacity(edits.len());
    for (selector, value) in edits {
        let invalid = || Error::InvalidValue {
            tag: (*selector).clone(),
            reason: "expected 'new', 'old' or 32 hexadecimal digits",
        };
        digest = match value {
            None => None,
            Some(Value::Text(value)) if value.eq_ignore_ascii_case("new") => checksum(after),
            Some(Value::Text(value)) if value.eq_ignore_ascii_case("old") => checksum(before),
            Some(Value::Text(value))
                if value.len() == 32 && value.bytes().all(|byte| byte.is_ascii_hexdigit()) =>
            {
                let mut raw = [0; 16];
                for (index, byte) in raw.iter_mut().enumerate() {
                    *byte = u8::from_str_radix(&value[index * 2..index * 2 + 2], 16)
                        .map_err(|_| invalid())?;
                }
                Some(raw)
            }
            _ => return Err(invalid()),
        };
        applied.push(present || digest.is_some());
    }
    if !present && digest.is_none() {
        return Ok((None, applied));
    }
    let mut out = Vec::with_capacity(irb.len());
    for item in items.iter().filter(|item| !is_digest(item)) {
        push(&mut out, item.kind, item.id, item.name, item.data)?;
    }
    if let Some(digest) = digest {
        push(&mut out, b"8BIM", DIGEST_RESOURCE, &[0, 0], &digest)?;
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
