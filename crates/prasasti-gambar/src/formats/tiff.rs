//! TIFF files: the EXIF structure is the file, and IFD0 can hold XMP, IPTC,
//! Photoshop resources and an ICC profile.

use std::io::{Read, Seek};

use crate::{
    Diagnostic, Error, Group, Metadata, ReadOptions, Tag, exif, icc, iptc, photoshop, xmp,
};

/// Whether `head` starts with a TIFF or BigTIFF header.
pub(crate) fn detect(head: &[u8]) -> bool {
    [&b"II\x2a\0"[..], b"MM\0\x2a", b"II\x2b\0", b"MM\0\x2b"]
        .iter()
        .any(|signature| head.starts_with(signature))
}

pub(crate) fn read(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
) -> Result<Metadata, Error> {
    input.rewind()?;
    // shortcut: the whole file is read, so a TIFF larger than the metadata
    // budget is refused; read IFDs from the stream when large files matter
    let mut data = Vec::new();
    input
        .take(options.max_metadata_bytes + 1)
        .read_to_end(&mut data)?;
    if data.len() as u64 > options.max_metadata_bytes {
        return Err(Error::LimitExceeded("TIFF file bytes"));
    }
    if !detect(&data) {
        return Err(Error::UnsupportedFormat);
    }
    let mut output = Metadata::default();
    let (kind, mime) = if data[2] == 0x2b || data[3] == 0x2b {
        ("BTF", "image/x-tiff-big")
    } else {
        ("TIFF", "image/tiff")
    };
    let extension = &kind[..3];
    output.tags.extend([
        Tag::new(Group::File, "FileType", kind.into()),
        Tag::new(Group::File, "FileTypeExtension", extension.into()),
        Tag::new(Group::File, "MIMEType", mime.into()),
    ]);
    output.tags[1].display = Some(extension.to_ascii_lowercase());
    exif::extract(&data, 0, &mut output, options)?;
    let mut warnings = Vec::new();
    for (id, block) in exif::embedded(&data) {
        match id {
            0x02bc => warnings.extend(xmp::extract(&block, &mut output)),
            0x83bb => {
                let current = photoshop::hex(&photoshop::md5(&block));
                output
                    .tags
                    .push(Tag::new(Group::File, "CurrentIPTCDigest", current.into()));
                warnings.extend(iptc::extract(&block, &mut output));
            }
            0x8649 => warnings.extend(photoshop::extract(&block, false, &mut output)),
            0x8773 => warnings.extend(icc::extract(&block, &mut output)),
            _ => {}
        }
    }
    output.diagnostics.extend(
        warnings
            .into_iter()
            .map(|message| Diagnostic { offset: 0, message }),
    );
    exif::composites(&mut output);
    iptc::composites(&mut output);
    Ok(output)
}
