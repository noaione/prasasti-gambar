//! XMP sidecar files: a bare XMP packet, read and rewritten whole.

use std::io::{Read, Seek, Write};

use crate::{
    Edit, EditOutcome, Error, Group, Metadata, ReadOptions, Tag, WriteOptions, WriteReport, xmp,
};

/// Whether `head` starts like an XMP file the reference recognizes.
pub(crate) fn detect(head: &[u8]) -> bool {
    let data = xmp::decode(head);
    let mut head = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&data);
    loop {
        let start = head
            .iter()
            .position(|b| !b.is_ascii_whitespace())
            .unwrap_or(head.len());
        head = &head[start..];
        let Some(comment) = head.strip_prefix(b"<!--") else {
            break;
        };
        let Some(end) = comment.windows(3).position(|bytes| bytes == b"-->") else {
            return false;
        };
        head = &comment[end + 3..];
    }
    [
        &b"<?xpacket begin="[..],
        b"<x:xmpmeta",
        b"<x:xapmeta",
        b"<xmp:xmpmeta",
        b"<xmp:xapmeta",
    ]
    .iter()
    .any(|signature| head.starts_with(signature))
}

fn contents(input: &mut (impl Read + Seek), limit: u64) -> Result<Vec<u8>, Error> {
    input.rewind()?;
    let mut data = Vec::new();
    input.take(limit.saturating_add(1)).read_to_end(&mut data)?;
    if data.len() as u64 > limit {
        return Err(Error::LimitExceeded("XMP file bytes"));
    }
    Ok(data)
}

pub(crate) fn read(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
) -> Result<Metadata, Error> {
    let data = contents(input, options.max_metadata_bytes)?;
    if !detect(&data) {
        return Err(Error::UnsupportedFormat);
    }
    let mut output = Metadata::default();
    output.tags.extend([
        Tag::new(Group::File, "FileType", "XMP".into()),
        Tag::new(Group::File, "FileTypeExtension", "XMP".into()),
        Tag::new(Group::File, "MIMEType", "application/rdf+xml".into()),
    ]);
    output.tags[1].display = Some("xmp".into());
    for message in xmp::extract(&data, &mut output) {
        output
            .diagnostics
            .push(crate::Diagnostic { offset: 0, message });
    }
    Ok(output)
}

/// Rewrites an XMP file, or creates one when `input` is `None`. Every edit
/// goes to XMP, as it does in the reference for an XMP file.
pub(crate) fn rewrite(
    input: Option<&mut (impl Read + Seek)>,
    output: &mut impl Write,
    edits: &[Edit],
    options: &WriteOptions,
) -> Result<WriteReport, Error> {
    let existing = match input {
        Some(input) => {
            let data = contents(input, ReadOptions::default().max_metadata_bytes)?;
            if !detect(&data) {
                return Err(Error::UnsupportedFormat);
            }
            Some(data)
        }
        None => None,
    };
    let mut selected = Vec::new();
    for edit in edits {
        match edit {
            Edit::Set(selector, value) => selected.push((selector, Some(value))),
            Edit::Remove(selector) => selected.push((selector, None)),
            // an XMP file has no EXIF to clear
            Edit::ClearExif => {}
        }
    }
    let (rewritten, applied) = xmp::apply(
        existing.as_deref(),
        &selected,
        &xmp::toolkit(options),
        xmp::Carrier::File,
    )?;
    let mut applied = applied.into_iter();
    let outcomes = edits
        .iter()
        .map(|edit| match edit {
            Edit::ClearExif => EditOutcome::Absent,
            _ if applied.next() == Some(true) => EditOutcome::Applied,
            _ => EditOutcome::Absent,
        })
        .collect();
    match (rewritten, existing) {
        (Some(rewritten), _) => output.write_all(&rewritten.packet)?,
        (None, Some(data)) => output.write_all(&data)?,
        // nothing to create
        (None, None) => {}
    }
    Ok(WriteReport {
        outcomes,
        warnings: Vec::new(),
    })
}

pub(crate) fn detect_exif(head: &[u8]) -> bool {
    super::tiff::detect(head) && head.get(8..16) == Some(b"ExifMeta")
}

pub(crate) fn detect_icc(head: &[u8]) -> bool {
    head.get(36..40) == Some(b"acsp") && crate::icc::validate(head).is_ok()
}

pub(crate) fn read_exif(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
) -> Result<Metadata, Error> {
    let data = contents(input, options.max_metadata_bytes)?;
    let mut output = super::blocks::file("EXIF", "EXIF", "application/unknown");
    super::blocks::Family::Exif.extract(&data, 0, &mut output, options);
    crate::exif::composites(&mut output);
    Ok(output)
}

pub(crate) fn read_icc(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
) -> Result<Metadata, Error> {
    input.rewind()?;
    let mut size = [0; 4];
    input.read_exact(&mut size)?;
    let size = u32::from_be_bytes(size);
    if !(128..=i32::MAX as u32).contains(&size) {
        return Err(Error::InvalidContainer("invalid ICC profile length"));
    }
    let mut budget = options.max_metadata_bytes;
    let data = super::blocks::bytes(input, 0..u64::from(size), &mut budget)?;
    let mut output = super::blocks::file("ICC", "ICC", "application/vnd.iccprofile");
    super::blocks::Family::Icc.extract(&data, 0, &mut output, options);
    Ok(output)
}

pub(crate) fn rewrite_exif(
    input: Option<&mut (impl Read + Seek)>,
    output: &mut impl Write,
    edits: &[Edit],
    options: &WriteOptions,
) -> Result<WriteReport, Error> {
    let existing = input
        .map(|input| contents(input, ReadOptions::default().max_metadata_bytes))
        .transpose()?;
    let (replacement, report) =
        crate::exif::apply_embedded(existing.as_deref(), edits, options, true)?;
    if let Some(bytes) = replacement {
        output.write_all(&bytes)?;
    } else if let Some(bytes) = existing {
        if report.changed() {
            return Err(Error::UnsafeRewrite(
                "deleting all metadata from an EXIF sidecar",
            ));
        }
        output.write_all(&bytes)?;
    }
    Ok(report)
}

pub(crate) fn rewrite_icc(
    input: Option<&mut (impl Read + Seek)>,
    output: &mut impl Write,
    edits: &[Edit],
) -> Result<WriteReport, Error> {
    let existing = input
        .map(|input| contents(input, ReadOptions::default().max_metadata_bytes))
        .transpose()?;
    let mut selected = Vec::new();
    let mut positions = Vec::new();
    for (index, edit) in edits.iter().enumerate() {
        let (selector, value) = match edit {
            Edit::Set(selector, value) => (selector, Some(value)),
            Edit::Remove(selector) => (selector, None),
            Edit::ClearExif => continue,
        };
        if !crate::icc::writes(selector) {
            return Err(Error::UnsupportedTag(selector.clone()));
        }
        positions.push(index);
        selected.push((selector, value));
    }
    let (replacement, applied) = crate::icc::apply(existing.is_some(), selected)?;
    let mut outcomes = vec![EditOutcome::Absent; edits.len()];
    for (index, applied) in positions.into_iter().zip(applied) {
        if applied {
            outcomes[index] = EditOutcome::Applied;
        }
    }
    if let Some(bytes) = replacement.flatten() {
        if existing.as_deref() == Some(bytes) {
            outcomes.fill(EditOutcome::Absent);
        }
        output.write_all(bytes)?;
    } else if let Some(bytes) = existing {
        if replacement.is_some() {
            return Err(Error::UnsafeRewrite(
                "deleting the profile from an ICC sidecar",
            ));
        }
        output.write_all(&bytes)?;
    }
    Ok(WriteReport {
        outcomes,
        warnings: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_packets() {
        assert!(detect(b"\xef\xbb\xbf <?xpacket begin='x'"));
        assert!(detect(b"<x:xmpmeta xmlns:x='adobe:ns:meta/'>"));
        assert!(!detect(b"\xff\xd8\xff"));
        assert!(!detect(b""));
    }
}
