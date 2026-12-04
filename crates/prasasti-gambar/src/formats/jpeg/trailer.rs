//! Trailers after the JPEG end-of-image marker, found from the end of the
//! file the way the reference's `IdentifyTrailer` does.

use std::borrow::Cow;
use std::io::{Read, Seek, SeekFrom};

use crate::{Edit, Error, Group, Metadata, Tag, TagSelector, Value, iptc, number};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    /// AXS File Concatenation Protocol; its directory holds absolute offsets.
    Afcp,
    FotoStation,
    PhotoMechanic,
    Vivo,
    Samsung,
    Mie,
    Opaque,
}

const VIVO_FOOTER: &[u8] = b"\xff\xff\xff\xff\x1b*9HWfu\x84\x93\xa2\xb1";

pub(in crate::formats) struct Trailer {
    kind: Kind,
    pub start: u64,
    pub end: u64,
}

impl Trailer {
    pub(in crate::formats) fn needs_rewrite(&self, iptc: bool) -> bool {
        matches!(self.kind, Kind::Afcp | Kind::Samsung)
            || (matches!(self.kind, Kind::FotoStation | Kind::Mie) && iptc)
    }

    pub(in crate::formats) fn rebuild(
        &self,
        data: &[u8],
        destination: u64,
        edits: &[IptcEdit<'_>],
        applied: &mut [bool],
        offset_minutes: Option<i16>,
        warnings: &mut Vec<String>,
    ) -> Result<Vec<u8>, Error> {
        match self.kind {
            Kind::Afcp => afcp_at(
                data,
                self.start,
                destination,
                edits,
                applied,
                offset_minutes,
                warnings,
            ),
            Kind::Samsung => samsung_at(data, destination),
            Kind::FotoStation => foto_edit(data, edits, applied, offset_minutes, warnings),
            Kind::Mie => mie_edit(data, edits, applied, offset_minutes, warnings),
            _ => unreachable!("check whether the trailer needs rewriting"),
        }
    }
}

fn read_at(input: &mut (impl Read + Seek), at: u64, len: usize) -> Result<Vec<u8>, Error> {
    input.seek(SeekFrom::Start(at))?;
    let mut buffer = vec![0; len];
    input.read_exact(&mut buffer)?;
    Ok(buffer)
}

/// The known trailers between `first` (the end of the image) and `end`,
/// last first. Scanning stops at data it does not recognize.
pub(in crate::formats) fn scan(
    input: &mut (impl Read + Seek),
    first: u64,
    end: u64,
) -> Result<Vec<Trailer>, Error> {
    let mut found = Vec::new();
    let mut end = end;
    // shortcut: trailers without a recognized boundary stop the scan.
    // Add their own offset handling before changing their payloads.
    while end - first >= 12 {
        let tail = read_at(input, end - 12, 12)?;
        let start = if end - first >= VIVO_FOOTER.len() as u64
            && tail == VIVO_FOOTER[VIVO_FOOTER.len() - 12..]
            && end - first < 10_000_000
        {
            let data = read_at(input, first, (end - first) as usize)?;
            data.ends_with(VIVO_FOOTER)
                .then(|| {
                    let stream = data.windows(10).position(|bytes| bytes == b"streamdata");
                    let json = data.windows(6).position(|bytes| bytes == b"vivo{\"");
                    stream
                        .into_iter()
                        .chain(json)
                        .min()
                        .map(|at| (Kind::Vivo, first + at as u64))
                })
                .flatten()
        } else if (tail.ends_with(b"QDIOBS") || tail.ends_with(b"\0\0SEFT"))
            && end - first <= 16 * 1024 * 1024
        {
            let data = read_at(input, first, (end - first) as usize)?;
            samsung(&data).map(|info| (Kind::Samsung, first + info.start as u64))
        } else if tail.ends_with(b"\x10\x04")
            || tail.ends_with(b"\x18\x04")
            || tail.ends_with(b"\x10\x08")
            || tail.ends_with(b"\x18\x08")
        {
            let wide = tail[11] == 8;
            let length = if wide { 22 } else { 18 };
            if end - first < length {
                break;
            }
            let footer = read_at(input, end - length, length as usize)?;
            let marker = if wide {
                b"~\0\x04\0zmie~\0\0\x0a"
            } else {
                b"~\0\x04\0zmie~\0\0\x06"
            };
            if footer.starts_with(marker) {
                let mut size = [0; 8];
                let count = if wide { 8 } else { 4 };
                let size = if tail[10] == 0x10 {
                    size[8 - count..].copy_from_slice(&footer[12..12 + count]);
                    u64::from_be_bytes(size)
                } else {
                    size[..count].copy_from_slice(&footer[12..12 + count]);
                    u64::from_le_bytes(size)
                };
                trailer_start(first, end, size, length).map(|(_, start)| (Kind::Mie, start))
            } else {
                None
            }
        } else if end - first >= 64
            && let footer = read_at(input, end - 64, 64)?
            && footer.starts_with(b"CANON OPTIONAL DATA\0")
        {
            let size = u64::from(u32::from_be_bytes(
                footer[20..24].try_into().expect("4 bytes"),
            ));
            let found = trailer_start(first, end, size + 92, 92);
            if let Some((_, start)) = found
                && read_at(input, start, 20)? == b"CANON OPTIONAL DATA\0"
            {
                found
            } else {
                None
            }
        } else if tail.starts_with(b"AXS!") || tail.starts_with(b"AXS*") {
            let order = tail[3];
            let at = u64::from(if order == b'!' {
                u32::from_be_bytes(tail[4..8].try_into().expect("4 bytes"))
            } else {
                u32::from_le_bytes(tail[4..8].try_into().expect("4 bytes"))
            });
            let valid = at >= first && at < end - 12 && read_at(input, at, 4)? == tail[..4];
            valid.then_some((Kind::Afcp, at))
        } else if tail.ends_with(b"\xa1\xb2\xc3\xd4") {
            // records, each ending in a tag, its size and the signature
            let mut at = end;
            while at - first >= 10 {
                let footer = read_at(input, at - 10, 10)?;
                let size = u64::from(u32::from_be_bytes(
                    footer[2..6].try_into().expect("4 bytes"),
                ));
                if footer[6..] != *b"\xa1\xb2\xc3\xd4" || size < 10 || size > at - first {
                    break;
                }
                at -= size;
            }
            (at < end).then_some((Kind::FotoStation, at))
        } else if tail.ends_with(b"cbipcbbl") {
            let size = u64::from(u32::from_be_bytes(tail[..4].try_into().expect("4 bytes")));
            (size < 0x8000_0000 && size + 12 <= end - first)
                .then(|| (Kind::PhotoMechanic, end - 12 - size))
        } else {
            None
        };
        let Some((kind, start)) = start else {
            break;
        };
        found.push(Trailer { kind, start, end });
        end = start;
    }
    Ok(found)
}

fn trailer_start(first: u64, end: u64, size: u64, minimum: u64) -> Option<(Kind, u64)> {
    (size >= minimum && size <= end - first).then(|| (Kind::Opaque, end - size))
}

struct SamsungEntry<'a> {
    id: u16,
    name: &'a [u8],
    data: &'a [u8],
    offset: usize,
}

struct Samsung<'a> {
    start: usize,
    qdio: Option<usize>,
    entries: Vec<SamsungEntry<'a>>,
}

fn le32(data: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?) as usize)
}

fn samsung(data: &[u8]) -> Option<Samsung<'_>> {
    let mut end = data.len() - if data.ends_with(b"QDIOBS") { 2 } else { 0 };
    let mut qdio = None;
    loop {
        let footer = data.get(end.checked_sub(8)?..end)?;
        let size = le32(footer, 0)?;
        if !(4..0x10000).contains(&size) {
            return None;
        }
        let start = end.checked_sub(size + 8)?;
        let body = data.get(start..end - 8)?;
        end = start;
        match &footer[4..] {
            b"QDIO" if body.len() == 20 && body.starts_with(b"QDIO") => qdio = Some(start + 12),
            b"SEFT" if body.starts_with(b"SEFH") => {
                let count = le32(body, 8)?;
                let fields = body.get(12..12 + count.checked_mul(12)?)?;
                let mut entries = Vec::new();
                let mut first = start;
                for entry in fields.as_chunks::<12>().0 {
                    let id = u16::from_le_bytes([entry[2], entry[3]]);
                    let from = start.checked_sub(le32(entry, 4)?)?;
                    let to = from.checked_add(le32(entry, 8)?)?;
                    if to > start {
                        return None;
                    }
                    let value = data.get(from..to)?;
                    let label_end = 8usize.checked_add(le32(value, 4)?)?;
                    first = first.min(from);
                    entries.push(SamsungEntry {
                        id,
                        name: value.get(8..label_end)?,
                        data: value.get(label_end..)?,
                        offset: from + label_end,
                    });
                }
                return Some(Samsung {
                    start: first,
                    qdio,
                    entries,
                });
            }
            _ => return None,
        }
    }
}

fn samsung_at(data: &[u8], start: u64) -> Result<Vec<u8>, Error> {
    let invalid = || Error::UnsafeRewrite("a malformed Samsung trailer");
    let info = samsung(data).ok_or_else(invalid)?;
    let mut output = data.to_vec();
    if let Some(at) = info.qdio {
        let audio = info
            .entries
            .iter()
            .find(|entry| entry.id == 0x0100)
            .ok_or_else(invalid)?;
        let start = u32::try_from(start.checked_add(audio.offset as u64).ok_or_else(invalid)?)
            .map_err(|_| invalid())?;
        let end = start
            .checked_add(u32::try_from(audio.data.len()).map_err(|_| invalid())?)
            .ok_or_else(invalid)?;
        output[at..at + 4].copy_from_slice(&start.to_le_bytes());
        output[at + 4..at + 8].copy_from_slice(&end.to_le_bytes());
    }
    Ok(output)
}

fn samsung_tags(data: &[u8], output: &mut Metadata) {
    let Some(info) = samsung(data) else {
        return;
    };
    for entry in info.entries {
        let (name, label) = match entry.id {
            1 => (
                if entry.name == b"DualShot_2" {
                    "EmbeddedImage2"
                } else {
                    "EmbeddedImage"
                },
                "EmbeddedImageName",
            ),
            0x0100 => ("EmbeddedAudioFile", "EmbeddedAudioFileName"),
            0x0201 => ("SurroundShotVideo", "SurroundShotVideoName"),
            0x0a20 => ("DualCameraImage", "DualCameraImageName"),
            0x0a30 if entry.data.len() != 12 => ("EmbeddedVideoFile", "EmbeddedVideoType"),
            _ => continue,
        };
        output.tags.push(Tag::new(
            Group::Samsung,
            label,
            String::from_utf8_lossy(entry.name).into_owned().into(),
        ));
        output.tags.push(Tag::new(
            Group::Samsung,
            name,
            Value::Bytes(entry.data.to_vec()),
        ));
    }
}

type IptcEdit<'a> = &'a Edit;
type AfcpEntry<'a> = (&'a [u8], &'a [u8]);

fn afcp_entries(data: &[u8], start: u64) -> Option<Vec<AfcpEntry<'_>>> {
    let big = data.get(3)? == &b'!';
    let get32 = |at: usize| -> Option<u32> {
        let bytes = data.get(at..at + 4)?.try_into().ok()?;
        Some(if big {
            u32::from_be_bytes(bytes)
        } else {
            u32::from_le_bytes(bytes)
        })
    };
    let count = data.get(6..8)?.try_into().ok()?;
    let count = if big {
        u16::from_be_bytes(count)
    } else {
        u16::from_le_bytes(count)
    };
    (0..usize::from(count))
        .map(|index| {
            let entry = 12 + 12 * index;
            let size = get32(entry + 4)? as usize;
            let offset = usize::try_from(u64::from(get32(entry + 8)?).checked_sub(start)?).ok()?;
            let body = data.get(offset..offset.checked_add(size)?)?;
            Some((data.get(entry..entry + 4)?, body))
        })
        .collect()
}

fn edit_iptc<'a>(
    old: &'a [u8],
    edits: &[IptcEdit<'_>],
    applied: &mut [bool],
    offset_minutes: Option<i16>,
    warnings: &mut Vec<String>,
) -> Result<Cow<'a, [u8]>, Error> {
    if edits.is_empty() {
        return Ok(Cow::Borrowed(old));
    }
    let (replacement, outcomes) = iptc::apply(Some(old), edits, offset_minutes, warnings)?;
    for (applied, outcome) in applied.iter_mut().zip(outcomes) {
        *applied |= outcome;
    }
    Ok(replacement.map_or(Cow::Borrowed(old), Cow::Owned))
}

/// AFCP directory entries hold absolute offsets to their data.
fn afcp_at(
    data: &[u8],
    start: u64,
    new_start: u64,
    edits: &[IptcEdit<'_>],
    applied: &mut [bool],
    offset_minutes: Option<i16>,
    warnings: &mut Vec<String>,
) -> Result<Vec<u8>, Error> {
    let invalid = || Error::UnsafeRewrite("a malformed AFCP trailer");
    let entries = afcp_entries(data, start).ok_or_else(invalid)?;
    let mut records = Vec::new();
    for (id, body) in entries {
        let replacement = if id == b"IPTC" {
            let edited = edit_iptc(body, edits, applied, offset_minutes, warnings)?;
            if edited.is_empty() && matches!(edited, Cow::Owned(_)) {
                continue;
            }
            edited
        } else {
            Cow::Borrowed(body)
        };
        records.push((id, replacement));
    }
    if records.is_empty() {
        return Ok(Vec::new());
    }
    let big = data[3] == b'!';
    let put32 = |value: u32| {
        if big {
            value.to_be_bytes()
        } else {
            value.to_le_bytes()
        }
    };
    let count = u16::try_from(records.len()).map_err(|_| invalid())?;
    let start = u32::try_from(new_start).map_err(|_| invalid())?;
    let values_at = start
        .checked_add(12 + 12 * u32::from(count))
        .ok_or_else(invalid)?;
    let mut out = data[..6].to_vec();
    out.extend(if big {
        count.to_be_bytes()
    } else {
        count.to_le_bytes()
    });
    out.extend([0; 4]);
    let mut values = Vec::new();
    for (id, body) in records {
        let size = u32::try_from(body.len()).map_err(|_| invalid())?;
        let position = u32::try_from(values.len())
            .ok()
            .and_then(|size| values_at.checked_add(size))
            .ok_or_else(invalid)?;
        out.extend_from_slice(id);
        out.extend(put32(size));
        out.extend(put32(position));
        values.extend_from_slice(&body);
    }
    out.extend(values);
    out.extend_from_slice(&data[..4]);
    out.extend(put32(start));
    out.extend([0; 4]);
    Ok(out)
}

/// One MIE element: `start` is its `~` sync byte, `value` its data, or the
/// contents for a group of unknown length.
struct MieElement<'a> {
    format: u8,
    tag: &'a [u8],
    start: usize,
    value: std::ops::Range<usize>,
}

fn is_mie_group(format: u8) -> bool {
    format & 0xf3 == 0x10
}

fn mie_element(data: &[u8], at: usize, big: bool) -> Option<MieElement<'_>> {
    let header = data.get(at..at.checked_add(4)?)?;
    if header[0] != b'~' {
        return None;
    }
    let tag_end = at + 4 + usize::from(header[2]);
    let tag = data.get(at + 4..tag_end)?;
    let (mut len, mut value) = (u64::from(header[3]), tag_end);
    if len > 252 {
        let count = 1 << (256 - len);
        let bytes = data.get(value..value + count)?;
        let fold = |sum: u64, byte: &u8| sum << 8 | u64::from(*byte);
        len = if big {
            bytes.iter().fold(0, fold)
        } else {
            bytes.iter().rev().fold(0, fold)
        };
        value += count;
    }
    let end = value.checked_add(usize::try_from(len).ok()?)?;
    data.get(value..end)?;
    Some(MieElement {
        format: header[1],
        tag,
        start: at,
        value: value..end,
    })
}

/// The elements of the group whose contents start at `at`, and where its
/// terminator starts and ends.
fn mie_group(
    data: &[u8],
    mut at: usize,
    big: bool,
    depth: u8,
) -> Option<(Vec<MieElement<'_>>, usize, usize)> {
    let mut elements = Vec::new();
    loop {
        let mut element = mie_element(data, at, big)?;
        if element.tag.is_empty() {
            return Some((elements, at, element.value.end));
        }
        // a group of unknown length runs to its own terminator
        if is_mie_group(element.format) && element.value.is_empty() {
            let inner = element.format & 0x08 == 0;
            let (_, _, end) = mie_group(data, element.value.start, inner, depth.checked_sub(1)?)?;
            element.value.end = end;
        }
        at = element.value.end;
        elements.push(element);
    }
}

/// The `Meta` group of the trailer's first `0MIE` group.
struct MieMeta<'a> {
    elements: Vec<MieElement<'a>>,
    terminator: usize,
    big: bool,
    iptc: Option<usize>,
}

fn mie_meta(data: &[u8]) -> Option<MieMeta<'_>> {
    let main = mie_element(data, 0, data.get(1)? & 0x08 == 0)?;
    if main.tag != b"0MIE" || !is_mie_group(main.format) || !main.value.is_empty() {
        return None;
    }
    let (elements, ..) = mie_group(data, main.value.start, main.format & 0x08 == 0, 16)?;
    let meta = elements
        .into_iter()
        .find(|element| element.tag == b"Meta")?;
    // shortcut: compressed or sized Meta groups are left alone, until a file has one
    if meta.format & 0x04 != 0 || data[meta.start + 3] != 0 {
        return None;
    }
    let big = meta.format & 0x08 == 0;
    let (elements, terminator, _) = mie_group(data, meta.value.start, big, 16)?;
    let iptc = elements.iter().position(|element| element.tag == b"IPTC");
    Some(MieMeta {
        elements,
        terminator,
        big,
        iptc,
    })
}

/// The uncompressed IPTC block of the trailer's `Meta` group.
fn mie_iptc(data: &[u8]) -> Option<&[u8]> {
    let meta = mie_meta(data)?;
    let element = &meta.elements[meta.iptc?];
    (element.format & 0x04 == 0 && !is_mie_group(element.format))
        .then(|| &data[element.value.clone()])
}

/// Edits the IPTC element of the trailer's `Meta` group, adding one like the
/// reference does, and stores the new trailer size in its footer.
fn mie_edit(
    data: &[u8],
    edits: &[IptcEdit<'_>],
    applied: &mut [bool],
    offset_minutes: Option<i16>,
    warnings: &mut Vec<String>,
) -> Result<Vec<u8>, Error> {
    // shortcut: a trailer without a Meta group gets no IPTC, until one turns up
    let Some(meta) = mie_meta(data) else {
        return Ok(data.to_vec());
    };
    let (range, format, old) = match meta.iptc.map(|index| &meta.elements[index]) {
        Some(element) if element.format & 0x04 != 0 || is_mie_group(element.format) => {
            return Err(Error::UnsafeRewrite("a compressed MIE IPTC element"));
        }
        Some(element) => (
            element.start..element.value.end,
            element.format,
            Some(&data[element.value.clone()]),
        ),
        None => {
            // elements are sorted by tag name
            let at = meta
                .elements
                .iter()
                .find(|element| element.tag > b"IPTC".as_slice())
                .map_or(meta.terminator, |element| element.start);
            (at..at, 0, None)
        }
    };
    let (replacement, outcomes) = iptc::apply(old, edits, offset_minutes, warnings)?;
    for (applied, outcome) in applied.iter_mut().zip(outcomes) {
        *applied |= outcome;
    }
    let Some(value) = replacement else {
        return Ok(data.to_vec());
    };
    let mut element = Vec::new();
    if !value.is_empty() {
        let order = |bytes: &[u8]| {
            let mut bytes = bytes.to_vec();
            if !meta.big {
                bytes.reverse();
            }
            bytes
        };
        let (code, extended) = match value.len() {
            len @ 0..253 => (len as u8, Vec::new()),
            len => match u16::try_from(len) {
                Ok(len) => (255, order(&len.to_be_bytes())),
                Err(_) => {
                    let len =
                        u32::try_from(len).map_err(|_| Error::LimitExceeded("MIE IPTC bytes"))?;
                    (254, order(&len.to_be_bytes()))
                }
            },
        };
        element.extend([b'~', format, 4, code]);
        element.extend(b"IPTC");
        element.extend(extended);
        element.extend(value);
    }
    let mut out = [&data[..range.start], &element, &data[range.end..]].concat();
    // the footer ends in the trailer size, then its group format and width
    let (format, width) = (out[out.len() - 2], usize::from(out[out.len() - 1]));
    let size = out.len() as u64;
    if width == 4 && size > u64::from(u32::MAX) {
        return Err(Error::LimitExceeded("MIE trailer bytes"));
    }
    let bytes = if format == 0x10 {
        size.to_be_bytes()[8 - width..].to_vec()
    } else {
        size.to_le_bytes()[..width].to_vec()
    };
    let at = out.len() - 2 - width;
    out[at..at + width].copy_from_slice(&bytes);
    Ok(out)
}

fn foto_records(data: &[u8]) -> Option<Vec<(u16, &[u8])>> {
    let mut records = Vec::new();
    let mut at = data.len();
    while at != 0 {
        let footer = data.get(at.checked_sub(10)?..at)?;
        if &footer[6..] != b"\xa1\xb2\xc3\xd4" {
            return None;
        }
        let size = u32::from_be_bytes(footer[2..6].try_into().expect("4 bytes")) as usize;
        if size < 10 || size > at {
            return None;
        }
        records.push((
            u16::from_be_bytes([footer[0], footer[1]]),
            &data[at - size..at - 10],
        ));
        at -= size;
    }
    Some(records)
}

fn foto_edit(
    data: &[u8],
    edits: &[IptcEdit<'_>],
    applied: &mut [bool],
    offset_minutes: Option<i16>,
    warnings: &mut Vec<String>,
) -> Result<Vec<u8>, Error> {
    let records =
        foto_records(data).ok_or(Error::UnsafeRewrite("a malformed FotoStation trailer"))?;
    let mut out = Vec::new();
    for (id, body) in records.into_iter().rev() {
        let body = if id == 1 {
            edit_iptc(body, edits, applied, offset_minutes, warnings)?
        } else {
            Cow::Borrowed(body)
        };
        if id == 1 && body.is_empty() && matches!(body, Cow::Owned(_)) {
            continue;
        }
        let size = u32::try_from(body.len())
            .ok()
            .and_then(|size| size.checked_add(10))
            .ok_or(Error::LimitExceeded("FotoStation trailer bytes"))?;
        out.extend_from_slice(&body);
        out.extend(id.to_be_bytes());
        out.extend(size.to_be_bytes());
        out.extend(b"\xa1\xb2\xc3\xd4");
    }
    Ok(out)
}

/// Reads the tags of the trailers `scan` found. `iptc_count` numbers IPTC
/// outside APP13 as the reference's `IPTC2`, `IPTC3`, ...
pub(in crate::formats) fn extract(
    input: &mut (impl Read + Seek),
    trailers: &[Trailer],
    output: &mut Metadata,
    iptc_count: &mut usize,
    budget: &mut u64,
    unknown_tags: bool,
) -> Result<Vec<String>, Error> {
    let mut warnings = Vec::new();
    for trailer in trailers {
        if matches!(trailer.kind, Kind::Opaque) {
            continue;
        }
        let data = crate::formats::blocks::bytes(input, trailer.start..trailer.end, budget)?;
        match trailer.kind {
            Kind::Afcp => afcp(
                &data,
                trailer.start,
                output,
                iptc_count,
                &mut warnings,
                unknown_tags,
            ),
            Kind::FotoStation => {
                foto_station(&data, output, iptc_count, &mut warnings, unknown_tags)
            }
            Kind::PhotoMechanic => photo_mechanic(&data[..data.len() - 12], output),
            Kind::Vivo => vivo(&data, output),
            Kind::Samsung => samsung_tags(&data, output),
            Kind::Mie => {
                if let Some(value) = mie_iptc(&data) {
                    trailer_iptc(value, output, iptc_count, &mut warnings, unknown_tags);
                }
            }
            Kind::Opaque => unreachable!("opaque trailer already skipped"),
        }
    }
    Ok(warnings)
}

fn vivo(data: &[u8], output: &mut Metadata) {
    let mut tag = |name, value| {
        let mut tag = Tag::new(Group::Trailer, name, value);
        tag.location = Some("Vivo".into());
        output.tags.push(tag);
    };
    if let Some(image) = data.strip_prefix(b"streamdata")
        && image.starts_with(b"\xff\xd8\xff")
        && let Some(end) = image
            .windows(12)
            .position(|bytes| bytes == b"\xff\xd9streaminfo" || bytes == b"\xff\xd9streamcoun")
    {
        tag("HDRImage", Value::Bytes(image[..end + 2].to_vec()));
    }
    if let Some(start) = data.windows(6).position(|bytes| bytes == b"vivo{\"") {
        let json = &data[start + 4..];
        if let Some(end) = json.windows(2).position(|bytes| bytes == b"}\0") {
            tag(
                "JSONInfo",
                String::from_utf8_lossy(&json[..=end]).into_owned().into(),
            );
        }
    }
}

/// Google's XMP directory describes the size and type of each trailer payload.
pub(super) fn google(
    input: &mut (impl Read + Seek),
    first: u64,
    end: u64,
    output: &mut Metadata,
    budget: &mut u64,
) -> Result<Vec<String>, Error> {
    let Some(Value::List(entries)) = output
        .get(&TagSelector::qualified(Group::Xmp, "ContainerDirectory"))
        .map(Tag::value)
    else {
        return Ok(Vec::new());
    };
    fn field<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
        let Value::Struct(fields) = value else {
            return None;
        };
        fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
    }
    fn text(value: &Value) -> Option<&str> {
        if let Value::Text(text) = value {
            Some(text)
        } else {
            None
        }
    }
    fn number(value: &Value) -> Option<u64> {
        value.as_u64().or_else(|| text(value)?.parse().ok())
    }
    let entries = entries
        .iter()
        .skip(1)
        .filter_map(|entry| {
            let item = field(entry, "Item").unwrap_or(entry);
            let semantic = field(item, "Semantic")
                .or_else(|| field(item, "DataURI"))
                .and_then(text)?;
            let mime = field(item, "Mime").and_then(text)?;
            let size = field(item, "Length").and_then(number)?;
            let padding = field(item, "Padding").and_then(number).unwrap_or(0);
            Some((semantic.to_owned(), mime.to_owned(), size, padding))
        })
        .collect::<Vec<_>>();
    let mut warnings = Vec::new();
    let mut at = first;
    for (semantic, mime, size, padding) in entries {
        let magic: fn(&[u8]) -> bool = match mime.as_str() {
            "image/jpeg" => |data| matches!(data, [0xff, 0xd8, 0xff, 0xdb | 0xe0 | 0xe1, ..]),
            "video/mp4" => {
                |data| matches!(data, [0, 0, 0, _, b'f', b't', b'y', b'p', rest @ ..] if rest.starts_with(b"mp42") || rest.starts_with(b"isom"))
            }
            _ => {
                warnings.push(format!("Google trailer {semantic} {mime} not handled"));
                continue;
            }
        };
        let missing = || format!("[minor] Error reading {semantic} {mime} from trailer");
        if end.saturating_sub(at) < 16 || size > end - at {
            warnings.push(missing());
            break;
        }
        if size == 0 {
            continue;
        }
        let mut prefix = [0; 16];
        input.seek(SeekFrom::Start(at))?;
        input.read_exact(&mut prefix)?;
        if !magic(&prefix) {
            let bytes = if at == first && end - at <= *budget {
                crate::formats::blocks::bytes(input, at..end, budget)?
            } else {
                warnings.push(missing());
                break;
            };
            if let Some(offset) = bytes.windows(16).position(magic) {
                at += offset as u64;
            } else {
                warnings.push(missing());
                break;
            }
        }
        let Some(stop) = at.checked_add(size).filter(|&stop| stop <= end) else {
            warnings.push(missing());
            break;
        };
        let body = crate::formats::blocks::bytes(input, at..stop, budget)?;
        let name = match semantic.as_str() {
            "GainMap" => "GainMapImage".to_owned(),
            "MotionPhoto" => "MotionPhotoVideo".to_owned(),
            name => format!(
                "{name}{}",
                if mime == "image/jpeg" {
                    "Image"
                } else {
                    "Video"
                }
            ),
        };
        let mut tag = Tag::new(Group::Trailer, name, Value::Bytes(body));
        tag.location = Some("Google".into());
        output.tags.push(tag);
        at = stop.saturating_add(padding);
    }
    Ok(warnings)
}

fn trailer_iptc(
    data: &[u8],
    output: &mut Metadata,
    iptc_count: &mut usize,
    warnings: &mut Vec<String>,
    unknown_tags: bool,
) {
    let first = output.tags.len();
    warnings.extend(iptc::extract(data, output, unknown_tags));
    *iptc_count += 1;
    let location: Box<str> = format!("IPTC{}", *iptc_count + 1).into();
    for tag in &mut output.tags[first..] {
        tag.location = Some(location.clone());
    }
}

fn afcp(
    data: &[u8],
    start: u64,
    output: &mut Metadata,
    iptc_count: &mut usize,
    warnings: &mut Vec<String>,
    unknown_tags: bool,
) {
    let Some(entries) = afcp_entries(data, start) else {
        warnings.push("Bad AFCP directory".into());
        return;
    };
    for (kind, value) in entries {
        match kind {
            b"IPTC" => trailer_iptc(value, output, iptc_count, warnings, unknown_tags),
            b"TEXT" => output.tags.push(Tag::new(
                Group::Afcp,
                "Text",
                String::from_utf8_lossy(value).into_owned().into(),
            )),
            b"Nail" | b"PrVw" => {
                if let Some(body) = value.get(10..)
                    && let Some(at) = body.windows(3).position(|bytes| bytes == b"\xff\xd8\xff")
                {
                    let name = if kind == b"Nail" {
                        "ThumbnailImage"
                    } else {
                        "PreviewImage"
                    };
                    output.tags.push(Tag::new(
                        Group::Afcp,
                        name,
                        Value::Bytes(body[at..].to_vec()),
                    ));
                }
            }
            _ => {}
        }
    }
}

fn foto_station(
    data: &[u8],
    output: &mut Metadata,
    iptc_count: &mut usize,
    warnings: &mut Vec<String>,
    unknown_tags: bool,
) {
    let Some(records) = foto_records(data) else {
        warnings.push("Bad FotoStation trailer".into());
        return;
    };
    // the reference reads the records from the last one back
    for (tag, record) in records {
        match tag {
            1 => trailer_iptc(record, output, iptc_count, warnings, unknown_tags),
            2 => soft_edit(record, output),
            3 => output.tags.push(Tag::new(
                Group::FotoStation,
                "ThumbnailImage",
                Value::Bytes(record.to_vec()),
            )),
            4 => output.tags.push(Tag::new(
                Group::FotoStation,
                "PreviewImage",
                Value::Bytes(record.to_vec()),
            )),
            _ => {}
        }
    }
}

fn number_tag(group: Group, name: &str, value: f64, display: Option<String>) -> Tag {
    let mut tag = Tag::new(group, name, Value::Float(value));
    tag.display = Some(display.unwrap_or_else(|| number::perl(value)));
    tag
}

fn soft_edit(record: &[u8], output: &mut Metadata) {
    for (index, word) in record.as_chunks::<4>().0.iter().enumerate() {
        let raw = f64::from(i32::from_be_bytes(*word));
        let percent = |value: f64| Some(format!("{}%", number::perl(value)));
        let (name, value, display) = match index {
            0 => ("OriginalImageWidth", raw, None),
            1 => ("OriginalImageHeight", raw, None),
            2 => ("ColorPlanes", raw, None),
            3 => ("XYResolution", raw / 1000.0, None),
            4 => (
                "Rotation",
                if raw == 0.0 { 0.0 } else { 360.0 - raw / 100.0 },
                None,
            ),
            6 => ("CropLeft", raw / 1000.0, percent(raw / 1000.0)),
            7 => ("CropTop", raw / 1000.0, percent(raw / 1000.0)),
            8 => ("CropRight", raw / 1000.0, percent(raw / 1000.0)),
            9 => ("CropBottom", raw / 1000.0, percent(raw / 1000.0)),
            11 => ("CropRotation", -raw / 100.0 + 0.0, None),
            _ => continue,
        };
        output
            .tags
            .push(number_tag(Group::FotoStation, name, value, display));
    }
}

fn photo_mechanic(data: &[u8], output: &mut Metadata) {
    let (fields, _) = iptc::fields(data);
    for field in fields.iter().filter(|field| field.record == 2) {
        let Ok(word) = <[u8; 4]>::try_from(field.data) else {
            continue;
        };
        let raw = f64::from(i32::from_be_bytes(word));
        let crop = |name| (name, raw / 655.36, Some(format!("{:.3}%", raw / 655.36)));
        let lookup = |names: &[&str]| {
            Some(
                names
                    .get(raw as usize)
                    .filter(|_| raw >= 0.0)
                    .map_or_else(|| format!("Unknown ({raw})"), |name| (*name).to_owned()),
            )
        };
        let (name, value, display) = match field.id {
            209 => crop("RawCropLeft"),
            210 => crop("RawCropTop"),
            211 => crop("RawCropRight"),
            212 => crop("RawCropBottom"),
            213 => ("ConstrainedCropWidth", raw, None),
            214 => ("ConstrainedCropHeight", raw, None),
            215 => ("FrameNum", raw, None),
            216 => ("Rotation", raw, lookup(&["0", "90", "180", "270"])),
            217 => ("CropLeft", raw, None),
            218 => ("CropTop", raw, None),
            219 => ("CropRight", raw, None),
            220 => ("CropBottom", raw, None),
            221 => ("Tagged", raw, lookup(&["No", "Yes"])),
            222 => (
                "ColorClass",
                raw,
                lookup(&[
                    "0 (None)",
                    "1 (Winner)",
                    "2 (Winner alt)",
                    "3 (Superior)",
                    "4 (Superior alt)",
                    "5 (Typical)",
                    "6 (Typical alt)",
                    "7 (Extras)",
                    "8 (Trash)",
                ]),
            ),
            223 => ("Rating", raw, None),
            236 => crop("PreviewCropLeft"),
            237 => crop("PreviewCropTop"),
            238 => crop("PreviewCropRight"),
            239 => crop("PreviewCropBottom"),
            _ => continue,
        };
        output
            .tags
            .push(number_tag(Group::PhotoMechanic, name, value, display));
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    /// A big-endian AFCP block at `start` with one `TEXT` entry.
    fn afcp(start: u32) -> Vec<u8> {
        let mut out = b"AXS!\x01\x00\x00\x01\0\0\0\0TEXT".to_vec();
        out.extend(2u32.to_be_bytes());
        out.extend((start + 24).to_be_bytes());
        out.extend(b"hi");
        out.extend(b"AXS!");
        out.extend(start.to_be_bytes());
        out.extend([0; 4]);
        out
    }

    #[test]
    fn finds_trailers_from_the_end() {
        let mut file = vec![0xff, 0xd9];
        file.extend(afcp(2));
        let mut mechanic = b"\x1c\x02\xdd\x00\x04\0\0\0\x01".to_vec();
        mechanic.extend(9u32.to_be_bytes());
        mechanic.extend(b"cbipcbbl");
        file.extend(&mechanic);
        let found = scan(&mut Cursor::new(&file), 2, file.len() as u64).unwrap();
        let kinds: Vec<_> = found.iter().map(|t| (t.kind, t.start)).collect();
        assert_eq!(kinds, [(Kind::PhotoMechanic, 40), (Kind::Afcp, 2)]);

        let mut output = Metadata::default();
        extract(
            &mut Cursor::new(&file),
            &found,
            &mut output,
            &mut 0,
            &mut 1024,
            false,
        )
        .unwrap();
        let tagged = output
            .tags
            .iter()
            .find(|tag| tag.name() == "Tagged")
            .unwrap();
        assert_eq!(tagged.display_value(), "Yes");
        assert!(output.tags.iter().any(|tag| tag.name() == "Text"));
    }

    #[test]
    fn selects_the_google_gain_map_by_directory_length() {
        let image = b"\xff\xd8\xff\xe0\0\x0a0123456789\xff\xd9";
        let mut input = Cursor::new([b"padding".as_slice(), image].concat());
        let mut metadata = Metadata::default();
        let item = Value::Struct(vec![(
            "Item".into(),
            Value::Struct(vec![
                ("Mime".into(), "image/jpeg".into()),
                ("Semantic".into(), "GainMap".into()),
                ("Length".into(), Value::Unsigned(image.len() as u64)),
            ]),
        )]);
        metadata.tags.push(Tag::new(
            Group::Xmp,
            "ContainerDirectory",
            Value::List(vec![Value::Struct(Vec::new()), item]),
        ));
        let len = input.get_ref().len() as u64;
        let warnings = google(&mut input, 0, len, &mut metadata, &mut 1024).unwrap();
        assert!(warnings.is_empty());
        let preview = metadata
            .get(&TagSelector::qualified(Group::Trailer, "GainMapImage"))
            .unwrap();
        assert_eq!(preview.binary_value().unwrap(), Some(image.as_slice()));
    }

    #[test]
    fn mie_gains_iptc_like_the_reference() {
        // the MIE trailer of the reference's ExifTool.jpg, before and after
        // -IPTC:Keywords="grown and longer"
        let head = b"~\x10\x04\xfe0MIE\0\0\0\0~\x10\x04\0Meta~\x10\x08\0Document\
            ~\x28\x09\x13Copyright\xc2\xa9 2006 Phil Harvey~\0\0\0";
        let tail = |size: u8| {
            [
                b"~\0\0\0~\0\x04\0zmie~\0\0\x06\0\0\0".as_slice(),
                &[size, 0x10, 4],
            ]
            .concat()
        };
        let before = [head.as_slice(), &tail(0x5a)].concat();
        let iptc = b"~\0\x04\x1cIPTC\x1c\x02\x19\0\x10grown and longer\x1c\x02\0\0\x02\0\x04";
        let after = [head.as_slice(), iptc, &tail(0x7e)].concat();
        assert_eq!(before.len(), 0x5a);

        let edit = Edit::Set(
            TagSelector::qualified(Group::Iptc, "Keywords"),
            "grown and longer".into(),
        );
        let mut applied = [false];
        let edited = mie_edit(&before, &[&edit], &mut applied, None, &mut Vec::new()).unwrap();
        assert_eq!(edited, after);
        assert!(applied[0]);
        assert_eq!(mie_iptc(&edited), Some(&iptc[8..]));

        let edit = Edit::Remove(TagSelector::qualified(Group::Iptc, "Keywords"));
        let removed = mie_edit(&edited, &[&edit], &mut [false], None, &mut Vec::new()).unwrap();
        assert_eq!(removed, before);
    }

    #[test]
    fn afcp_moves_its_offsets() {
        assert_eq!(
            afcp_at(&afcp(100), 100, 130, &[], &mut [], None, &mut Vec::new()).unwrap(),
            afcp(130)
        );
    }
}
