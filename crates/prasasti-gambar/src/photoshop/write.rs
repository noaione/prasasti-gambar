//! Rewrites the IPTC resource of an IRB stream. Like the reference, every
//! other resource is re-emitted with its name and even padding.

use super::{IPTC_RESOURCE, resources};
use crate::Error;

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
