//! Trailers after the JPEG end-of-image marker, found from the end of the
//! file the way the reference's `IdentifyTrailer` does.

use std::borrow::Cow;
use std::io::{Read, Seek, SeekFrom};
use std::sync::LazyLock;

use regex::Regex;

use crate::{Edit, Error, Group, Metadata, ReadOptions, Tag, Value, iptc, number};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    /// AXS File Concatenation Protocol; its directory holds absolute offsets.
    Afcp,
    FotoStation,
    PhotoMechanic,
    Vivo,
    Samsung,
    Mie,
    /// Indexed by JSON at its end; the reference copies it, and the
    /// trailers before it, without rewriting them.
    OnePlus,
    /// Canon DPP recipe data, read with the CanonVRD tables and copied as
    /// it is on writes.
    CanonVrd,
    Opaque,
}

const VIVO_FOOTER: &[u8] = b"\xff\xff\xff\xff\x1b*9HWfu\x84\x93\xa2\xb1";

pub(in crate::formats) struct Trailer {
    kind: Kind,
    pub start: u64,
    pub end: u64,
}

impl Trailer {
    /// The group that deletes this trailer as a whole.
    fn group(&self) -> Option<Group> {
        match self.kind {
            Kind::Afcp => Some(Group::Afcp),
            Kind::FotoStation => Some(Group::FotoStation),
            Kind::PhotoMechanic => Some(Group::PhotoMechanic),
            Kind::Vivo => Some(Group::Vivo),
            _ => None,
        }
    }

    pub(in crate::formats) fn needs_rewrite(&self, edits: &TrailerEdits<'_>) -> bool {
        let soft = edits.soft;
        // the reference rewrites an MIE trailer on every write
        matches!(self.kind, Kind::Afcp | Kind::Samsung | Kind::Mie)
            || self.group().is_some_and(|group| soft.deleting(group))
            || (self.kind == Kind::FotoStation
                && (!edits.iptc.is_empty() || soft.touches(super::soft::Table::FotoStation)))
            || (self.kind == Kind::PhotoMechanic && soft.touches(super::soft::Table::PhotoMechanic))
    }

    pub(in crate::formats) fn rebuild(
        &self,
        data: &[u8],
        destination: u64,
        edits: &TrailerEdits<'_>,
        applied: &mut [bool],
        warnings: &mut Vec<String>,
    ) -> Result<Vec<u8>, Error> {
        let (meta, offset_minutes, mie, soft) = (
            edits.meta.as_ref(),
            edits.offset_minutes,
            edits.mie,
            edits.soft,
        );
        if self.group().is_some_and(|group| soft.delete(group)) {
            return Ok(Vec::new());
        }
        let edits = edits.iptc;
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
            Kind::FotoStation => foto_edit(data, edits, soft, applied, offset_minutes, warnings),
            Kind::PhotoMechanic => soft.photo_mechanic(&data[..data.len() - 12]),
            Kind::Mie => {
                super::mie::edit(data, edits, meta, mie, applied, offset_minutes, warnings)
            }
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
    has_trailer_start: bool,
) -> Result<Vec<Trailer>, Error> {
    let mut found = Vec::new();
    let mut end = end;
    // shortcut: trailers without a recognized boundary stop the scan.
    // Add their own offset handling before changing their payloads.
    while end - first >= 12 {
        let tail = read_at(input, end - 12, 12)?;
        // ExifTool needs TrailerStart for these trailers. It has that for
        // JPEG reads and TIFF writes, but not for TIFF reads.
        if !has_trailer_start
            && (tail == VIVO_FOOTER[VIVO_FOOTER.len() - 12..]
                || tail[4..8] == *b"jxrs" && tail[11] == 0)
        {
            break;
        }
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
                trailer_start(first, end, size, length)
                    .map(|(_, start)| mie_documents(input, first, start))
                    .transpose()?
                    .map(|start| (Kind::Mie, start))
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
                Some((Kind::CanonVrd, start))
            } else {
                None
            }
        } else if tail.starts_with(b"AXS!") || tail.starts_with(b"AXS*") {
            let at = afcp_start(&tail).expect("AFCP footer");
            let valid = at >= first && at < end - 12 && read_at(input, at, 4)? == tail[..4];
            let start = if valid {
                Some(at)
            } else {
                find_afcp(input, first..end - 12, &tail[..4])?
            };
            start.map(|start| (Kind::Afcp, start))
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
        } else if tail[4..8] == *b"jxrs" && tail[11] == 0 {
            let length = u64::from(u32::from_le_bytes(tail[8..12].try_into().expect("4 bytes")));
            if length > 8 && length < end - first {
                let json = read_at(input, end - length, (length - 8) as usize)?;
                // the trailer runs from the farthest block to the end
                one_plus_index(&json)
                    .and_then(|index| index.iter().map(|(offset, ..)| *offset).max())
                    .and_then(|farthest| farthest.checked_add(length))
                    .filter(|size| *size <= end - first)
                    .map(|size| (Kind::OnePlus, end - size))
            } else {
                None
            }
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

/// The trailers a write may rewrite.
// alignment: ExifTool copies OnePlus and earlier trailers verbatim and fails
// when another trailer follows OnePlus, even though prasasti-gambar could preserve
// OnePlus and rewrite surrounding trailers.
pub(in crate::formats) fn for_writing(mut found: Vec<Trailer>) -> (Vec<Trailer>, bool) {
    let mut blocked_oneplus = false;
    if let Some(at) = found
        .iter()
        .position(|trailer| trailer.kind == Kind::OnePlus)
    {
        blocked_oneplus = at > 0;
        found.truncate(at);
    }
    (found, blocked_oneplus)
}

/// The (offset, name, length) entries of a OnePlus JSON index, offsets
/// counted back from the start of the index. The index is an array of flat
/// objects, so their members are matched rather than parsed.
fn one_plus_index(json: &[u8]) -> Option<Vec<(u64, String, u64)>> {
    static OBJECT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\{[^{}]*\}").expect("object pattern"));
    static MEMBER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#""(\w+)"\s*:\s*(?:"((?:[^"\\]|\\.)*)"|(\d+))"#).expect("member pattern")
    });
    let text = std::str::from_utf8(json).ok()?.trim_end_matches('\0');
    if !text.trim_start().starts_with('[') {
        return None;
    }
    Some(
        OBJECT
            .find_iter(text)
            .map(|object| {
                let (mut offset, mut name, mut length) = (0, String::new(), 0);
                for member in MEMBER.captures_iter(object.as_str()) {
                    let number = || member.get(3).and_then(|n| n.as_str().parse().ok());
                    match &member[1] {
                        "offset" => offset = number().unwrap_or(0),
                        "length" => length = number().unwrap_or(0),
                        "name" => name = member.get(2).map_or("", |n| n.as_str()).to_owned(),
                        _ => {}
                    }
                }
                (offset, name, length)
            })
            .collect(),
    )
}

fn one_plus(data: &[u8], output: &mut Metadata, unknown_tags: bool) {
    let mut tag = |name, value| {
        let mut tag = Tag::new(Group::Trailer, name, value);
        tag.location = Some("OnePlus".into());
        output.tags.push(tag);
    };
    let Some(length) = data
        .get(data.len().saturating_sub(4)..)
        .map(|bytes| u32::from_le_bytes(bytes.try_into().expect("4 bytes")) as usize)
    else {
        return;
    };
    let Some(json_start) = data.len().checked_sub(length) else {
        return;
    };
    let json = &data[json_start..data.len() - 8];
    let text = String::from_utf8_lossy(json)
        .trim_end_matches('\0')
        .to_owned();
    tag("JSONInfo", Value::Text(text));
    for (offset, name, size) in one_plus_index(json).unwrap_or_default() {
        let block = usize::try_from(offset)
            .ok()
            .and_then(|offset| json_start.checked_sub(offset))
            .and_then(|at| data.get(at..at + usize::try_from(size).ok()?));
        let Some(block) = block.filter(|_| offset > 0 && size > 0) else {
            continue;
        };
        match name.as_str() {
            "watermark.device" => {
                // unpack("H10Z*"): five bytes in hex, then a C string
                let (head, rest) = block.split_at(block.len().min(5));
                let hex: String = head.iter().map(|b| format!("{b:02x}")).collect();
                let end = rest.iter().position(|b| *b == 0).unwrap_or(rest.len());
                let device = String::from_utf8_lossy(&rest[..end]);
                tag("Device", Value::Text(format!("0x{hex} {device}")));
            }
            "private.emptyspace" if unknown_tags => {
                let value = match <[u8; 4]>::try_from(block) {
                    Ok(bytes) => Value::Unsigned(u64::from(u32::from_be_bytes(bytes))),
                    Err(_) => Value::Bytes(block.to_vec()),
                };
                tag("OnePlusTrailerLen", value);
            }
            _ => {}
        }
    }
}

/// Where the MIE documents before the last one start: the reference walks
/// back over each document's terminator, which holds its size.
fn mie_documents(input: &mut (impl Read + Seek), first: u64, mut start: u64) -> Result<u64, Error> {
    while start - first >= 10 {
        let tail = read_at(input, start - 10, 10)?;
        let big = match tail[8] {
            0x10 => true,
            0x18 => false,
            _ => break,
        };
        let number = |bytes: &[u8]| {
            let fold = |sum: u64, byte: &u8| sum << 8 | u64::from(*byte);
            if big {
                bytes.iter().fold(0, fold)
            } else {
                bytes.iter().rev().fold(0, fold)
            }
        };
        let size = match tail[9] {
            4 if tail.starts_with(b"~\0\0\x06") => number(&tail[4..8]),
            8 => number(&tail[..8]),
            _ => break,
        };
        // sizes count from the start of the file
        if size < 12 || size > start {
            break;
        }
        if tail[9] == 8 && (size < 14 || read_at(input, start - 14, 4)? != b"~\0\0\x0a") {
            break;
        }
        if start - size < first {
            break;
        }
        start -= size;
    }
    Ok(start)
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
    if let Some(at) = info.qdio
        && let Some(audio) = info.entries.iter().find(|entry| entry.id == 0x0100)
    {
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

fn samsung_tags(data: &[u8], output: &mut Metadata, unknown_tags: bool) {
    let Some(info) = samsung(data) else {
        return;
    };
    for entry in info.entries {
        let (name, label, value): (String, String, Value) = match entry.id {
            1 => (
                if entry.name == b"DualShot_2" {
                    "EmbeddedImage2"
                } else {
                    "EmbeddedImage"
                }
                .into(),
                "EmbeddedImageName".into(),
                Value::Bytes(entry.data.to_vec()),
            ),
            0x0100 => (
                "EmbeddedAudioFile".into(),
                "EmbeddedAudioFileName".into(),
                Value::Bytes(entry.data.to_vec()),
            ),
            0x0201 => (
                "SurroundShotVideo".into(),
                "SurroundShotVideoName".into(),
                Value::Bytes(entry.data.to_vec()),
            ),
            0x0a20 => (
                "DualCameraImage".into(),
                "DualCameraImageName".into(),
                Value::Bytes(entry.data.to_vec()),
            ),
            0x0a30 if entry.data.len() == 12 => {
                let offset = u32::from_be_bytes(entry.data[4..8].try_into().expect("4 bytes"));
                let size = u32::from_be_bytes(entry.data[8..12].try_into().expect("4 bytes"));
                (
                    "EmbeddedVideoOffsetSize".into(),
                    "EmbeddedVideoType".into(),
                    format!("{offset} {size}").into(),
                )
            }
            0x0a30 => (
                "EmbeddedVideoFile".into(),
                "EmbeddedVideoType".into(),
                Value::Bytes(entry.data.to_vec()),
            ),
            0x0a31 => (
                "SamsungMotionPhotoVersion".into(),
                "SamsungMotionPhotoVersionName".into(),
                String::from_utf8_lossy(entry.data).into_owned().into(),
            ),
            0x0a33 => (
                "MotionPhotoAutoPlayVideo".into(),
                "MotionPhotoAutoPlayVideoName".into(),
                Value::Bytes(entry.data.to_vec()),
            ),
            _ if unknown_tags => (
                format!("SamsungTrailer_0x{:04x}", entry.id),
                format!("SamsungTrailer_0x{:04x}Name", entry.id),
                Value::Bytes(entry.data.to_vec()),
            ),
            _ => continue,
        };
        if !matches!(entry.id, 0x0a31 | 0x0a33) {
            output.tags.push(Tag::new(
                Group::Samsung,
                label,
                String::from_utf8_lossy(entry.name).into_owned().into(),
            ));
        }
        output.tags.push(Tag::new(Group::Samsung, name, value));
    }
}

type IptcEdit<'a> = &'a Edit;

/// What a write changes in trailers: their IPTC, with its time offset, and
/// the blocks of an MIE trailer's `Meta` group.
pub(in crate::formats) struct TrailerEdits<'a> {
    pub iptc: &'a [IptcEdit<'a>],
    pub offset_minutes: Option<i16>,
    pub meta: Option<super::mie::MetaEdits<'a>>,
    pub mie: &'a super::mie::Plan,
    pub soft: &'a super::soft::Plan,
}
type AfcpEntry<'a> = (&'a [u8], &'a [u8]);

pub(in crate::formats) fn afcp_start(footer: &[u8]) -> Option<u64> {
    let offset = footer.get(4..8)?.try_into().ok()?;
    Some(u64::from(if *footer.get(3)? == b'!' {
        u32::from_be_bytes(offset)
    } else {
        u32::from_le_bytes(offset)
    }))
}

fn find_afcp(
    input: &mut (impl Read + Seek),
    range: std::ops::Range<u64>,
    header: &[u8],
) -> Result<Option<u64>, Error> {
    input.seek(SeekFrom::Start(range.start))?;
    let mut chunk = [0; 8192];
    let mut start = range.start;
    let mut carried = 0;
    while start + carried < range.end {
        let count = (range.end - start).min(chunk.len() as u64) as usize;
        input.read_exact(&mut chunk[carried as usize..count])?;
        if let Some(at) = chunk[..count].windows(4).position(|word| word == header) {
            let at = start + at as u64;
            return Ok((range.end - at >= 12).then_some(at));
        }
        let keep = count.min(3);
        chunk.copy_within(count - keep..count, 0);
        start += (count - keep) as u64;
        carried = keep as u64;
    }
    Ok(None)
}

fn afcp_entries<'a>(
    data: &'a [u8],
    start: u64,
    warnings: &mut Vec<String>,
) -> Option<Vec<AfcpEntry<'a>>> {
    let stored_start = afcp_start(data.last_chunk::<12>()?)?;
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
    let entries = (0..usize::from(count))
        .map(|index| {
            let entry = 12 + 12 * index;
            let size = get32(entry + 4)? as usize;
            let offset =
                usize::try_from(u64::from(get32(entry + 8)?).checked_sub(stored_start)?).ok()?;
            let body = data.get(offset..offset.checked_add(size)?)?;
            Some((data.get(entry..entry + 4)?, body))
        })
        .collect::<Option<_>>()?;
    if start != stored_start {
        let shift = i128::from(start) - i128::from(stored_start);
        warnings.push(format!("[minor] Adjusted AFCP offsets by {shift}"));
    }
    Some(entries)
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
    let entries = afcp_entries(data, start, warnings).ok_or_else(invalid)?;
    let mut records = Vec::new();
    for (id, body) in entries {
        let replacement = if id == b"IPTC" {
            // alignment: AFCP.pm keeps a 0-byte IPTC directory entry when all
            // IPTC datasets are removed rather than dropping the entry.
            edit_iptc(body, edits, applied, offset_minutes, warnings)?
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
    soft: &super::soft::Plan,
    applied: &mut [bool],
    offset_minutes: Option<i16>,
    warnings: &mut Vec<String>,
) -> Result<Vec<u8>, Error> {
    let records =
        foto_records(data).ok_or(Error::UnsafeRewrite("a malformed FotoStation trailer"))?;
    let mut out = Vec::new();
    for (id, body) in records.into_iter().rev() {
        let body = match id {
            // alignment: FotoStation.pm writes an empty 10-byte record 1 when
            // all IPTC datasets are removed rather than dropping the record.
            1 => edit_iptc(body, edits, applied, offset_minutes, warnings)?,
            2 => Cow::Owned(soft.soft_edit(body)),
            3 | 4 => soft.image(id).map_or(Cow::Borrowed(body), Cow::Owned),
            _ => Cow::Borrowed(body),
        };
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
    options: &ReadOptions,
) -> Result<Vec<String>, Error> {
    let unknown_tags = options.unknown_tags;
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
            Kind::OnePlus => one_plus(&data, output, unknown_tags),
            Kind::Samsung => samsung_tags(&data, output, unknown_tags),
            Kind::CanonVrd => {
                crate::makernotes::canonvrd::record(&data, trailer.start, unknown_tags, output);
            }
            Kind::Mie => {
                let mut iptc = |data: &[u8], output: &mut Metadata, found: &mut Vec<String>| {
                    trailer_iptc(data, output, iptc_count, found, unknown_tags);
                };
                let mut reader =
                    crate::formats::mie::Reader::new(output, options, budget, &mut iptc);
                reader.trailer(&data);
                for (message, location) in reader.warnings {
                    match location {
                        Some(location) => output.diagnostics.push(crate::Diagnostic {
                            offset: trailer.start,
                            message,
                            location: Some(location),
                        }),
                        None => warnings.push(message),
                    }
                }
            }
            Kind::Opaque => unreachable!("opaque trailer already skipped"),
        }
    }
    Ok(warnings)
}

fn vivo(data: &[u8], output: &mut Metadata) {
    let mut tag = |name, value| {
        output.tags.push(Tag::new(Group::Vivo, name, value));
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
/// Like the reference, it reads the directory as flattened lists: lengths
/// align with the end of the item list, everything else by index.
pub(super) fn google(
    input: &mut (impl Read + Seek),
    first: u64,
    end: u64,
    output: &mut Metadata,
    budget: &mut u64,
) -> Result<Vec<String>, Error> {
    let Some(Directory {
        tags,
        mimes,
        mut lengths,
        padding,
    }) = directory(output)
    else {
        return Ok(Vec::new());
    };
    while lengths.len() < mimes.len() {
        lengths.insert(0, 0);
    }
    let mut warnings = Vec::new();
    let mut pos = 0;
    let mut index = 1;
    while index < mimes.len() {
        let i = index;
        index += 1;
        let more = end - first - pos;
        if more < 16 {
            index = i;
            break;
        }
        let (Some(semantic), Some(&size)) = (tags.get(i), lengths.get(i)) else {
            continue;
        };
        if size == 0 {
            continue;
        }
        if size > more {
            index = i;
            break;
        }
        let mime = mimes[i].as_str();
        let magic: fn(&[u8]) -> bool = match mime {
            "image/jpeg" => |data| matches!(data, [0xff, 0xd8, 0xff, 0xdb | 0xe0 | 0xe1, ..]),
            "video/mp4" => {
                |data| matches!(data, [0, 0, 0, _, b'f', b't', b'y', b'p', rest @ ..] if rest.starts_with(b"mp42") || rest.starts_with(b"isom"))
            }
            _ => {
                warnings.push(format!("Google trailer {semantic} {mime} not handled"));
                continue;
            }
        };
        let mut prefix = [0; 16];
        input.seek(SeekFrom::Start(first + pos))?;
        input.read_exact(&mut prefix)?;
        if !magic(&prefix) {
            // only the first payload may sit after unknown data
            if pos != 0 || more > *budget {
                index = i;
                break;
            }
            let bytes = crate::formats::blocks::bytes(input, first..end, budget)?;
            let Some(offset) = (0..bytes.len()).find(|&at| magic(&bytes[at..])) else {
                index = i;
                break;
            };
            pos = offset as u64;
            if size > end - first - pos {
                index = i;
                break;
            }
        }
        let at = first + pos;
        let body = crate::formats::blocks::bytes(input, at..at + size, budget)?;
        let name = match semantic.as_str() {
            "MotionPhoto" => "MotionPhotoVideo".to_owned(),
            "GainMap" => "GainMapImage".to_owned(),
            "Depth" | "android/depthmap" => "DepthMapImage".to_owned(),
            "Confidence" | "android/confidencemap" => "ConfidenceMapImage".to_owned(),
            other => {
                let kind = if mime == "image/jpeg" {
                    "Image"
                } else {
                    "Video"
                };
                format!("{}{kind}", tag_name(other))
            }
        };
        let mut tag = Tag::new(Group::Trailer, name, Value::Bytes(body));
        tag.location = Some("Google".into());
        output.tags.push(tag);
        pos += size
            + padding
                .as_ref()
                .and_then(|pad| pad.get(i))
                .copied()
                .unwrap_or(0);
    }
    if let (Some(semantic), Some(mime)) = (tags.get(index), mimes.get(index)) {
        warnings.push(format!(
            "[minor] Error reading {semantic} {mime} from trailer"
        ));
    }
    Ok(warnings)
}

/// The flattened item lists of a Google container directory.
struct Directory {
    tags: Vec<String>,
    mimes: Vec<String>,
    lengths: Vec<u64>,
    /// Only the photo container form pads its items.
    padding: Option<Vec<u64>>,
}

fn directory(output: &Metadata) -> Option<Directory> {
    fn field<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
        let Value::Struct(fields) = value else {
            return None;
        };
        fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
    }
    fn text(value: &Value) -> Option<String> {
        match value {
            Value::Text(text) => Some(text.to_string()),
            _ => None,
        }
    }
    fn number(value: &Value) -> Option<u64> {
        value.as_u64().or_else(|| text(value)?.parse().ok())
    }
    let list = |location: &str, name: &str| {
        output
            .tags
            .iter()
            .rev()
            .find(|tag| {
                tag.group() == Group::Xmp && tag.location() == location && tag.name() == name
            })
            .map(Tag::value)
    };
    let items = |entries: &[Value], key: &str| -> Vec<Value> {
        entries
            .iter()
            .filter_map(|entry| field(field(entry, "Item").unwrap_or(entry), key).cloned())
            .collect()
    };
    let strings = |values: Vec<Value>| values.iter().filter_map(text).collect::<Vec<_>>();
    let numbers = |values: Vec<Value>| values.iter().filter_map(number).collect::<Vec<_>>();
    // a single value is not a list, so the reference needs two items
    if let Some(Value::List(entries)) = list("XMP-GContainer", "ContainerDirectory") {
        let tags = strings(items(entries, "Semantic"));
        let mimes = strings(items(entries, "Mime"));
        if tags.len() > 1 && mimes.len() > 1 {
            return Some(Directory {
                tags,
                mimes,
                lengths: numbers(items(entries, "Length")),
                padding: Some(numbers(items(entries, "Padding"))),
            });
        }
    }
    let container = list("XMP-Device", "Container")?;
    let Some(Value::List(entries)) = field(container, "Directory") else {
        return None;
    };
    let tags = strings(items(entries, "DataURI"));
    let mimes = strings(items(entries, "Mime"));
    (tags.len() > 1 && mimes.len() > 1).then(|| Directory {
        tags,
        mimes,
        lengths: numbers(items(entries, "Length")),
        padding: None,
    })
}

/// The reference's `MakeTagName`.
fn tag_name(raw: &str) -> String {
    let mut name: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .collect();
    if let Some(first) = name.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    if name.len() < 2 || name.starts_with(|c: char| c == '-' || c.is_ascii_digit()) {
        name.insert_str(0, "Tag");
    }
    name
}

fn trailer_iptc(
    data: &[u8],
    output: &mut Metadata,
    iptc_count: &mut usize,
    warnings: &mut Vec<String>,
    unknown_tags: bool,
) {
    warnings.extend(iptc::extract_numbered(
        data,
        output,
        iptc_count,
        unknown_tags,
    ));
}

fn afcp(
    data: &[u8],
    start: u64,
    output: &mut Metadata,
    iptc_count: &mut usize,
    warnings: &mut Vec<String>,
    unknown_tags: bool,
) {
    let Some(entries) = afcp_entries(data, start, warnings) else {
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
    fn reads_a_canon_vrd_trailer() {
        // an empty VRD record: the header, no blocks, the footer
        let mut record = b"CANON OPTIONAL DATA\0\0\x01\0\0\0\0\0\0".to_vec();
        record.extend(b"CANON OPTIONAL DATA\0");
        record.extend([0; 42]);
        record.extend([0xff, 0xd9]);
        let mut file = vec![0xff, 0xd9];
        file.extend(&record);
        let found = scan(&mut Cursor::new(&file), 2, file.len() as u64, true).unwrap();
        let kinds: Vec<_> = found.iter().map(|t| (t.kind, t.start)).collect();
        assert_eq!(kinds, [(Kind::CanonVrd, 2)]);
        // no group deletes it on writes, so it is copied unchanged
        assert_eq!(found[0].group(), None);
    }

    #[test]
    fn finds_trailers_from_the_end() {
        let mut file = vec![0xff, 0xd9];
        file.extend(afcp(2));
        let mut mechanic = b"\x1c\x02\xdd\x00\x04\0\0\0\x01".to_vec();
        mechanic.extend(9u32.to_be_bytes());
        mechanic.extend(b"cbipcbbl");
        file.extend(&mechanic);
        let found = scan(&mut Cursor::new(&file), 2, file.len() as u64, true).unwrap();
        let kinds: Vec<_> = found.iter().map(|t| (t.kind, t.start)).collect();
        assert_eq!(kinds, [(Kind::PhotoMechanic, 40), (Kind::Afcp, 2)]);

        let mut output = Metadata::default();
        extract(
            &mut Cursor::new(&file),
            &found,
            &mut output,
            &mut 0,
            &mut 1024,
            &crate::ReadOptions::default(),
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
    fn afcp_moves_its_offsets() {
        assert_eq!(
            afcp_at(&afcp(100), 100, 130, &[], &mut [], None, &mut Vec::new()).unwrap(),
            afcp(130)
        );
    }
}
