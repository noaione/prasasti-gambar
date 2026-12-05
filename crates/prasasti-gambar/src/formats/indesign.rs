//! Adobe InDesign documents, as the reference's `ProcessIND` reads and
//! writes them: two 4096-byte master pages, the database pages, then
//! contiguous objects, one of which may be the XMP stream.

use std::io::{Read, Seek, SeekFrom, Write};

use crate::{
    Diagnostic, Edit, EditOutcome, Error, Group, Metadata, ReadOptions, WriteOptions, WriteReport,
    xmp,
};

const MASTER_PAGE: [u8; 16] = *b"\x06\x06\xed\xf5\xd8\x1d\x46\xe5\xbd\x31\xef\xe7\xfe\x74\xb7\x1d";
const OBJECT_HEADER: [u8; 16] =
    *b"\xde\x39\x39\x79\x51\x88\x4b\x6c\x8e\x63\xee\xf8\xae\xe0\xdd\x38";
const OBJECT_TRAILER: [u8; 16] =
    *b"\xfd\xce\xdb\x70\xf7\x86\x4b\x4f\xa4\xd3\xc7\x28\xb3\x41\x71\x06";
const PAGE: usize = 4096;
const XMP_START: &[u8] = b"<?xpacket begin=";

pub(crate) fn detect(head: &[u8]) -> bool {
    head.starts_with(&MASTER_PAGE)
}

fn le32(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(data[at..at + 4].try_into().expect("four bytes"))
}

/// Whether the 56 bytes after an object header start an XMP stream: its
/// length word, then the packet header with the UTF-8 BOM.
fn is_xmp(head: &[u8]) -> bool {
    let Some(rest) = head.get(4..).and_then(|rest| rest.strip_prefix(XMP_START)) else {
        return false;
    };
    let Some((&quote, rest)) = rest.split_first() else {
        return false;
    };
    let Some(rest) = rest
        .strip_prefix(b"\xef\xbb\xbf")
        .filter(|_| matches!(quote, b'\'' | b'"'))
        .and_then(|rest| rest.strip_prefix(&[quote]))
        .and_then(|rest| rest.strip_prefix(b" id="))
    else {
        return false;
    };
    let Some((&id_quote, rest)) = rest.split_first() else {
        return false;
    };
    matches!(id_quote, b'\'' | b'"')
        && rest.starts_with(b"W5M0MpCehiHzreSzNTczkc9d")
        && rest.get(24) == Some(&id_quote)
}

/// The document's layout: its file type, the stream byte order and where
/// the contiguous objects start. `Err` holds the reference's message.
fn layout(data: &[u8]) -> Result<(&'static str, bool, usize), &'static str> {
    let kind = if data.get(16..24) == Some(b"DOCUMENT") {
        "INDD"
    } else {
        "IND"
    };
    if data.len() < 2 * PAGE {
        return Err("Unexpected end of file");
    }
    let (first, second) = (&data[..PAGE], &data[PAGE..2 * PAGE]);
    if !second.starts_with(&MASTER_PAGE) {
        return Err("Second master page is invalid");
    }
    let sequence = |page: &[u8]| u64::from_le_bytes(page[264..272].try_into().expect("8 bytes"));
    let current = if sequence(second) > sequence(first) {
        second
    } else {
        first
    };
    let big = match current[24] {
        1 => false,
        2 => true,
        _ => return Err("Invalid stream byte order"),
    };
    let pages = le32(current, 280) as usize;
    if pages < 2 {
        return Err("Invalid page count");
    }
    let start = pages.checked_mul(PAGE).ok_or("Invalid page count")?;
    if start > data.len() {
        return Err("Unexpected end of file");
    }
    Ok((kind, big, start))
}

/// One contiguous object: its 32-byte header, where its data starts and
/// ends, and the XMP length word when it is the XMP stream.
struct Object {
    header: [u8; 32],
    data: std::ops::Range<usize>,
    xmp: Option<u32>,
}

/// The objects up to the zero padding. `Err` holds the reference's message
/// and whether it is the minor non-null padding one.
fn objects(data: &[u8], start: usize, big: bool) -> (Vec<Object>, Option<(&'static str, bool)>) {
    let mut found = Vec::new();
    let mut at = start;
    loop {
        let Some(header) = data.get(at..at + 32) else {
            if at < data.len() {
                // a short header is padding when it is all zeros
                if data[at..].iter().any(|byte| *byte != 0) {
                    return (found, Some(non_null(&data[at..])));
                }
            }
            return (found, None);
        };
        if !header.starts_with(&OBJECT_HEADER) {
            if header.iter().all(|byte| *byte == 0) {
                return (found, None);
            }
            let rest = &data[at..data.len().min(at + 32 + 8192)];
            return (found, Some(non_null(rest)));
        }
        let header: [u8; 32] = header.try_into().expect("32 bytes");
        let len = le32(&header, 24) as usize;
        let begin = at + 32;
        let Some(end) = begin.checked_add(len).filter(|end| *end <= data.len()) else {
            return (found, Some(("Truncated stream data", false)));
        };
        let xmp = (len > 56 && is_xmp(&data[begin..begin + 56])).then(|| {
            let word = data[begin..begin + 4].try_into().expect("four bytes");
            if big {
                u32::from_be_bytes(word)
            } else {
                u32::from_le_bytes(word)
            }
        });
        found.push(Object {
            header,
            data: begin..end,
            xmp,
        });
        let Some(trailer) = data.get(end..end + 32) else {
            return (found, Some(("Unexpected end of file", false)));
        };
        if !trailer.starts_with(&OBJECT_TRAILER) {
            return (found, Some(("Invalid object trailer", false)));
        }
        if trailer[16..24] != header[16..24] {
            return (found, Some(("Non-matching object trailer", false)));
        }
        at = end + 32;
    }
}

/// The reference's message for data after the last object.
fn non_null(rest: &[u8]) -> (&'static str, bool) {
    let n = rest.len();
    let kept = rest
        .iter()
        .rposition(|byte| *byte != 0)
        .map_or(0, |at| at + 1);
    if n > 8190 || kept > 4095 {
        ("Corrupt file or unsupported InDesign version", false)
    } else {
        ("Non-null padding at end of file", true)
    }
}

/// The packet of an XMP stream: the bytes after its length word, cut to
/// that length when it is shorter. `Err` when the stream is truncated.
fn packet<'a>(data: &'a [u8], object: &Object, word: u32) -> Result<&'a [u8], String> {
    let stream = &data[object.data.start + 4..object.data.end];
    let word = word as usize;
    if word <= stream.len() {
        Ok(&stream[..word])
    } else {
        Err(format!(
            "Truncated XMP stream (missing {} bytes)",
            word - stream.len()
        ))
    }
}

fn contents(input: &mut (impl Read + Seek), limit: u64) -> Result<Vec<u8>, Error> {
    let len = input.seek(SeekFrom::End(0))?;
    if len > limit {
        return Err(Error::LimitExceeded("InDesign file bytes"));
    }
    input.rewind()?;
    let mut data = Vec::new();
    input.read_to_end(&mut data)?;
    Ok(data)
}

pub(crate) fn read(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
) -> Result<Metadata, Error> {
    let data = contents(input, options.max_metadata_bytes)?;
    let warn = |output: &mut Metadata, message: String| {
        output.diagnostics.push(Diagnostic {
            location: None,
            offset: 0,
            message,
        });
    };
    let kind = layout(&data).map_or_else(
        |_| {
            if data.get(16..24) == Some(b"DOCUMENT") {
                "INDD"
            } else {
                "IND"
            }
        },
        |(kind, ..)| kind,
    );
    let mut output = super::blocks::file(kind, kind, "application/x-indesign");
    let (big, start) = match layout(&data) {
        Ok((_, big, start)) => (big, start),
        Err(message) => {
            warn(&mut output, message.into());
            return Ok(output);
        }
    };
    let (found, problem) = objects(&data, start, big);
    for object in &found {
        let Some(word) = object.xmp else {
            continue;
        };
        match packet(&data, object, word) {
            Ok(packet) => {
                for message in xmp::extract(packet, &mut output) {
                    warn(&mut output, message);
                }
            }
            Err(message) => {
                warn(&mut output, message);
                return Ok(output);
            }
        }
    }
    if let Some((message, minor)) = problem {
        let message = if minor {
            format!("[minor] {message}")
        } else {
            message.into()
        };
        warn(&mut output, message);
    }
    Ok(output)
}

/// Rewrites the XMP stream like the reference: every edit goes to XMP, the
/// stream is never deleted, and the objects end padded to a whole page.
pub(crate) fn rewrite(
    input: &mut (impl Read + Seek),
    output: &mut impl Write,
    edits: &[Edit],
    options: &WriteOptions,
) -> Result<WriteReport, Error> {
    let data = contents(input, ReadOptions::default().max_metadata_bytes)?;
    let (_, big, start) = layout(&data).map_err(Error::UnsafeRewrite)?;
    let (found, problem) = objects(&data, start, big);
    if let Some((message, _)) = problem {
        // the reference refuses the minor padding error as well
        return Err(Error::UnsafeRewrite(message));
    }
    let toolkit = xmp::toolkit(options);
    let mut report = WriteReport {
        outcomes: vec![EditOutcome::Absent; edits.len()],
        warnings: Vec::new(),
    };
    // a clear empties the packet; the edits after it then apply
    let clear = edits.iter().rposition(|edit| {
        edit.is_clear_all()
            || matches!(edit, Edit::Remove(selector)
                if selector.group == Some(Group::Xmp) && selector.name.eq_ignore_ascii_case("All"))
    });
    let active_from = clear.map_or(0, |pos| pos + 1);
    // only XMP is written; another family's tag is not there to change
    let takes = |edit: &Edit| edit.selector().is_some_and(xmp::writes);
    let active: Vec<&Edit> = edits[active_from..]
        .iter()
        .filter(|edit| takes(edit))
        .collect();
    let mut out = data[..start].to_vec();
    let mut found_xmp = false;
    for object in &found {
        let mut header = object.header;
        let mut body = data[object.data.clone()].to_vec();
        if let Some(word) = object.xmp {
            found_xmp = true;
            let old = packet(&data, object, word)
                .map_err(|_| Error::UnsafeRewrite("Truncated XMP stream"))?;
            if le32(&header, 20) & 0x4000_0000 == 0 {
                return Err(Error::UnsafeRewrite("XMP stream is not writable"));
            }
            let base = if clear.is_some() { None } else { Some(old) };
            let (rewritten, applied) = xmp::apply(
                base,
                &active,
                &[],
                &toolkit,
                xmp::Carrier::Kept,
                &mut report.warnings,
            )?;
            let mut applied = applied.into_iter();
            for (slot, edit) in report.outcomes[active_from..]
                .iter_mut()
                .zip(&edits[active_from..])
            {
                if takes(edit) && applied.next() == Some(true) {
                    *slot = EditOutcome::Applied;
                }
            }
            let new = match (rewritten, clear) {
                (Some(rewritten), _) => Some(rewritten.packet),
                (None, Some(_)) => Some(xmp::empty_packet(&toolkit)),
                (None, None) => None,
            };
            if let Some(new) = new {
                if let Some(pos) = clear {
                    report.outcomes[pos] = EditOutcome::Applied;
                }
                let len = u32::try_from(new.len())
                    .map_err(|_| Error::LimitExceeded("InDesign XMP stream"))?;
                body = if big {
                    len.to_be_bytes().to_vec()
                } else {
                    len.to_le_bytes().to_vec()
                };
                body.extend_from_slice(&new);
                let total = u32::try_from(body.len())
                    .map_err(|_| Error::LimitExceeded("InDesign XMP stream"))?;
                header[24..28].copy_from_slice(&total.to_le_bytes());
                header[28..32].copy_from_slice(&[0xff; 4]);
            }
        }
        out.extend_from_slice(&header);
        out.extend_from_slice(&body);
        out.extend_from_slice(&OBJECT_TRAILER);
        out.extend_from_slice(&header[16..]);
    }
    if !found_xmp {
        report.warnings.push("No XMP stream to edit".into());
    }
    if !report.changed() {
        output.write_all(&data)?;
        return Ok(report);
    }
    let part = (out.len() - start) % PAGE;
    if part != 0 {
        out.resize(out.len() + PAGE - part, 0);
    }
    output.write_all(&out)?;
    Ok(report)
}
