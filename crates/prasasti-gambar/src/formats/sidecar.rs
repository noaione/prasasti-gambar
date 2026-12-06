//! XMP sidecar files: a bare XMP packet, read and rewritten whole.

use std::io::{Read, Seek, Write};

use crate::{
    Diagnostic, Edit, EditOutcome, Error, Group, Metadata, ReadOptions, TagSelector, Value,
    WriteOptions, WriteReport, xmp,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Document {
    Xmp,
    Svg,
    Inx,
    Cos,
    Aae,
    Onp,
    Xml,
}

fn find(data: &[u8], needle: &[u8]) -> Option<usize> {
    data.windows(needle.len()).position(|part| part == needle)
}

fn name_is(markup: &[u8], name: &[u8]) -> bool {
    markup.strip_prefix(name).is_some_and(|tail| {
        tail.first()
            .is_some_and(|byte| byte.is_ascii_whitespace() || matches!(byte, b'/' | b'>'))
    })
}

/// Identifies the carrier by its opening markup. A declaration may precede
/// SVG, RDF or an ordinary XML document.
fn detect(data: &[u8]) -> Option<Document> {
    if (data.starts_with(b"bplist00") || find(data, b"<plist").is_some())
        && find(data, b"adjustmentBaseVersion").is_some()
    {
        return Some(Document::Aae);
    }
    if super::edit_sidecar::is_onp(data) {
        return Some(Document::Onp);
    }
    let mut head = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
    let mut xml = false;
    loop {
        head = &head[head.iter().position(|byte| !byte.is_ascii_whitespace())?..];
        if let Some(comment) = head.strip_prefix(b"<!--") {
            head = &comment[find(comment, b"-->")? + 3..];
        } else if head.starts_with(b"<?xpacket begin=") {
            return Some(Document::Xmp);
        } else if let Some(instruction) = head.strip_prefix(b"<?") {
            let end = find(instruction, b"?>")?;
            if xml && instruction.starts_with(b"aid ") {
                return Some(Document::Inx);
            }
            xml |= instruction.starts_with(b"xml ");
            head = &instruction[end + 2..];
        } else if let Some(doctype) = head.strip_prefix(b"<!DOCTYPE") {
            let doctype = &doctype[doctype.iter().position(|b| !b.is_ascii_whitespace())?..];
            return name_is(doctype, b"svg").then_some(Document::Svg);
        } else {
            break;
        }
    }
    if name_is(head, b"<IMG") && find(head, b"<E ").is_some() {
        Some(Document::Cos)
    } else if name_is(head, b"<svg") {
        Some(Document::Svg)
    } else if [
        &b"<x:xmpmeta"[..],
        b"<x:xapmeta",
        b"<xmp:xmpmeta",
        b"<xmp:xapmeta",
        b"<rdf:RDF",
    ]
    .iter()
    .any(|signature| name_is(head, signature))
    {
        Some(Document::Xmp)
    } else if xml && head.starts_with(b"<") {
        Some(Document::Xml)
    } else {
        None
    }
}

fn inx_packet(data: &[u8]) -> Result<Option<&[u8]>, &'static str> {
    let start = b"<![CDATA[<?xpacket begin";
    let Some(at) = find(data, start) else {
        return Ok(None);
    };
    let packet = &data[at + b"<![CDATA[".len()..];
    let end = [
        b"<?xpacket end=\"r\"?>]]>".as_slice(),
        b"<?xpacket end=\"w\"?>]]>",
    ]
    .into_iter()
    .filter_map(|suffix| find(packet, suffix).map(|at| at + suffix.len() - 3))
    .min()
    .ok_or("Missing xpacket end")?;
    Ok(Some(&packet[..end]))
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
    extension: Option<&str>,
) -> Result<Metadata, Error> {
    let data = xmp::decode(&contents(input, options.max_metadata_bytes)?);
    let document = detect(&data).ok_or(Error::UnsupportedFormat)?;
    let (kind, mime) = match document {
        Document::Aae => return super::edit_sidecar::read_aae(&data, options),
        Document::Onp => return super::edit_sidecar::read_onp(&data, options),
        // the reference names a document declaring Nikon's settings namespace NXD
        Document::Xmp
            if find(&data, b"=\"http://ns.nikon.com/BASIC_PARAM").is_some()
                || find(&data, b"='http://ns.nikon.com/BASIC_PARAM").is_some() =>
        {
            ("NXD", "application/rdf+xml")
        }
        Document::Xmp => ("XMP", "application/rdf+xml"),
        Document::Svg => ("SVG", "image/svg+xml"),
        Document::Inx => ("INX", "application/x-indesign-interchange"),
        Document::Cos if extension.is_some_and(|ext| ext.eq_ignore_ascii_case("newer")) => {
            ("XML", "application/xml")
        }
        Document::Cos => ("COS", "application/octet-stream"),
        Document::Xml => ("XML", "application/xml"),
    };
    let mut output = super::blocks::file(kind, kind, mime);
    let messages = match document {
        Document::Svg => xmp::extract_svg(&data, &mut output),
        Document::Cos => xmp::extract_capture_one(&data, &mut output),
        Document::Inx => match inx_packet(&data) {
            Ok(Some(packet)) => xmp::extract(packet, &mut output),
            Ok(None) => Vec::new(),
            Err(message) => vec![message.to_owned()],
        },
        _ => xmp::extract(&data, &mut output),
    };
    output
        .diagnostics
        .extend(messages.into_iter().map(|message| Diagnostic {
            location: None,
            offset: 0,
            message,
        }));
    if document == Document::Svg {
        let mut manifest = Metadata::default();
        let mut documents = 0;
        for tag in &output.tags {
            if tag.group() == Group::Jumbf
                && let Value::Bytes(data) = tag.value()
            {
                super::jumbf::extract(data, 0, &mut documents, &mut manifest, options);
            }
        }
        output.tags.extend(manifest.tags);
        output.diagnostics.extend(manifest.diagnostics);
    }
    crate::exif::composites(&mut output);
    crate::iptc::composites(&mut output);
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
            match detect(&xmp::decode(&data)) {
                Some(Document::Xmp) => {}
                Some(Document::Svg) => return Err(Error::UnsafeRewrite("writing SVG metadata")),
                Some(Document::Inx) => return Err(Error::UnsafeRewrite("writing INX metadata")),
                Some(Document::Cos | Document::Aae | Document::Onp) => {
                    return Err(Error::UnsafeRewrite("read-only raster image"));
                }
                Some(Document::Xml) => {
                    return Err(Error::UnsafeRewrite("writing non-RDF XML metadata"));
                }
                None => return Err(Error::UnsupportedFormat),
            }
            Some(data)
        }
        None => None,
    };
    // an XMP file has no EXIF to clear
    let clear_pos = edits
        .iter()
        .rposition(|edit| edit.is_clear_all() && !edit.keeps_block(crate::KeepBlock::Xmp));
    let mut warnings = Vec::new();
    let cleared_existing = clear_pos.is_some() && existing.is_some();
    let (rewritten, outcomes) = if let Some(pos) = clear_pos {
        let active = &edits[pos + 1..];
        let (rewritten, applied) = xmp::apply(
            None,
            &active.iter().collect::<Vec<_>>(),
            &[],
            &xmp::toolkit(options),
            xmp::Carrier::File,
            &mut warnings,
        )?;
        let mut outcomes = vec![EditOutcome::Absent; edits.len()];
        if existing.is_some() {
            outcomes[pos] = EditOutcome::Applied;
        }
        for (slot, applied) in outcomes[pos + 1..].iter_mut().zip(applied) {
            if applied {
                *slot = EditOutcome::Applied;
            }
        }
        (rewritten, outcomes)
    } else {
        let selected: Vec<&Edit> = edits
            .iter()
            .filter(|edit| !matches!(edit, Edit::ClearExif) && !edit.is_clear_all())
            .collect();
        let (rewritten, applied) = xmp::apply(
            existing.as_deref(),
            &selected,
            &[],
            &xmp::toolkit(options),
            xmp::Carrier::File,
            &mut warnings,
        )?;
        let mut applied = applied.into_iter();
        let outcomes = edits
            .iter()
            .map(|edit| match edit {
                Edit::ClearExif => EditOutcome::Absent,
                edit if edit.is_clear_all() => EditOutcome::Absent,
                _ if applied.next() == Some(true) => EditOutcome::Applied,
                _ => EditOutcome::Absent,
            })
            .collect();
        (rewritten, outcomes)
    };
    match (rewritten, existing) {
        (Some(rewritten), _) => output.write_all(&rewritten.packet)?,
        (None, Some(data)) if !cleared_existing => output.write_all(&data)?,
        // nothing to create or cleared to empty
        (None, _) => {}
    }
    Ok(WriteReport { outcomes, warnings })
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
    let icc_selector = TagSelector::named("ICC_Profile");
    for (index, edit) in edits.iter().enumerate() {
        let (selector, value) = match edit {
            Edit::Set(selector, value) => (selector, Some(value)),
            Edit::Remove(selector) if !edit.is_clear_all() => (selector, None),
            Edit::AddItems(selector, _) | Edit::RemoveItems(selector, _) => {
                return Err(Error::UnsupportedTag(selector.clone()));
            }
            Edit::ClearExif => continue,
            Edit::ClearAll | Edit::ClearExcept(_) | Edit::Remove(_) => {
                if !edit.keeps_block(crate::KeepBlock::Icc) && existing.is_some() {
                    positions.push(index);
                    selected.push((&icc_selector, None));
                }
                continue;
            }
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

/// An XMP file read as `.nksc` is the reference's Nikon sidecar type.
pub(crate) fn nikon_alias(output: &mut Metadata, extension: &str) {
    if extension.eq_ignore_ascii_case("nksc")
        && output.tags.first().is_some_and(|tag| {
            tag.group == Group::File
                && tag.name() == "FileType"
                && tag.value() == &Value::from("XMP")
        })
    {
        output.tags.splice(
            ..3,
            super::blocks::file("NKSC", "NKSC", "application/x-nikon-nxstudio").tags,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_packets() {
        assert!(detect(b"\xef\xbb\xbf <?xpacket begin='x'") == Some(Document::Xmp));
        assert!(detect(b"<x:xmpmeta xmlns:x='adobe:ns:meta/'>") == Some(Document::Xmp));
        assert!(detect(b"\xff\xd8\xff").is_none());
        assert!(detect(b"").is_none());
    }
}
