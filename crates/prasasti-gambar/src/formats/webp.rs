//! WebP RIFF chunks. Pixel chunks are skipped on reads and copied on writes.

use std::borrow::Cow;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::ops::Range;

use super::blocks::{self, Family};
use crate::{
    Diagnostic, Edit, Error, Group, Metadata, ReadOptions, Tag, Value, WriteOptions, WriteReport,
    exif,
};

struct Chunk {
    id: [u8; 4],
    data: Range<u64>,
}

impl Chunk {
    fn span(&self) -> Range<u64> {
        self.data.start - 8..self.data.end + (self.data.end - self.data.start) % 2
    }

    fn family(&self) -> Option<Family> {
        match &self.id {
            b"EXIF" => Some(Family::Exif),
            b"ICCP" => Some(Family::Icc),
            b"XMP " | b"XMP\0" => Some(Family::Xmp),
            _ => None,
        }
    }
}

pub(crate) fn detect(head: &[u8]) -> bool {
    head.starts_with(b"RIFF") && head.get(8..12) == Some(b"WEBP")
}

fn le32(data: &[u8]) -> u32 {
    u32::from_le_bytes(data[..4].try_into().expect("four bytes"))
}

fn le16(data: &[u8]) -> u16 {
    u16::from_le_bytes(data[..2].try_into().expect("two bytes"))
}

fn scan(input: &mut (impl Read + Seek)) -> Result<(Vec<Chunk>, u64), Error> {
    let len = input.seek(SeekFrom::End(0))?;
    input.rewind()?;
    let mut header = [0; 12];
    input.read_exact(&mut header)?;
    let end = 8 + u64::from(le32(&header[4..]));
    if end < 12 || end > len {
        return Err(Error::InvalidContainer("invalid WebP RIFF size"));
    }
    let mut chunks = Vec::new();
    let mut at = 12;
    while at < end {
        if end - at < 8 {
            return Err(Error::InvalidContainer("truncated WebP chunk header"));
        }
        input.seek(SeekFrom::Start(at))?;
        let mut header = [0; 8];
        input.read_exact(&mut header)?;
        let size = u64::from(le32(&header[4..]));
        let data = at + 8..at + 8 + size;
        let chunk = Chunk {
            id: header[..4].try_into().expect("chunk ID"),
            data,
        };
        at = chunk.span().end;
        if at > end {
            return Err(Error::InvalidContainer("truncated WebP chunk"));
        }
        chunks.push(chunk);
    }
    Ok((chunks, len))
}

fn prefix(
    input: &mut (impl Read + Seek),
    chunk: &Chunk,
    mut length: u64,
) -> Result<Vec<u8>, Error> {
    blocks::bytes(
        input,
        chunk.data.start..chunk.data.end.min(chunk.data.start + length),
        &mut length,
    )
}

fn dimensions(id: &[u8; 4], data: &[u8]) -> Option<(u32, u32)> {
    match id {
        b"VP8X" if data.len() >= 10 => Some((
            (le32(&data[4..]) & 0xffffff) + 1,
            (le32(&data[6..]) >> 8) + 1,
        )),
        b"VP8L" if data.len() >= 5 && data[0] == 0x2f => {
            let bits = le32(&data[1..]);
            Some(((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1))
        }
        b"VP8 " if data.len() >= 10 && data[3..6] == [0x9d, 1, 0x2a] => Some((
            u32::from(le16(&data[6..]) & 0x3fff),
            u32::from(le16(&data[8..]) & 0x3fff),
        )),
        _ => None,
    }
}

pub(crate) fn read(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
) -> Result<Metadata, Error> {
    let (chunks, _) = scan(input)?;
    let extended = chunks.iter().any(|chunk| &chunk.id == b"VP8X");
    let lossless = chunks.iter().any(|chunk| &chunk.id == b"VP8L");
    let kind = match (extended, lossless) {
        (true, true) => "Extended WEBP (lossless)",
        (true, false) => "Extended WEBP",
        (false, true) => "WEBP (lossless)",
        (false, false) => "WEBP",
    };
    let mut output = blocks::file(kind, "WEBP", "image/webp");
    let mut budget = options.max_metadata_bytes;
    let mut animation = None;
    let mut documents = 0;
    for chunk in &chunks {
        if &chunk.id == b"SEAL" {
            let data = blocks::bytes(input, chunk.data.clone(), &mut budget)?;
            crate::xmp::extract_seal(&data, &mut output);
            continue;
        }
        if &chunk.id == b"C2PA" {
            let data = blocks::bytes(input, chunk.data.clone(), &mut budget)?;
            super::jumbf::extract_block(
                data,
                chunk.data.start,
                &mut documents,
                &mut output,
                options,
            );
            continue;
        }
        if let Some(family) = chunk.family() {
            let data = blocks::bytes(input, chunk.data.clone(), &mut budget)?;
            let mut at = chunk.data.start;
            let mut data = data.as_slice();
            let warning = if family == Family::Exif && data.starts_with(b"Exif\0\0") {
                data = &data[6..];
                at += 6;
                Some("Improper EXIF header")
            } else if &chunk.id == b"XMP\0" {
                Some("Incorrect XMP tag ID")
            } else {
                None
            };
            if let Some(warning) = warning {
                output.diagnostics.push(Diagnostic {
                    location: None,
                    offset: chunk.data.start,
                    message: warning.into(),
                });
            }
            family.extract(data, at, &mut output, options);
            continue;
        }
        let mut tag = |name, value: u32, display: Option<String>, priority: i16| {
            let mut tag = Tag::new(Group::Riff, name, Value::Unsigned(u64::from(value)));
            tag.display = display;
            tag.priority = priority;
            output.tags.push(tag);
        };
        match &chunk.id {
            b"VP8X" | b"VP8 " | b"VP8L" => {
                let data = prefix(input, chunk, 10)?;
                if let Some((width, height)) = dimensions(&chunk.id, &data) {
                    if &chunk.id == b"VP8X" {
                        let flags = le32(&data);
                        let labels = ["Animation", "XMP", "EXIF", "Alpha", "ICC Profile"];
                        let display = labels
                            .into_iter()
                            .enumerate()
                            .filter_map(|(index, label)| {
                                (flags & (2 << index) != 0).then_some(label)
                            })
                            .collect::<Vec<_>>()
                            .join(", ");
                        tag(
                            "WebP_Flags",
                            flags,
                            Some(if display.is_empty() {
                                "(none)".into()
                            } else {
                                display
                            }),
                            1,
                        );
                    } else if &chunk.id == b"VP8 " {
                        let versions = [
                            "0 (bicubic reconstruction, normal loop)",
                            "1 (bilinear reconstruction, simple loop)",
                            "2 (bilinear reconstruction, no loop)",
                            "3 (no reconstruction, no loop)",
                        ];
                        let version = (data[0] >> 1) & 7;
                        tag(
                            "VP8Version",
                            u32::from(version),
                            versions.get(usize::from(version)).map(|s| (*s).into()),
                            1,
                        );
                    }
                    // RIFF::VP8 and RIFF::VP8L give ImageWidth/Height Priority => 0 so VP8X wins.
                    let dim_priority = i16::from(&chunk.id == b"VP8X");
                    tag("ImageWidth", width, None, dim_priority);
                    let lossy = &chunk.id == b"VP8 ";
                    if lossy {
                        tag(
                            "HorizontalScale",
                            u32::from(le16(&data[6..]) >> 14),
                            None,
                            1,
                        );
                    }
                    tag("ImageHeight", height, None, dim_priority);
                    if lossy {
                        tag("VerticalScale", u32::from(le16(&data[8..]) >> 14), None, 1);
                    } else if &chunk.id == b"VP8L" {
                        let alpha = u32::from((data[4] >> 4) & 1);
                        tag(
                            "AlphaIsUsed",
                            alpha,
                            Some(if alpha == 0 { "No" } else { "Yes" }.into()),
                            1,
                        );
                    }
                }
            }
            b"ANIM" => {
                let data = prefix(input, chunk, 6)?;
                if let [blue, green, red, alpha, low, high] = data.as_slice() {
                    let colors = [*blue, *green, *red, *alpha]
                        .map(|color| Value::Unsigned(u64::from(color)));
                    output.tags.push(Tag::new(
                        Group::Riff,
                        "BackgroundColor",
                        Value::List(colors.to_vec()),
                    ));
                    let count = u32::from(u16::from_le_bytes([*low, *high]));
                    let mut loop_tag = Tag::new(Group::Riff, "AnimationLoopCount", count.into());
                    if count == 0 {
                        loop_tag.display = Some("inf".into());
                    }
                    output.tags.push(loop_tag);
                }
            }
            b"ANMF" => {
                let data = prefix(input, chunk, 16)?;
                if data.len() == 16 {
                    let (_, duration) = animation.get_or_insert((output.tags.len(), 0u64));
                    *duration += u64::from(le32(&data[12..]) & 0xfff);
                }
            }
            b"ALPH" => {
                if let Some(&bits) = prefix(input, chunk, 1)?.first() {
                    for (name, value, labels) in [
                        (
                            "AlphaPreprocessing",
                            (bits >> 4) & 3,
                            &["none", "Level Reduction"][..],
                        ),
                        (
                            "AlphaFiltering",
                            bits & 3,
                            &["none", "Horizontal", "Vertical", "Gradient"],
                        ),
                        ("AlphaCompression", bits & 3, &["none", "Lossless"]),
                    ] {
                        tag(
                            name,
                            u32::from(value),
                            labels.get(usize::from(value)).map(|s| (*s).into()),
                            1,
                        );
                    }
                }
            }
            _ => {}
        }
    }
    if let Some((at, millis)) = animation {
        let seconds = millis as f64 / 1000.0;
        let mut duration = Tag::new(Group::Riff, "Duration", Value::Float(seconds));
        duration.display = Some(if millis == 0 {
            "0 s".into()
        } else if millis < 30_000 {
            format!("{seconds:.2} s")
        } else {
            let rounded = (millis + 500) / 1000;
            let hours = rounded / 3600;
            let mins = rounded % 3600 / 60;
            let secs = rounded % 60;
            if hours > 24 {
                format!("{} days {}:{mins:02}:{secs:02}", hours / 24, hours % 24)
            } else {
                format!("{hours}:{mins:02}:{secs:02}")
            }
        });
        output.tags.insert(at, duration);
    }
    exif::composites(&mut output);
    Ok(output)
}

enum Piece<'a> {
    Copy(Range<u64>),
    Chunk([u8; 4], Cow<'a, [u8]>),
}

impl Piece<'_> {
    fn len(&self) -> u64 {
        match self {
            Self::Copy(range) => range.end - range.start,
            Self::Chunk(_, bytes) => 8 + (bytes.len() + bytes.len() % 2) as u64,
        }
    }

    fn write(&self, input: &mut (impl Read + Seek), output: &mut impl Write) -> Result<(), Error> {
        match self {
            Self::Copy(range) => {
                input.seek(SeekFrom::Start(range.start))?;
                if io::copy(&mut input.take(range.end - range.start), output)? != self.len() {
                    return Err(Error::InvalidContainer("truncated WebP input"));
                }
            }
            Self::Chunk(id, data) => {
                output.write_all(id)?;
                output.write_all(&(data.len() as u32).to_le_bytes())?;
                output.write_all(data)?;
                if data.len() % 2 != 0 {
                    output.write_all(&[0])?;
                }
            }
        }
        Ok(())
    }
}

pub(crate) fn rewrite(
    input: &mut (impl Read + Seek),
    output: &mut impl Write,
    edits: &[Edit],
    options: &WriteOptions,
) -> Result<WriteReport, Error> {
    let (chunks, len) = scan(input)?;
    let mut budget = ReadOptions::default().max_metadata_bytes;
    let families = [Family::Exif, Family::Icc, Family::Xmp];
    let slot = |family| {
        families
            .iter()
            .position(|&entry| entry == family)
            .expect("WebP metadata family")
    };
    let matching = chunks
        .iter()
        .enumerate()
        .filter_map(|(index, chunk)| chunk.family().map(|family| (index, family)));
    let mut counts = [0; 3];
    let mut last = [None; 3];
    for (index, family) in matching.clone() {
        counts[slot(family)] += 1;
        last[slot(family)] = Some(index);
    }
    let mut exif_prefix = false;
    let mut initial_warnings = Vec::new();
    let clears_exif = edits
        .iter()
        .any(|edit| matches!(edit, Edit::ClearExif) || edit.is_clear_all());
    let clears_icc = edits
        .iter()
        .rev()
        .find(|edit| Family::Icc.writes(edit))
        .is_some_and(|edit| {
            matches!(edit, Edit::Remove(_))
                || (edit.is_clear_all() && !edit.keeps_block(crate::KeepBlock::Icc))
        });
    let clear_jumbf = edits.iter().any(|edit| {
        super::jumbf::removes_all(edit)
            || (edit.is_clear_all() && !edit.keeps_block(crate::KeepBlock::Jumbf))
    });
    let remove_jumbf = clear_jumbf && chunks.iter().any(|chunk| &chunk.id == b"C2PA");
    let remove_seal = chunks.iter().any(|chunk| &chunk.id == b"SEAL")
        && edits
            .iter()
            .any(|edit| edit.is_clear_all() || edit.removes_seal());
    let has_pure_jumbf = edits.iter().any(super::jumbf::removes_all);
    let shared;
    let family_edits = if has_pure_jumbf {
        shared = edits
            .iter()
            .filter(|edit| !super::jumbf::removes_all(edit))
            .cloned()
            .collect::<Vec<_>>();
        &shared
    } else {
        edits
    };
    let (mut changes, mut report) = blocks::rewrite_repeated(
        family_edits,
        &families,
        options,
        true,
        crate::xmp::Carrier::Embedded,
        matching,
        |index, family| {
            let chunk = &chunks[index];
            if counts[slot(family)] > 1
                && last[slot(family)] == Some(index)
                && !(family == Family::Icc && clears_icc)
            {
                let name = String::from_utf8_lossy(&chunk.id);
                initial_warnings.push(format!("Duplicate '{name}' chunk"));
            }
            let mut data = blocks::bytes(input, chunk.data.clone(), &mut budget)?;
            if family == Family::Exif {
                let prefixed = data.starts_with(b"Exif\0\0");
                if last[slot(family)] == Some(index) {
                    exif_prefix = prefixed && (counts[slot(family)] < 2 || !clears_exif);
                }
                if prefixed {
                    let warning = "[minor] Improper EXIF header";
                    if counts[slot(family)] > 1
                        && !clears_exif
                        && !initial_warnings.iter().any(|message| message == warning)
                    {
                        initial_warnings.push(warning.into());
                    }
                    data.drain(..6);
                }
            }
            Ok(data)
        },
    )?;
    report.warnings.splice(..0, initial_warnings);
    // ExifTool's second pass uses the last edited block for all its occurrences.
    changes.retain(|(family, index, _)| *index == last[slot(*family)]);
    let mut family_outcomes = std::mem::take(&mut report.outcomes).into_iter();
    report.outcomes = edits
        .iter()
        .map(|edit| {
            if super::jumbf::removes_all(edit) {
                if remove_jumbf {
                    crate::EditOutcome::Applied
                } else {
                    crate::EditOutcome::Absent
                }
            } else if edit.is_clear_all() {
                let outcome = family_outcomes.next().expect("one outcome per family edit");
                if (remove_jumbf && !edit.keeps_block(crate::KeepBlock::Jumbf))
                    || remove_seal
                    || outcome == crate::EditOutcome::Applied
                {
                    crate::EditOutcome::Applied
                } else {
                    crate::EditOutcome::Absent
                }
            } else {
                let outcome = family_outcomes.next().expect("one outcome per family edit");
                if changes.iter().any(|(family, ..)| family.writes(edit)) {
                    outcome
                } else if remove_seal && edit.removes_seal() {
                    crate::EditOutcome::Applied
                } else {
                    crate::EditOutcome::Absent
                }
            }
        })
        .collect();
    if !report.changed() {
        Piece::Copy(0..len).write(input, output)?;
        return Ok(report);
    }
    let take = |changes: &mut Vec<blocks::ChunkChange>, family| {
        let index = changes.iter().position(|(kind, ..)| *kind == family)?;
        Some(changes.remove(index).2)
    };
    let mut new_exif = take(&mut changes, Family::Exif);
    if exif_prefix
        && let Some(data) = &mut new_exif
        && !data.is_empty()
    {
        data.splice(..0, *b"Exif\0\0");
    }
    let new_xmp = take(&mut changes, Family::Xmp);
    let new_icc = take(&mut changes, Family::Icc);
    let has = |family, new: &Option<Vec<u8>>| {
        new.as_ref().map_or_else(
            || chunks.iter().any(|chunk| chunk.family() == Some(family)),
            |data| !data.is_empty(),
        )
    };
    let mut flags = u8::from(has(Family::Xmp, &new_xmp)) << 2
        | u8::from(has(Family::Exif, &new_exif)) << 3
        | u8::from(has(Family::Icc, &new_icc)) << 5;
    flags |= u8::from(chunks.iter().any(|chunk| &chunk.id == b"ALPH")) << 4;
    flags |= u8::from(chunks.iter().any(|chunk| &chunk.id == b"ANIM")) << 1;

    let mut pieces = Vec::new();
    let vp8x = chunks.iter().find(|chunk| &chunk.id == b"VP8X");
    if vp8x.is_some_and(|chunk| chunk.data.end - chunk.data.start != 10) {
        return Err(Error::InvalidContainer("invalid VP8X chunk length"));
    }
    let mut extended = vp8x.map(|chunk| prefix(input, chunk, 10)).transpose()?;
    if vp8x.is_none() && flags != 0 {
        let chunk = chunks
            .iter()
            .find(|chunk| matches!(&chunk.id, b"VP8 " | b"VP8L"))
            .ok_or(Error::InvalidContainer("missing WebP image chunk"))?;
        let data = prefix(input, chunk, 10)?;
        let (width, height) = dimensions(&chunk.id, &data)
            .filter(|&(width, height)| width != 0 && height != 0)
            .ok_or(Error::InvalidContainer("invalid WebP image dimensions"))?;
        if &chunk.id == b"VP8L" && data[4] & 0x10 != 0 {
            flags |= 0x10;
        }
        let mut data = vec![flags, 0, 0, 0];
        data.extend_from_slice(&(width - 1).to_le_bytes()[..3]);
        data.extend_from_slice(&(height - 1).to_le_bytes()[..3]);
        extended = Some(data);
    }
    if let Some(mut extended) = extended.filter(|_| flags != 0) {
        if extended.len() != 10 {
            return Err(Error::InvalidContainer("truncated VP8X chunk"));
        }
        extended[0] = extended[0] & !0x2c | flags;
        pieces.push(Piece::Chunk(*b"VP8X", Cow::Owned(extended)));
    }
    fn add<'a>(pieces: &mut Vec<Piece<'a>>, id: [u8; 4], data: Option<&'a [u8]>) {
        if let Some(data) = data.filter(|data| !data.is_empty()) {
            pieces.push(Piece::Chunk(id, Cow::Borrowed(data)));
        }
    }
    add(&mut pieces, *b"ICCP", new_icc.as_deref());
    let mut add_exif = last[slot(Family::Exif)].is_none();
    for chunk in &chunks {
        match &chunk.id {
            b"VP8X" => continue,
            b"C2PA" if remove_jumbf => continue,
            b"SEAL" if remove_seal => continue,
            b"ICCP" if new_icc.is_some() => continue,
            b"EXIF" if new_exif.is_some() => {
                add(&mut pieces, *b"EXIF", new_exif.as_deref());
                continue;
            }
            b"XMP " | b"XMP\0" => {
                if add_exif {
                    add(&mut pieces, *b"EXIF", new_exif.as_deref());
                    add_exif = false;
                }
                if new_xmp.is_some() {
                    add(&mut pieces, *b"XMP ", new_xmp.as_deref());
                    continue;
                }
            }
            _ => {}
        }
        pieces.push(Piece::Copy(chunk.span()));
    }
    if add_exif {
        add(&mut pieces, *b"EXIF", new_exif.as_deref());
    }
    if last[slot(Family::Xmp)].is_none() {
        add(&mut pieces, *b"XMP ", new_xmp.as_deref());
    }
    // The reference can count the dry-run chunks even when its final pass
    // emits a different number or size. Derive RIFF length from the actual output.
    let size = u32::try_from(4 + pieces.iter().map(Piece::len).sum::<u64>())
        .map_err(|_| Error::LimitExceeded("WebP RIFF bytes"))?;
    output.write_all(b"RIFF")?;
    output.write_all(&size.to_le_bytes())?;
    output.write_all(b"WEBP")?;
    for piece in pieces {
        piece.write(input, output)?;
    }
    let end = chunks.last().map_or(12, |chunk| chunk.span().end);
    Piece::Copy(end..len).write(input, output)?;
    Ok(report)
}
