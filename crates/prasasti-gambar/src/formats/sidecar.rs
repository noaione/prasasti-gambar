//! XMP sidecar files: a bare XMP packet, read and rewritten whole.

use std::io::{Read, Seek, Write};

use crate::{
    Edit, EditOutcome, Error, Group, Metadata, ReadOptions, Tag, WriteOptions, WriteReport, xmp,
};

/// Whether `head` starts like an XMP file the reference recognizes.
pub(crate) fn detect(head: &[u8]) -> bool {
    // shortcut: UTF-8 packets only, without leading comments; XML, SVG and
    // UTF-16 or UTF-32 files are left for when those formats are added
    let head = head.strip_prefix(b"\xef\xbb\xbf").unwrap_or(head);
    let start = head
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(head.len());
    let head = &head[start..];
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
    input.take(limit + 1).read_to_end(&mut data)?;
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
