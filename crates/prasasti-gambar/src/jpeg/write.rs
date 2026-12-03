//! JPEG rewriting: route edits to metadata families, rebuild the segments they
//! live in, and splice them into an otherwise verbatim copy.

use std::io::{self, Read, Seek, SeekFrom, Write};

use super::{
    Density, EXIF_ID, ICC_ID, PHOTOSHOP_ID, PHOTOSHOP_OLD_ID, Segment, header, verify_scan,
};
use crate::{
    Edit, EditOutcome, Error, TagSelector, Value, WriteOptions, WriteReport, exif, icc, iptc,
    photoshop,
};

const MAX_SEGMENT_DATA: usize = 0xfffd;
const XMP_ID: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
const XMP_EXTENSION_ID: &[u8] = b"http://ns.adobe.com/xmp/extension/\0";

/// Segment kinds in the order the reference creates them after JFIF.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Class {
    Exif,
    Photoshop,
    Xmp,
    Icc,
}

fn class(marker: u8, bytes: &[u8]) -> Option<Class> {
    match marker {
        0xe1 if bytes.starts_with(EXIF_ID) => Some(Class::Exif),
        0xe1 if bytes.starts_with(XMP_ID) || bytes.starts_with(XMP_EXTENSION_ID) => {
            Some(Class::Xmp)
        }
        0xe2 if bytes.starts_with(ICC_ID) => Some(Class::Icc),
        0xed if bytes.starts_with(PHOTOSHOP_ID) || bytes.starts_with(PHOTOSHOP_OLD_ID) => {
            Some(Class::Photoshop)
        }
        _ => None,
    }
}

/// Where the reference creates a missing segment: before the first marker
/// that is not APP0 and that no segment of an earlier class follows.
fn insertion(segments: &[Segment], classes: &[Option<Class>], new: Class) -> u64 {
    (0..segments.len())
        .find(|&index| {
            segments[index].marker != 0xe0
                && classes[index..]
                    .iter()
                    .all(|other| other.is_none_or(|other| other >= new))
        })
        .map_or_else(
            || segments.last().expect("header ends at SOS or EOI").start,
            |index| segments[index].start,
        )
}

/// Writes `data` over as many segments as it needs, each with `id`.
fn segments_for(marker: u8, id: &[u8], data: &[u8], numbered: bool) -> Vec<u8> {
    let room = MAX_SEGMENT_DATA - id.len() - if numbered { 2 } else { 0 };
    let chunks: Vec<&[u8]> = data.chunks(room).collect();
    let mut out = Vec::with_capacity(data.len() + chunks.len() * (6 + id.len()));
    for (index, chunk) in chunks.iter().enumerate() {
        let extra = if numbered { 2 } else { 0 };
        let size = u16::try_from(2 + id.len() + extra + chunk.len()).expect("chunk fits");
        out.extend([0xff, marker]);
        out.extend(size.to_be_bytes());
        out.extend(id);
        if numbered {
            // ICC chunks carry a 1-based sequence number and the chunk count
            out.push(u8::try_from(index + 1).unwrap_or(u8::MAX));
            out.push(u8::try_from(chunks.len()).unwrap_or(u8::MAX));
        }
        out.extend(*chunk);
    }
    out
}

#[derive(Clone, Copy, PartialEq)]
enum Family {
    Exif,
    Iptc,
    Icc,
}

/// Routes an edit in the reference's preferred order: EXIF, then IPTC, then
/// the ICC profile block.
fn route(edit: &Edit) -> Result<Family, Error> {
    let selector = match edit {
        Edit::ClearExif => return Ok(Family::Exif),
        Edit::Set(selector, _) | Edit::Remove(selector) => selector,
    };
    if exif::writes(selector) {
        Ok(Family::Exif)
    } else if iptc::writes(selector) {
        Ok(Family::Iptc)
    } else if icc::writes(selector) {
        Ok(Family::Icc)
    } else {
        Err(Error::UnsupportedTag(selector.clone()))
    }
}

pub(crate) fn rewrite(
    input: &mut (impl Read + Seek),
    output: &mut impl Write,
    edits: &[Edit],
    options: &WriteOptions,
) -> Result<WriteReport, Error> {
    let (segments, file_len) = header(input)?;
    let mut classes = Vec::with_capacity(segments.len());
    let mut existing = None;
    let mut density = None;
    let mut multiple_exif = false;
    let mut multipicture = false;
    // runs of consecutive Photoshop APP13 segments: (first, last, combined data)
    let mut irbs: Vec<(usize, usize, Vec<u8>)> = Vec::new();
    let mut old_irb = false;
    let mut icc_segments = Vec::new();
    for (index, part) in segments.iter().enumerate() {
        let bytes = if matches!(part.marker, 0xe0..=0xef) {
            part.bytes(input)?
        } else {
            Vec::new()
        };
        classes.push(class(part.marker, &bytes));
        match part.marker {
            0xe0 => {
                if let [b'J', b'F', b'I', b'F', 0, _, _, unit, x1, x2, y1, y2, ..] =
                    bytes.as_slice()
                {
                    density = Some(Density {
                        unit: *unit,
                        x: u16::from_be_bytes([*x1, *x2]),
                        y: u16::from_be_bytes([*y1, *y2]),
                    });
                }
            }
            0xe1 if bytes.starts_with(EXIF_ID) => {
                if existing.is_some() {
                    multiple_exif = true;
                } else {
                    existing = Some((part, bytes));
                }
            }
            0xe2 if bytes.starts_with(b"MPF\0") => multipicture = true,
            0xe2 if bytes.starts_with(ICC_ID) => icc_segments.push(index),
            0xed => {
                if let Some(rest) = bytes.strip_prefix(PHOTOSHOP_ID) {
                    match irbs.last_mut() {
                        Some((_, last, data)) if *last + 1 == index => {
                            *last = index;
                            data.extend_from_slice(rest);
                        }
                        _ => irbs.push((index, index, rest.to_vec())),
                    }
                } else if bytes.starts_with(PHOTOSHOP_OLD_ID) {
                    old_irb = true;
                }
            }
            _ => {}
        }
    }

    let routes = edits.iter().map(route).collect::<Result<Vec<_>, _>>()?;
    let select = |family| {
        edits
            .iter()
            .zip(&routes)
            .filter(move |(_, route)| **route == family)
            .map(|(edit, _)| edit)
    };
    let mut outcomes = Vec::with_capacity(edits.len());
    let mut warnings = Vec::new();

    let exif_edits: Vec<Edit> = select(Family::Exif).cloned().collect();
    let before = existing.as_ref().map(|(_, bytes)| &bytes[EXIF_ID.len()..]);
    let (replacement, exif_report) = exif::apply(before, &exif_edits, options, density)?;

    let iptc_edits: Vec<(&TagSelector, Option<&Value>)> =
        select(Family::Iptc).map(selector_and_value).collect();
    let mut new_irb = None;
    let mut iptc_applied = Vec::new();
    if !iptc_edits.is_empty() {
        if irbs.len() > 1 || old_irb {
            return Err(Error::UnsafeRewrite(
                "multiple or legacy Photoshop segments",
            ));
        }
        let irb = irbs.first().map(|(_, _, data)| data.as_slice());
        let block = irb.map(photoshop::iptc_block).transpose()?.flatten();
        let (new_iptc, applied) = iptc::apply(block, &iptc_edits)?;
        iptc_applied = applied;
        new_irb = new_iptc
            .map(|block| photoshop::with_iptc(irb.unwrap_or_default(), &block))
            .transpose()?;
    }

    // the last ICC edit wins; `Some(None)` removes the profile
    let mut new_icc: Option<Option<&[u8]>> = None;
    let mut icc_applied = Vec::new();
    for (selector, value) in select(Family::Icc).map(selector_and_value) {
        match value {
            Some(Value::Bytes(bytes)) => {
                icc::validate(bytes).map_err(|reason| Error::InvalidValue {
                    tag: selector.clone(),
                    reason,
                })?;
                new_icc = Some(Some(bytes));
                icc_applied.push(true);
            }
            Some(_) => {
                return Err(Error::InvalidValue {
                    tag: selector.clone(),
                    reason: "an ICC profile is binary data",
                });
            }
            None => {
                let present = !icc_segments.is_empty() && new_icc != Some(None);
                new_icc = Some(None);
                icc_applied.push(present);
            }
        }
    }
    if new_icc == Some(None) && icc_applied.contains(&true) {
        warnings.push("ICC_Profile deleted. Image colors may be affected".to_owned());
    }

    let (mut exif_outcomes, mut iptc_outcomes, mut icc_outcomes) = (
        exif_report.outcomes().iter().copied(),
        iptc_applied.into_iter(),
        icc_applied.iter().copied(),
    );
    for route in &routes {
        let applied = match route {
            Family::Exif => exif_outcomes.next().map(|o| o == EditOutcome::Applied),
            Family::Iptc => iptc_outcomes.next(),
            Family::Icc => icc_outcomes.next(),
        }
        .expect("one outcome per routed edit");
        outcomes.push(if applied {
            EditOutcome::Applied
        } else {
            EditOutcome::Absent
        });
    }
    let report = WriteReport { outcomes, warnings };
    if !report.changed() {
        input.rewind()?;
        io::copy(input, output)?;
        return Ok(report);
    }
    if (exif_report.changed() && multiple_exif) || multipicture {
        return Err(Error::UnsafeRewrite(
            "multiple EXIF segments or MPF offsets",
        ));
    }
    verify_scan(
        input,
        segments.last().expect("header ends at SOS or EOI"),
        file_len,
    )?;

    // (start, end, bytes) replacements; equal starts keep the creation order
    let mut splices: Vec<(u64, u64, Vec<u8>)> = Vec::new();
    if exif_report.changed() {
        let mut bytes = Vec::new();
        if let Some(tiff) = replacement {
            let size =
                u16::try_from(2 + EXIF_ID.len() + tiff.len()).map_err(|_| Error::ExifTooLarge)?;
            bytes.extend([0xff, 0xe1]);
            bytes.extend(size.to_be_bytes());
            bytes.extend(EXIF_ID);
            bytes.extend(tiff);
        }
        let (start, end) = existing.as_ref().map_or_else(
            || {
                let at = insertion(&segments, &classes, Class::Exif);
                (at, at)
            },
            |(part, _)| (part.start, part.data.end),
        );
        splices.push((start, end, bytes));
    }
    if let Some(irb) = new_irb {
        let (start, end) = if let Some((first, last, _)) = irbs.first() {
            (segments[*first].start, segments[*last].data.end)
        } else {
            let at = insertion(&segments, &classes, Class::Photoshop);
            (at, at)
        };
        splices.push((start, end, segments_for(0xed, PHOTOSHOP_ID, &irb, false)));
    }
    if let Some(profile) = new_icc
        && icc_applied.contains(&true)
    {
        let bytes = profile.map_or_else(Vec::new, |data| segments_for(0xe2, ICC_ID, data, true));
        if let Some((first, rest)) = icc_segments.split_first() {
            // the new profile replaces the first chunk, later chunks go away
            splices.push((segments[*first].start, segments[*first].data.end, bytes));
            for index in rest {
                splices.push((
                    segments[*index].start,
                    segments[*index].data.end,
                    Vec::new(),
                ));
            }
        } else {
            let at = insertion(&segments, &classes, Class::Icc);
            splices.push((at, at, bytes));
        }
    }
    splices.sort_by_key(|(start, _, _)| *start);

    input.rewind()?;
    let mut position = 0;
    for (start, end, bytes) in splices {
        if io::copy(&mut (&mut *input).take(start - position), output)? != start - position {
            return Err(Error::InvalidJpeg("input changed during rewrite"));
        }
        output.write_all(&bytes)?;
        input.seek(SeekFrom::Start(end))?;
        position = end;
    }
    io::copy(input, output)?;
    Ok(report)
}

fn selector_and_value(edit: &Edit) -> (&TagSelector, Option<&Value>) {
    match edit {
        Edit::Set(selector, value) => (selector, Some(value)),
        Edit::Remove(selector) => (selector, None),
        Edit::ClearExif => unreachable!("routed to EXIF"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(marker: u8, start: u64) -> Segment {
        Segment {
            marker,
            start,
            data: start + 4..start + 10,
        }
    }

    #[test]
    fn creation_follows_the_reference_chain() {
        // APP0, EXIF, APP13, DQT
        let segments = [
            part(0xe0, 2),
            part(0xe1, 12),
            part(0xed, 22),
            part(0xdb, 32),
        ];
        let classes = [None, Some(Class::Exif), Some(Class::Photoshop), None];
        assert_eq!(insertion(&segments, &classes, Class::Exif), 12);
        assert_eq!(insertion(&segments, &classes, Class::Photoshop), 22);
        assert_eq!(insertion(&segments, &classes, Class::Icc), 32);
    }

    #[test]
    fn icc_chunks_are_numbered() {
        let data = vec![7; MAX_SEGMENT_DATA];
        let out = segments_for(0xe2, ICC_ID, &data, true);
        assert_eq!(&out[16..18], &[1, 2]);
        let second = 4 + MAX_SEGMENT_DATA;
        assert_eq!(&out[second..second + 2], &[0xff, 0xe2]);
        assert_eq!(&out[second + 16..second + 18], &[2, 2]);
    }
}
