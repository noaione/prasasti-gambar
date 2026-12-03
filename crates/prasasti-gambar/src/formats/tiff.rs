//! TIFF files: the EXIF structure is the file, and IFD0 can hold XMP, IPTC,
//! Photoshop resources and an ICC profile.

use std::io::{Read, Seek, Write};

use crate::{
    Diagnostic, Edit, Error, Group, Metadata, ReadOptions, Tag, WriteOptions, WriteReport, exif,
    icc, iptc, photoshop, xmp,
};

/// Whether `head` starts with a TIFF or BigTIFF header.
pub(crate) fn detect(head: &[u8]) -> bool {
    [&b"II\x2a\0"[..], b"MM\0\x2a", b"II\x2b\0", b"MM\0\x2b"]
        .iter()
        .any(|signature| head.starts_with(signature))
}

/// The whole file.
// shortcut: a TIFF larger than the metadata budget is refused; read IFDs
// from the stream when large files matter
fn contents(input: &mut (impl Read + Seek), limit: u64) -> Result<Vec<u8>, Error> {
    input.rewind()?;
    let mut data = Vec::new();
    input.take(limit + 1).read_to_end(&mut data)?;
    if data.len() as u64 > limit {
        return Err(Error::LimitExceeded("TIFF file bytes"));
    }
    if !detect(&data) {
        return Err(Error::UnsupportedFormat);
    }
    Ok(data)
}

pub(crate) fn read(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
) -> Result<Metadata, Error> {
    let data = contents(input, options.max_metadata_bytes)?;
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
    let embedded = exif::extract(&data, 0, &mut output, options)?;
    let mut warnings = Vec::new();
    // each block's tags go where its IFD0 entry is, as the reference reads
    // them; the last block first, so earlier positions stay valid
    for (id, at, block) in embedded.into_iter().rev() {
        let mut found = Metadata::default();
        let messages = match id {
            0x02bc => xmp::extract(&block, &mut found),
            0x83bb => {
                let current = photoshop::hex(&photoshop::md5(&block));
                found
                    .tags
                    .push(Tag::new(Group::File, "CurrentIPTCDigest", current.into()));
                iptc::extract(&block, &mut found).into_iter().collect()
            }
            0x8649 => photoshop::extract(&block, false, &mut found),
            _ => icc::extract(&block, &mut found),
        };
        warnings.splice(0..0, messages);
        output.tags.splice(at..at, found.tags);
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

/// Rewrites a TIFF file the way the reference does: the directories and
/// their values first, then IFD0's image data, each strip or tile in order.
pub(crate) fn rewrite(
    input: &mut (impl Read + Seek),
    output: &mut impl Write,
    edits: &[Edit],
    options: &WriteOptions,
) -> Result<WriteReport, Error> {
    let data = contents(input, ReadOptions::default().max_metadata_bytes)?;
    for edit in edits {
        if let Edit::Set(selector, _) | Edit::Remove(selector) = edit
            && !exif::writes(selector)
        {
            // shortcut: XMP, IPTC and ICC edits in TIFF are not written yet
            return Err(Error::UnsupportedTag(selector.clone()));
        }
    }
    let (file, report) = exif::apply_file(&data, edits, options)?;
    let Some(file) = file else {
        output.write_all(&data)?;
        return Ok(report);
    };
    let mut bytes = file.bytes;
    for (at, kind, starts, sizes) in &file.image {
        for (index, (start, size)) in starts.iter().zip(sizes).enumerate() {
            let piece = usize::try_from(*start)
                .ok()
                .zip(usize::try_from(*size).ok())
                .and_then(|(start, size)| data.get(start..start.checked_add(size)?))
                .ok_or(Error::InvalidExif("image data outside the file"))?;
            if bytes.len() % 2 == 1 {
                bytes.push(0);
            }
            let offset = bytes.len();
            let field = match kind {
                exif::Kind::Short => u16::try_from(offset)
                    .map(|offset| file.order.put16(offset).to_vec())
                    .map_err(|_| Error::UnsafeRewrite("image data beyond a SHORT offset"))?,
                _ => u32::try_from(offset)
                    .map(|offset| file.order.put32(offset).to_vec())
                    .map_err(|_| Error::LimitExceeded("TIFF file bytes"))?,
            };
            let position = at + index * field.len();
            bytes[position..position + field.len()].copy_from_slice(&field);
            bytes.extend_from_slice(piece);
        }
    }
    output.write_all(&bytes)?;
    Ok(report)
}
