//! Photoshop image resource blocks (IRB) and the IPTC they carry.

use md5::{Digest, Md5};

mod resource;
mod write;

use crate::{Group, Metadata, ReadOptions, Tag, Value, exif, icc, iptc, xmp};

use self::resource::{Out, resource};

pub(crate) use write::{
    apply_resources, edit_iptc_resources, edit_tiff_resources, first_iptc_block, iptc_block,
    push as push_resource, shadows_resource, with_iptc, writes_resource,
};

pub(crate) const IPTC_RESOURCE: u16 = 0x0404;
pub(crate) const XMP_RESOURCE: u16 = 0x0424;
pub(crate) const DIGEST_RESOURCE: u16 = 0x0425;

pub(crate) struct Resource<'a> {
    pub kind: &'a [u8],
    pub id: u16,
    /// The padded Pascal name, including its length byte.
    pub name: &'a [u8],
    pub data: &'a [u8],
}

/// Splits IRB data into resources, stopping at the first malformed block with
/// the reference's warning.
pub(crate) fn resources(bytes: &[u8]) -> (Vec<Resource<'_>>, Option<String>) {
    let mut resources = Vec::new();
    let mut pos = 0;
    while pos + 8 < bytes.len() {
        let kind = &bytes[pos..pos + 4];
        if !matches!(kind, b"8BIM" | b"PHUT" | b"DCSR" | b"AgHg" | b"MeSa") {
            let shown: String = kind
                .iter()
                .map(|byte| {
                    if byte.is_ascii_alphanumeric() || *byte == b'_' {
                        char::from(*byte).to_string()
                    } else {
                        format!("\\x{byte:02x}")
                    }
                })
                .collect();
            return (
                resources,
                Some(format!("Bad Photoshop IRB resource \"{shown}\"")),
            );
        }
        let id = u16::from_be_bytes([bytes[pos + 4], bytes[pos + 5]]);
        let name_start = pos + 6;
        let name = usize::from(bytes[name_start]);
        // the Pascal name and its length byte are padded to an even size
        pos += 7 + name + usize::from(name & 1 == 0);
        let name = bytes.get(name_start..pos).unwrap_or_default();
        let Some(size) = bytes.get(pos..pos + 4) else {
            return (resources, Some("Bad Photoshop resource block".into()));
        };
        let size = u32::from_be_bytes(size.try_into().expect("four bytes"));
        pos += 4;
        let Some(data) = usize::try_from(size)
            .ok()
            .and_then(|size| bytes.get(pos..pos.checked_add(size)?))
        else {
            return (
                resources,
                Some(format!("Bad Photoshop resource data size {size}")),
            );
        };
        pos += data.len() + (data.len() & 1);
        resources.push(Resource {
            kind,
            id,
            name,
            data,
        });
    }
    (resources, None)
}

pub(crate) const STALE_IPTC_DIGEST: &str = "IPTCDigest is not current. XMP may be out of sync";

pub(crate) fn md5(bytes: &[u8]) -> [u8; 16] {
    Md5::digest(bytes).into()
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Extracts IRB tags. `standard` marks the carrier where the reference computes
/// `CurrentIPTCDigest`, such as JPEG APP13.
pub(crate) fn extract(
    bytes: &[u8],
    mut standard: bool,
    output: &mut Metadata,
    options: &ReadOptions,
) -> Vec<String> {
    let mut count = 0;
    let numbered = standard.then_some(&mut count);
    extract_resources(bytes, &mut standard, numbered, None, output, options)
}

/// TIFF stores Photoshop IPTC alongside its standard IFD0 IPTC.
pub(crate) fn extract_tiff(
    bytes: &[u8],
    iptc_count: &mut usize,
    icc_count: &mut usize,
    output: &mut Metadata,
    options: &ReadOptions,
) -> Vec<String> {
    extract_resources(
        bytes,
        &mut false,
        Some(iptc_count),
        Some(icc_count),
        output,
        options,
    )
}

pub(crate) fn extract_jpeg(
    bytes: &[u8],
    standard: &mut bool,
    iptc_count: &mut usize,
    output: &mut Metadata,
    options: &ReadOptions,
) -> Vec<String> {
    extract_resources(bytes, standard, Some(iptc_count), None, output, options)
}

fn extract_resources(
    bytes: &[u8],
    standard: &mut bool,
    mut iptc_count: Option<&mut usize>,
    mut icc_count: Option<&mut usize>,
    output: &mut Metadata,
    options: &ReadOptions,
) -> Vec<String> {
    let (resources, warning) = resources(bytes);
    let mut warnings = Vec::new();
    let mut digests = (None, None);
    for item in resources.iter().filter(|item| item.kind == b"8BIM") {
        if item.id == IPTC_RESOURCE {
            if *standard {
                *standard = false;
                let current = hex(&md5(item.data));
                output.tags.push(Tag::new(
                    Group::File,
                    "CurrentIPTCDigest",
                    Value::Text(current.clone()),
                ));
                digests.1 = Some(current);
                warnings.extend(iptc::extract(item.data, output, options.unknown_tags));
                continue;
            }
            warnings.extend(match iptc_count.as_deref_mut() {
                Some(count) => {
                    iptc::extract_numbered(item.data, output, count, options.unknown_tags)
                }
                None => iptc::extract(item.data, output, options.unknown_tags),
            });
            continue;
        }
        if item.id == DIGEST_RESOURCE {
            digests.0 = Some(hex(item.data));
        }
        match item.id {
            0x040f => warnings.extend(match icc_count.as_deref_mut() {
                Some(count) => {
                    icc::extract_numbered(item.data, count, output, options.unknown_tags)
                }
                None => icc::extract(item.data, output, options.unknown_tags),
            }),
            0x0422 => {
                if let Err(error) = exif::extract(item.data, 0, output, &ReadOptions::default()) {
                    warnings.push(error.to_string());
                }
            }
            0x0424 => warnings.extend(xmp::extract(item.data, output)),
            _ => {
                // Keep tags from the start of a short resource.
                resource(&mut Out(output, item.id), item.data);
            }
        }
    }
    warnings.extend(warning);
    if let (Some(stored), Some(current)) = digests
        && stored != current
    {
        warnings.push(STALE_IPTC_DIGEST.into());
    }
    warnings
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(id: u16, data: &[u8]) -> Vec<u8> {
        let mut out = b"8BIM".to_vec();
        out.extend(id.to_be_bytes());
        out.extend([0, 0]);
        out.extend(u32::try_from(data.len()).unwrap().to_be_bytes());
        out.extend(data);
        if data.len() % 2 == 1 {
            out.push(0);
        }
        out
    }

    #[test]
    fn digest_mismatch_warns() {
        let iptc = b"\x1c\x02\x00\x00\x02\x00\x02";
        let mut bytes = block(IPTC_RESOURCE, iptc);
        bytes.extend(block(DIGEST_RESOURCE, &[0; 16]));
        bytes.extend(block(0x040d, &30u32.to_be_bytes()));
        let mut metadata = Metadata::default();
        let warnings = extract(&bytes, true, &mut metadata, &ReadOptions::default());
        assert_eq!(
            warnings,
            ["IPTCDigest is not current. XMP may be out of sync"]
        );
        let names: Vec<_> = metadata.tags.iter().map(Tag::name).collect();
        assert_eq!(
            names,
            [
                "CurrentIPTCDigest",
                "ApplicationRecordVersion",
                "IPTCDigest",
                "GlobalAngle"
            ]
        );
    }

    #[test]
    fn reads_nested_metadata_and_pascal_names() {
        let mut profile = [0; 156];
        profile[..4].copy_from_slice(&156u32.to_be_bytes());
        profile[12..24].copy_from_slice(b"mntrRGB XYZ ");
        profile[36..40].copy_from_slice(b"acsp");
        profile[128..132].copy_from_slice(&1u32.to_be_bytes());
        profile[132..136].copy_from_slice(b"cprt");
        profile[136..140].copy_from_slice(&144u32.to_be_bytes());
        profile[140..144].copy_from_slice(&12u32.to_be_bytes());
        profile[144..].copy_from_slice(b"text\0\0\0\0abc\0");
        let mut bytes = block(0x040f, &profile);
        bytes.extend(block(
            0x0422,
            include_bytes!("../../tests/data/created.exif"),
        ));
        bytes.extend(block(
            0x0424,
            include_bytes!("../../tests/data/created.xmp"),
        ));
        bytes.extend(block(0x03ee, b"\x02AB\x02C\xe9"));
        bytes.extend(block(0x0bb7, b"\x03xyz\0\0\0\0\0\0"));
        let mut metadata = Metadata::default();
        assert!(extract(&bytes, true, &mut metadata, &ReadOptions::default()).is_empty());
        let tag = |name| {
            metadata
                .get(&crate::TagSelector::named(name))
                .unwrap()
                .value()
                .clone()
        };
        assert_eq!(tag("ProfileFileSignature"), "acsp".into());
        assert_eq!(tag("Artist"), "A".into());
        assert_eq!(tag("Title"), "x".into());
        assert_eq!(tag("AlphaChannelsNames"), "AB, Cé".into());
        assert_eq!(tag("ClippingPathName"), "xyz".into());
    }

    #[test]
    fn truncated_block_stops_with_warning() {
        let mut bytes = block(0x040d, &30u32.to_be_bytes());
        bytes.extend(b"8BIM\x04\x0d\0\0\0\0\0\x09abc");
        let (resources, warning) = resources(&bytes);
        assert_eq!(resources.len(), 1);
        assert_eq!(
            warning.as_deref(),
            Some("Bad Photoshop resource data size 9")
        );
    }
}
