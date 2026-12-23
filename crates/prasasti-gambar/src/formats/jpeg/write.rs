//! JPEG rewriting: route edits to metadata families, rebuild the segments they
//! live in, and splice them into an otherwise verbatim copy.

use std::collections::BTreeMap;
use std::io::{self, Read, Seek, SeekFrom, Write};

use super::{
    Density, EXIF_ID, ICC_ID, PHOTOSHOP_ID, Segment, XMP_EXTENSION_ID, XMP_ID, gain_map, header,
    trailer, verify_scan,
};
use crate::{
    Edit, EditOutcome, Error, Group, TagSelector, Value, WriteOptions, WriteReport, exif, icc,
    iptc, photoshop, xmp,
};

const MAX_SEGMENT_DATA: usize = 0xfffd;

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
        0xed if bytes.starts_with(PHOTOSHOP_ID) => Some(Class::Photoshop),
        _ => None,
    }
}

/// Where the reference creates a missing segment: before the first kept marker
/// that is not APP0 and that no kept segment of an earlier class follows.
fn insertion(segments: &[Segment], classes: &[Option<Class>], cleared: &[bool], new: Class) -> u64 {
    (0..segments.len())
        .find(|&index| {
            !cleared[index]
                && segments[index].marker != 0xe0
                && classes[index..].iter().enumerate().all(|(offset, other)| {
                    cleared[index + offset] || other.is_none_or(|other| other >= new)
                })
        })
        .map_or_else(
            || segments.last().expect("header ends at SOS or EOI").start,
            |index| segments[index].start,
        )
}

/// A comment over as many COM segments as it needs.
fn comment_segments(mut text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() + 4);
    loop {
        let (chunk, rest) = text.split_at(text.len().min(MAX_SEGMENT_DATA));
        out.extend([0xff, 0xfe]);
        out.extend((chunk.len() as u16 + 2).to_be_bytes());
        out.extend(chunk);
        text = rest;
        if text.is_empty() {
            return out;
        }
    }
}

/// Writes TIFF data over as many EXIF APP1 segments as it needs, like the
/// reference's `WriteMultiSegment`: a continuation never starts with a TIFF
/// header, which would read as a separate EXIF block. Returns the segments
/// and their count.
fn exif_segments_for(tiff: &[u8]) -> (Vec<u8>, usize) {
    let room = MAX_SEGMENT_DATA - EXIF_ID.len();
    let mut out = Vec::with_capacity(tiff.len() + 10);
    let (mut at, mut count) = (0, 0);
    loop {
        let mut size = tiff.len() - at;
        if size > room {
            size = room;
            if at + room + 4 <= tiff.len() && super::is_tiff(&tiff[at + room..]) {
                size -= 1;
            }
        }
        let length = u16::try_from(2 + EXIF_ID.len() + size).expect("fits one segment");
        out.extend([0xff, 0xe1]);
        out.extend(length.to_be_bytes());
        out.extend(EXIF_ID);
        out.extend(&tiff[at..at + size]);
        at += size;
        count += 1;
        if at >= tiff.len() {
            return (out, count);
        }
    }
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
    Digest,
    /// The density fields of the JFIF APP0 segment
    Jfif,
    Icc,
    Xmp,
    Trailer,
    Mpf,
    Mie,
    /// FotoStation and PhotoMechanic soft edits, and trailer groups
    Soft,
    /// The COM segments
    Comment,
}

/// Routes an edit in the reference's preferred order: EXIF, then IPTC, then
/// the ICC profile block, then XMP.
fn route(edit: &Edit) -> Result<Family, Error> {
    if edit.is_clear_all() {
        return Ok(Family::Exif);
    }
    let Some(selector) = edit.selector() else {
        return Ok(Family::Exif);
    };
    if selector.group == Some(Group::Mie) {
        return if super::mie::takes(edit) {
            Ok(Family::Mie)
        } else {
            Err(Error::UnsupportedTag(selector.clone()))
        };
    }
    if matches!(
        selector.group,
        Some(Group::Afcp | Group::FotoStation | Group::PhotoMechanic | Group::Vivo)
    ) {
        return if super::soft::takes(edit) {
            Ok(Family::Soft)
        } else {
            Err(Error::UnsupportedTag(selector.clone()))
        };
    }
    if edit.on_items() {
        return if exif::writes(selector) {
            Ok(Family::Exif)
        } else if iptc::writes(selector) {
            Ok(Family::Iptc)
        } else if xmp::writes(selector) {
            Ok(Family::Xmp)
        } else if super::mie::writes(selector) {
            Ok(Family::Mie)
        } else if super::soft::writes(selector) {
            Ok(Family::Soft)
        } else {
            Err(Error::UnsupportedTag(selector.clone()))
        };
    }
    if matches!(edit, Edit::Remove(_)) && selector.name.eq_ignore_ascii_case("All") {
        match selector.group {
            Some(Group::Mpf) => return Ok(Family::Mpf),
            Some(Group::Trailer) => return Ok(Family::Trailer),
            _ => {}
        }
    }
    // the reference's File:Comment, which also updates a MIE trailer's
    if selector.group.is_none_or(|group| group == Group::File)
        && selector.name.eq_ignore_ascii_case("Comment")
    {
        return Ok(Family::Comment);
    }
    if exif::writes(selector) {
        Ok(Family::Exif)
    } else if iptc::writes(selector) {
        Ok(Family::Iptc)
    } else if photoshop::writes_resource(selector) {
        Ok(Family::Digest)
    } else if writes_jfif(selector) {
        Ok(Family::Jfif)
    } else if icc::writes(selector) {
        Ok(Family::Icc)
    } else if xmp::writes(selector) {
        Ok(Family::Xmp)
    } else if super::mie::writes(selector) {
        Ok(Family::Mie)
    } else if super::soft::writes(selector) {
        Ok(Family::Soft)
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
    let (segments, file_len, _) = header(input)?;
    let mut classes = Vec::with_capacity(segments.len());
    // every EXIF block, which the reference edits each of: (first segment
    // index, last segment index, `Exif\0\0` and the TIFF data joined from
    // the continuation segments that follow without a TIFF header)
    let mut exif_segments: Vec<(usize, usize, Vec<u8>)> = Vec::new();
    let mut density = None;
    // MPF indexes, whose image offsets count from inside the segment
    let mut mpf_segments = Vec::new();
    // runs of consecutive Photoshop APP13 segments: (first, last, combined data)
    let mut irbs: Vec<(usize, usize, Vec<u8>)> = Vec::new();
    let mut icc_segments = Vec::new();
    let mut xmp_segments = Vec::new();
    let mut extended_xmp = Vec::new();
    let clear_pos = edits.iter().rposition(Edit::is_clear_all);
    let keep_block = |block| clear_pos.is_some_and(|pos| edits[pos].keeps_block(block));
    let mut cleared = vec![false; segments.len()];
    let remove_seal = edits.iter().any(Edit::removes_seal);
    let mut had_seal = false;
    let mut initial_exif_segments = Vec::new();
    // the first JFIF APP0 (index, data) and whether an Adobe APP14 exists
    let mut jfif_segment: Option<(usize, Vec<u8>)> = None;
    let mut adobe = false;
    // the segments that lead to an HDR gain map after the image
    let mut gain_index = None;
    let mut gain_iso = Vec::new();
    let mut gain_xmp = None;
    for (index, part) in segments.iter().enumerate() {
        let bytes = if matches!(part.marker, 0xe0..=0xef) {
            part.bytes(input)?
        } else {
            Vec::new()
        };
        let seg_class = class(part.marker, &bytes);
        match part.marker {
            0xe1 => {
                if let Some(version) = gain_map::version(&bytes) {
                    gain_xmp.get_or_insert((index, version, bytes.clone()));
                }
            }
            0xe2 if bytes.starts_with(b"MPF\0") => {
                gain_index.get_or_insert(index);
            }
            0xe2 if bytes.starts_with(gain_map::ISO_ID) => gain_iso.push(index),
            _ => {}
        }
        if clear_pos.is_some() {
            let kept = match part.marker {
                0xe0 => keep_block(crate::KeepBlock::Jfif),
                0xe1 if bytes.starts_with(XMP_ID) || bytes.starts_with(XMP_EXTENSION_ID) => {
                    keep_block(crate::KeepBlock::Xmp)
                }
                0xe2 if bytes.starts_with(ICC_ID) => keep_block(crate::KeepBlock::Icc),
                0xe2 if bytes.starts_with(b"MPF\0") => keep_block(crate::KeepBlock::Mpf),
                // the ratio image of JPEG-HDR, a gain map of its own
                0xeb if bytes.starts_with(b"HDR_RI ") => !options.remove_gain_maps,
                0xeb => keep_block(crate::KeepBlock::Jumbf),
                0xed if bytes.starts_with(PHOTOSHOP_ID)
                    || bytes.starts_with(super::PHOTOSHOP_OLD_ID) =>
                {
                    keep_block(crate::KeepBlock::Photoshop) || keep_block(crate::KeepBlock::Iptc)
                }
                0xe1..=0xed | 0xef | 0xfe => false,
                _ => true,
            };
            if !kept {
                cleared[index] = true;
            }
        }
        classes.push(seg_class);
        if remove_seal && matches!(part.marker, 0xe8 | 0xe9) && bytes.starts_with(b"SEAL\0") {
            cleared[index] = true;
            had_seal = true;
        }
        if cleared[index] {
            if part.marker == 0xe1 && bytes.starts_with(EXIF_ID) {
                initial_exif_segments.push((index, bytes));
            }
            continue;
        }
        match part.marker {
            0xe0 => {
                if let [b'J', b'F', b'I', b'F', 0, _, _, unit, x1, x2, y1, y2, ..] =
                    bytes.as_slice()
                {
                    if jfif_segment.is_none() {
                        jfif_segment = Some((index, bytes.clone()));
                    }
                    density = Some(Density {
                        unit: *unit,
                        x: u16::from_be_bytes([*x1, *x2]),
                        y: u16::from_be_bytes([*y1, *y2]),
                    });
                }
            }
            0xee if bytes.starts_with(b"Adobe") => adobe = true,
            0xe1 if bytes.starts_with(EXIF_ID) => match exif_segments.last_mut() {
                Some((_, last, joined))
                    if *last + 1 == index && !super::is_tiff(&bytes[EXIF_ID.len()..]) =>
                {
                    *last = index;
                    joined.extend_from_slice(&bytes[EXIF_ID.len()..]);
                }
                _ => exif_segments.push((index, index, bytes)),
            },
            0xe2 if bytes.starts_with(b"MPF\0") => {
                mpf_segments.push(index);
            }
            0xe2 if bytes.starts_with(ICC_ID) => icc_segments.push(index),
            0xe1 if bytes.starts_with(XMP_ID) => xmp_segments.push((index, bytes)),
            0xe1 if bytes.starts_with(XMP_EXTENSION_ID) => extended_xmp.push((index, bytes)),
            0xed => {
                if let Some(rest) = bytes.strip_prefix(PHOTOSHOP_ID) {
                    match irbs.last_mut() {
                        Some((_, last, data)) if *last + 1 == index => {
                            *last = index;
                            data.extend_from_slice(rest);
                        }
                        _ => irbs.push((index, index, rest.to_vec())),
                    }
                }
            }
            _ => {}
        }
    }

    let all_routes = edits.iter().map(route).collect::<Result<Vec<_>, _>>()?;
    let active_offset = clear_pos.map_or(0, |pos| pos + 1);
    let active_edits = &edits[active_offset..];
    let routes = &all_routes[active_offset..];
    let select = |family| {
        active_edits
            .iter()
            .zip(routes)
            .filter(move |(_, route)| **route == family)
            .map(|(edit, _)| edit)
    };
    // clearing keeps HDR gain maps, unless told to remove them or one of the
    // blocks that hold them is deleted by name
    let keeps_gain_maps = clear_pos.is_some()
        && !options.remove_gain_maps
        && !routes
            .iter()
            .any(|route| matches!(route, Family::Trailer | Family::Mpf));
    let mut gain_images = Vec::new();
    let mut image_end = None;
    if keeps_gain_maps && (gain_index.is_some() || gain_xmp.is_some()) {
        let end = verify_scan(
            input,
            segments.last().expect("header ends at SOS or EOI"),
            file_len,
        )?;
        image_end = Some(end);
        gain_images = gain_map::find(
            input,
            gain_index.map(|index| &segments[index]),
            end,
            file_len,
        )?;
    }
    // the minimal XMP and the MPF index that stand in for the cleared ones
    let mut gain_packet = None;
    let mut new_index = None;
    if !gain_images.is_empty() {
        for index in gain_iso {
            cleared[index] = false;
        }
        // shortcut: kept XMP names the gain map's old size, which is too long
        // once its EXIF or comments go; rewrite Item:Length when that matters
        if let Some((index, version, old)) = gain_xmp
            && !keep_block(crate::KeepBlock::Xmp)
        {
            cleared[index] = false;
            let image = &gain_images[0];
            // a kept trailer holds the gain map as it was
            let length = if keep_block(crate::KeepBlock::Trailer) {
                image.length
            } else {
                image.bytes.len() as u64
            };
            let segment = gain_map::xmp_segment(&version, length);
            xmp_segments.push((index, segment[4..].to_vec()));
            gain_packet = Some((index, segment, old));
        }
        // an index kept with all it points at is only moved
        if let Some(index) = gain_index
            && !(keep_block(crate::KeepBlock::Mpf) && keep_block(crate::KeepBlock::Trailer))
        {
            cleared[index] = false;
            new_index = Some(index);
        }
    }
    let mut outcomes = Vec::with_capacity(active_edits.len());
    let mut warnings = Vec::new();
    // MIE trailers take their own tags and the unqualified names of others
    let mie_indices: Vec<usize> = (0..active_edits.len())
        .filter(|index| super::mie::takes(&active_edits[*index]))
        .collect();
    let mie_edits: Vec<&Edit> = mie_indices
        .iter()
        .map(|index| &active_edits[*index])
        .collect();
    let mie_secondary: Vec<bool> = mie_indices
        .iter()
        .map(|index| routes[*index] != Family::Mie)
        .collect();
    let mie_plan = super::mie::plan(&mie_edits, &mie_secondary)?;
    // FotoStation and PhotoMechanic trailers edit their soft-edit tags
    let soft_indices: Vec<usize> = (0..active_edits.len())
        .filter(|index| super::soft::takes(&active_edits[*index]))
        .collect();
    let soft_edits: Vec<&Edit> = soft_indices
        .iter()
        .map(|index| &active_edits[*index])
        .collect();
    let soft_secondary: Vec<bool> = soft_indices
        .iter()
        .map(|index| routes[*index] != Family::Soft)
        .collect();
    let soft_plan = super::soft::plan(&soft_edits, &soft_secondary)?;

    let exif_edits: Vec<Edit> = select(Family::Exif).cloned().collect();
    let clear_exif = exif_edits
        .iter()
        .any(|edit| matches!(edit, Edit::ClearExif));
    if !exif_edits.is_empty() && !clear_exif {
        if exif_segments.iter().any(|(first, last, _)| first != last) {
            warnings.push("[minor] File contains multi-segment EXIF".to_owned());
        }
        if exif_segments.len() > 1 {
            warnings.push("Multiple APP1 EXIF records".to_owned());
        }
    }
    // (segment, replacement or `None` to delete) for each changed segment;
    // after clearing EXIF only the first one is created again
    let mut exif_changes = Vec::new();
    let mut exif_applied = vec![false; exif_edits.len()];
    let targets: Vec<Option<&(usize, usize, Vec<u8>)>> = if exif_segments.is_empty() {
        vec![None]
    } else {
        exif_segments.iter().map(Some).collect()
    };
    for (number, target) in targets.into_iter().enumerate() {
        let before = target.map(|(_, _, bytes)| &bytes[EXIF_ID.len()..]);
        let range = target.map(|(first, last, _)| (*first, *last));
        if clear_exif && number > 0 {
            exif_changes.push((range, None));
            continue;
        }
        let (replacement, report) = exif::apply(before, &exif_edits, options, density)?;
        if report.changed() {
            exif_changes.push((range, replacement));
        }
        for (applied, outcome) in exif_applied.iter_mut().zip(report.outcomes()) {
            *applied |= *outcome == EditOutcome::Applied;
        }
        for warning in report.warnings() {
            if !warnings.contains(warning) {
                warnings.push(warning.clone());
            }
        }
    }

    let iptc_edits: Vec<&Edit> = select(Family::Iptc).collect();
    // Photoshop resources, and the existing resolutions unqualified EXIF edits also update
    let digest_indices: Vec<usize> = (routes.iter().enumerate())
        .filter(|(index, route)| {
            **route == Family::Digest
                || (**route == Family::Exif
                    && matches!(active_edits[*index], Edit::Set(..) | Edit::Remove(_))
                    && active_edits[*index]
                        .selector()
                        .is_some_and(photoshop::shadows_resource))
        })
        .map(|(index, _)| index)
        .collect();
    let digest_edits: Vec<_> = digest_indices
        .iter()
        .map(|&index| selector_and_value(&active_edits[index]))
        .collect();
    let mut irb_changes = Vec::new();
    let mut iptc_applied = vec![false; iptc_edits.len()];
    let mut digest_applied = vec![false; digest_edits.len()];
    if !iptc_edits.is_empty() || !digest_edits.is_empty() {
        if irbs.len() > 1 {
            warnings.push("Multiple Photoshop records".into());
        }
        for index in 0..irbs.len().max(1) {
            let irb = irbs.get(index);
            let original = irb.map_or(&[][..], |(_, _, data)| data.as_slice());
            let block = photoshop::first_iptc_block(original)?;
            let (new_irb, applied) = if block.is_some() {
                photoshop::edit_iptc_resources(
                    original,
                    &iptc_edits,
                    options.iptc_time_offset_minutes,
                    &mut warnings,
                )?
            } else {
                let (new_iptc, applied) = iptc::apply(
                    None,
                    &iptc_edits,
                    options.iptc_time_offset_minutes,
                    &mut warnings,
                )?;
                let new_irb = new_iptc
                    .as_deref()
                    .map(|block| photoshop::with_iptc(original, block))
                    .transpose()?;
                (new_irb, applied)
            };
            for (combined, applied) in iptc_applied.iter_mut().zip(applied) {
                *combined |= applied;
            }
            let rewritten = new_irb.as_deref().unwrap_or(original);
            let after = photoshop::first_iptc_block(rewritten)?;
            let (digested, applied) =
                photoshop::apply_resources(rewritten, &digest_edits, block, after)?;
            for (combined, applied) in digest_applied.iter_mut().zip(applied) {
                *combined |= applied;
            }
            let range = irb.map(|(first, last, _)| (*first, *last));
            if let Some(data) = digested.or(new_irb) {
                irb_changes.push((range, segments_for(0xed, PHOTOSHOP_ID, &data, false)));
            } else if range.is_some_and(|(first, last)| first != last) {
                // ExifTool joins split records when it rewrites Photoshop data.
                irb_changes.push((range, segments_for(0xed, PHOTOSHOP_ID, original, false)));
            }
        }
    }

    let (new_icc, icc_applied) = icc::apply(
        !icc_segments.is_empty(),
        select(Family::Icc).map(selector_and_value),
    )?;
    // XMP edits, then the XMP copies of names EXIF or IPTC took
    let mut xmp_indices: Vec<(usize, bool)> = (routes.iter().enumerate())
        .filter(|(_, route)| **route == Family::Xmp)
        .map(|(index, _)| {
            let selector = active_edits[index].selector();
            (index, selector.is_some_and(exif::outranks_xmp))
        })
        .chain((routes.iter().enumerate()).filter_map(|(index, route)| {
            let selector = active_edits[index].selector()?;
            (matches!(route, Family::Exif | Family::Iptc) && xmp::shadows(selector))
                .then(|| (index, !exif::avoided(selector)))
        }))
        .collect();
    // the last edit of a tag wins, so keep the edit order
    xmp_indices.sort_by_key(|(index, _)| *index);
    let xmp_edits: Vec<&Edit> = xmp_indices
        .iter()
        .map(|(index, _)| &active_edits[*index])
        .collect();
    let edit_only: Vec<bool> = xmp_indices.iter().map(|(_, only)| *only).collect();
    let mut new_xmp = None;
    let mut xmp_applied = Vec::new();
    let toolkit = xmp::toolkit(options);
    if !xmp_edits.is_empty() {
        let existing = super_segment(&xmp_segments, &extended_xmp, &mut warnings)?;
        let (packet, applied) = xmp::apply(
            existing.as_deref(),
            &xmp_edits,
            &edit_only,
            &toolkit,
            if options.compact_xmp {
                xmp::Carrier::CompactSegment(MAX_SEGMENT_DATA - XMP_ID.len())
            } else {
                xmp::Carrier::Segment(MAX_SEGMENT_DATA - XMP_ID.len())
            },
            &mut warnings,
        )?;
        new_xmp = packet;
        xmp_applied = applied;
    }
    if new_icc == Some(None) && icc_applied.contains(&true) {
        warnings.push(icc::DELETED_WARNING.to_owned());
    }

    // JFIF density, and the existing fields unqualified resolution edits also update
    let jfif_indices: Vec<usize> = (routes.iter().enumerate())
        .filter(|(index, route)| {
            **route == Family::Jfif
                || (**route == Family::Exif
                    && matches!(active_edits[*index], Edit::Set(..))
                    && active_edits[*index].selector().is_some_and(shadows_jfif))
        })
        .map(|(index, _)| index)
        .collect();
    let jfif_edits: Vec<_> = jfif_indices
        .iter()
        .map(|&index| selector_and_value(&active_edits[index]))
        .collect();
    let (new_jfif, jfif_applied) = apply_jfif(
        jfif_segment.as_ref().map(|(_, data)| data.as_slice()),
        &jfif_edits,
        !adobe,
        &mut warnings,
    )?;
    // the last comment edit wins; `Some(None)` deletes the comment
    let mut comment = None;
    for edit in select(Family::Comment) {
        comment = Some(match edit {
            Edit::Set(_, Value::Text(text)) => Some(text.as_bytes()),
            Edit::Set(selector, _) => {
                return Err(Error::InvalidValue {
                    tag: selector.clone(),
                    reason: "a JPEG comment takes a string",
                });
            }
            _ => None,
        });
    }
    let comments: Vec<usize> = (0..segments.len())
        .filter(|&index| segments[index].marker == 0xfe)
        .collect();
    let has_comment = comments.iter().any(|&index| !cleared[index]);
    let (mut exif_outcomes, mut iptc_outcomes, (), mut icc_outcomes) = (
        exif_applied.iter().copied(),
        iptc_applied.into_iter(),
        (),
        icc_applied.iter().copied(),
    );
    let mut applied_xmp = vec![false; active_edits.len()];
    for ((index, _), applied) in xmp_indices.iter().zip(&xmp_applied) {
        applied_xmp[*index] |= applied;
    }
    for (index, applied) in digest_indices.iter().zip(digest_applied) {
        applied_xmp[*index] |= applied;
    }
    for (index, applied) in jfif_indices.iter().zip(&jfif_applied) {
        applied_xmp[*index] |= applied;
    }
    for ((route, xmp_done), edit) in routes.iter().zip(applied_xmp).zip(active_edits) {
        let applied = match route {
            Family::Exif => exif_outcomes.next(),
            Family::Iptc => iptc_outcomes.next(),
            Family::Digest | Family::Jfif => Some(false),
            Family::Icc => icc_outcomes.next(),
            Family::Xmp => Some(false),
            Family::Trailer | Family::Mpf | Family::Mie | Family::Soft => Some(false),
            Family::Comment => Some(has_comment || matches!(edit, Edit::Set(..))),
        }
        .expect("one outcome per routed edit")
            || xmp_done
            || edit.removes_seal() && had_seal;
        outcomes.push(if applied {
            EditOutcome::Applied
        } else {
            EditOutcome::Absent
        });
    }
    let mut full_outcomes = vec![EditOutcome::Absent; active_offset];
    let replaces = gain_packet
        .as_ref()
        .is_some_and(|(_, segment, old)| segment[4..] != old[..])
        || new_index.is_some_and(|index| {
            let part = &segments[index];
            part.data.end - part.start != gain_map::index_len(gain_images.len()) as u64
        });
    if let Some(pos) = clear_pos
        && (replaces || cleared.iter().any(|&removed| removed))
    {
        full_outcomes[pos] = EditOutcome::Applied;
    }
    full_outcomes.extend(outcomes);
    let mut report = WriteReport {
        outcomes: full_outcomes,
        warnings,
    };
    let clear_mpf = !mpf_segments.is_empty() && routes.contains(&Family::Mpf);
    if clear_mpf && let Some(index) = routes.iter().position(|family| *family == Family::Mpf) {
        report.outcomes[active_offset + index] = EditOutcome::Applied;
    }
    let clear_trailer = (clear_pos.is_some() && !keep_block(crate::KeepBlock::Trailer))
        || routes.contains(&Family::Trailer);
    if !report.changed()
        && iptc_edits.is_empty()
        && !clear_trailer
        && mie_plan.is_empty()
        && soft_plan.is_empty()
    {
        input.rewind()?;
        io::copy(input, output)?;
        return Ok(report);
    }
    let image_end = match image_end {
        Some(end) => end,
        None => verify_scan(
            input,
            segments.last().expect("header ends at SOS or EOI"),
            file_len,
        )?,
    };
    let trailer = image_end < file_len;
    // what clearing leaves after the image
    let kept_tail: Vec<u8> = gain_images
        .iter()
        .flat_map(|image| image.bytes.iter().copied())
        .collect();
    let same_tail = clear_trailer && kept_tail.len() as u64 == file_len - image_end && {
        input.seek(SeekFrom::Start(image_end))?;
        let mut tail = Vec::new();
        input.read_to_end(&mut tail)?;
        tail == kept_tail
    };
    if trailer && clear_trailer && !same_tail {
        if let Some(pos) = clear_pos {
            report.outcomes[pos] = EditOutcome::Applied;
        }
        for (index, route) in routes.iter().enumerate() {
            if *route == Family::Trailer {
                report.outcomes[active_offset + index] = EditOutcome::Applied;
            }
        }
    }
    let (trailers, blocked_oneplus) = if clear_trailer {
        (Vec::new(), false)
    } else {
        trailer::for_writing(trailer::scan(input, image_end, file_len, true)?)
    };
    // (start, end, bytes) replacements; equal starts keep the creation order
    let mut splices: Vec<(u64, u64, Vec<u8>)> = Vec::new();
    for (index, &removed) in cleared.iter().enumerate() {
        if removed {
            let part = &segments[index];
            splices.push((part.start, part.data.end, Vec::new()));
        }
    }
    for (range, replacement) in exif_changes {
        let bytes = replacement.map_or_else(Vec::new, |tiff| {
            let (bytes, count) = exif_segments_for(&tiff);
            if count > 1 {
                let verb = if range.is_some() {
                    "Writing"
                } else {
                    "Creating"
                };
                report
                    .warnings
                    .push(format!("[minor] {verb} multi-segment EXIF"));
            }
            bytes
        });
        let (start, end) = range.map_or_else(
            || {
                let at = insertion(&segments, &classes, &cleared, Class::Exif);
                (at, at)
            },
            |(first, last)| (segments[first].start, segments[last].data.end),
        );
        splices.push((start, end, bytes));
    }
    if new_xmp.is_none()
        && let Some((index, segment, old)) = gain_packet
        && segment[4..] != old[..]
    {
        splices.push((segments[index].start, segments[index].data.end, segment));
    }
    for (range, bytes) in irb_changes {
        let (start, end) = if let Some((first, last)) = range {
            (segments[first].start, segments[last].data.end)
        } else {
            let at = insertion(&segments, &classes, &cleared, Class::Photoshop);
            (at, at)
        };
        splices.push((start, end, bytes));
    }
    if let Some(rewritten) = new_xmp {
        let mut bytes = Vec::new();
        if !rewritten.packet.is_empty() {
            let size = u16::try_from(2 + XMP_ID.len() + rewritten.packet.len())
                .map_err(|_| Error::UnsafeRewrite("XMP larger than one segment"))?;
            bytes.extend([0xff, 0xe1]);
            bytes.extend(size.to_be_bytes());
            bytes.extend(XMP_ID);
            bytes.extend(&rewritten.packet);
        }
        if let Some((guid, data)) = &rewritten.extended {
            bytes.extend(extended_segments(guid, data));
        }
        // the reference writes the new XMP where the last old segment was
        let old: Vec<usize> = xmp_segments
            .iter()
            .chain(&extended_xmp)
            .map(|(index, _)| *index)
            .collect();
        match old.iter().max() {
            Some(last) => {
                for index in &old {
                    let replacement = if index == last {
                        std::mem::take(&mut bytes)
                    } else {
                        Vec::new()
                    };
                    splices.push((
                        segments[*index].start,
                        segments[*index].data.end,
                        replacement,
                    ));
                }
            }
            None => {
                let at = insertion(&segments, &classes, &cleared, Class::Xmp);
                splices.push((at, at, bytes));
            }
        }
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
            let at = insertion(&segments, &classes, &cleared, Class::Icc);
            splices.push((at, at, bytes));
        }
    }
    if let Some(data) = new_jfif {
        let mut bytes = vec![0xff, 0xe0];
        bytes.extend(
            u16::try_from(data.len() + 2)
                .expect("short JFIF")
                .to_be_bytes(),
        );
        bytes.extend(&data);
        match &jfif_segment {
            Some((index, _)) => {
                splices.push((segments[*index].start, segments[*index].data.end, bytes));
            }
            // a new JFIF segment goes first, after the start of image
            None => splices.push((2, 2, bytes)),
        }
    }
    if let Some(comment) = comment {
        // the new comment takes the first old one's place, else it follows the
        // APP segments
        let at = comments
            .first()
            .copied()
            .or_else(|| {
                segments
                    .iter()
                    .position(|part| !matches!(part.marker, 0xe0..=0xef))
            })
            .map_or(
                segments.last().expect("header ends at SOS or EOI").start,
                |index| segments[index].start,
            );
        splices.push((at, at, comment.map_or_else(Vec::new, comment_segments)));
        for &index in &comments {
            if !cleared[index] {
                splices.push((segments[index].start, segments[index].data.end, Vec::new()));
            }
        }
    }
    if clear_mpf {
        for index in &mpf_segments {
            let part = &segments[*index];
            splices.push((part.start, part.data.end, Vec::new()));
        }
    }
    splices.sort_by_key(|(start, end, _)| (*start, *end));
    // maker notes can point at a preview image in the trailer, which the
    // reference moves with them; this writer does not relocate them
    // shortcut: refused while EXIF has a maker note, until maker notes are written
    if trailer
        && !(clear_pos.is_some() && clear_trailer)
        && let Some((first, ..)) = exif_segments
            .iter()
            .map(|(first, _, bytes)| (*first, bytes))
            .chain(
                initial_exif_segments
                    .iter()
                    .map(|(first, bytes)| (*first, bytes)),
            )
            .find(|(_, bytes)| exif::has_maker_note(&bytes[EXIF_ID.len()..]))
        && splices.iter().any(|(start, end, bytes)| {
            *start > segments[first].start && end - start != bytes.len() as u64
        })
    {
        return Err(Error::UnsafeRewrite(
            "a trailer that maker notes may point into",
        ));
    }
    // AFCP points at its own data by file offset; the reference writes it
    // again wherever it lands
    let shift: i64 = splices
        .iter()
        .map(|(start, end, bytes)| bytes.len() as i64 - (end - start) as i64)
        .sum();
    let mut moved = 0i64;
    let mut trailer_applied = vec![false; iptc_edits.len()];
    let mut budget = crate::ReadOptions::default().max_metadata_bytes;
    // shortcut: what the trailer's EXIF and XMP changed is not reported,
    // so an edit only an MIE trailer takes counts as absent
    let trailer_edits = trailer::TrailerEdits {
        iptc: &iptc_edits,
        offset_minutes: options.iptc_time_offset_minutes,
        meta: Some(super::mie::MetaEdits {
            icc: new_icc.filter(|_| icc_applied.contains(&true)),
            exif: &exif_edits,
            options,
            density,
            xmp: &xmp_edits,
            xmp_edit_only: &edit_only,
            toolkit: &toolkit,
            trailing: Some("JPEG"),
        }),
        mie: &mie_plan,
        soft: &soft_plan,
    };
    for found in trailers.iter().rev() {
        if !found.needs_rewrite(&trailer_edits) {
            continue;
        }
        let old = crate::formats::blocks::bytes(input, found.start..found.end, &mut budget)?;
        let new_start = found
            .start
            .checked_add_signed(shift + moved)
            .ok_or(Error::InvalidJpeg("trailer offset"))?;
        let rebuilt = found.rebuild(
            &old,
            new_start,
            &trailer_edits,
            &mut trailer_applied,
            &mut report.warnings,
        )?;
        moved += rebuilt.len() as i64 - old.len() as i64;
        if rebuilt != old {
            splices.push((found.start, found.end, rebuilt));
        }
    }
    for ((_, outcome), applied) in routes
        .iter()
        .zip(&mut report.outcomes[active_offset..])
        .filter(|(family, _)| **family == Family::Iptc)
        .zip(trailer_applied)
    {
        if applied {
            *outcome = EditOutcome::Applied;
        }
    }
    for (index, applied) in mie_indices
        .iter()
        .zip(mie_plan.applied())
        .chain(soft_indices.iter().zip(soft_plan.applied()))
    {
        if applied {
            report.outcomes[active_offset + *index] = EditOutcome::Applied;
        }
    }
    if !report.changed() {
        input.rewind()?;
        io::copy(input, output)?;
        return Ok(report);
    }
    if blocked_oneplus {
        return Err(Error::UnsafeRewrite("Error rewriting OnePlus trailer"));
    }
    if let Some(index) = mpf_segments
        .first()
        .filter(|_| !clear_mpf && new_index.is_none())
        && let Some(splice) = relocate_mpf(
            input,
            &segments[*index],
            &splices,
            // images in a trailer that goes away are left as they are
            if clear_trailer { image_end } else { file_len },
        )?
    {
        splices.push(splice);
    }
    for (first, ..) in &exif_segments {
        relocate_decision_data(input, &segments[*first], &mut splices)?;
    }
    // rebuilt trailers were added after the sort
    splices.sort_by_key(|(start, _, _)| *start);

    if trailer && clear_trailer {
        splices.push((image_end, file_len, kept_tail));
    }
    if let Some(index) = new_index {
        let part = &segments[index];
        write_index(&mut splices, part, image_end, &gain_images, clear_trailer)?;
    }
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

/// Moves the MPF image offsets along with the images they point at, which
/// the reference does not do: its output loses the images once a segment
/// between the index and them changes size. Offsets that do not point at a
/// JPEG before `kept_end` are copied as they are, as the reference copies
/// them all. Returns the MPF segment to write when an offset changed.
fn relocate_mpf(
    input: &mut (impl Read + Seek),
    part: &Segment,
    splices: &[(u64, u64, Vec<u8>)],
    kept_end: u64,
) -> Result<Option<(u64, u64, Vec<u8>)>, Error> {
    let mut data = part.bytes(input)?;
    let Some((order, starts)) = data.get(4..).and_then(super::mpf::image_starts) else {
        return Ok(None);
    };
    // the offsets count from the TIFF header after `MPF\0`
    let header = part.data.start + 4;
    // where a byte that no splice replaces ends up
    let moved_to = |at: u64| {
        let shift: i64 = splices
            .iter()
            .filter(|(_, end, _)| *end <= at)
            .map(|(start, end, bytes)| bytes.len() as i64 - (end - start) as i64)
            .sum();
        at.checked_add_signed(shift)
            .ok_or(Error::InvalidJpeg("MPF image offset"))
    };
    let mut changed = false;
    for (field, start, length) in starts {
        let at = header + u64::from(start);
        let end = at + u64::from(length);
        let mut soi = [0; 2];
        let real = length >= 2 && end <= kept_end && {
            input.seek(SeekFrom::Start(at))?;
            input.read_exact(&mut soi)?;
            soi == [0xff, 0xd8]
        };
        if !real {
            continue;
        }
        if splices
            .iter()
            .any(|(splice_start, splice_end, _)| *splice_start < end && *splice_end > at)
        {
            return Err(Error::UnsafeRewrite("an edit inside an MPF image"));
        }
        let new = u32::try_from(moved_to(at)? - moved_to(header)?)
            .map_err(|_| Error::UnsafeRewrite("an MPF image moved out of reach"))?;
        if new != start {
            data[4 + field..4 + field + 4].copy_from_slice(&order.put32(new));
            changed = true;
        }
    }
    if !changed {
        return Ok(None);
    }
    let size = u16::try_from(data.len() + 2).expect("same size as the MPF segment");
    let mut segment = vec![0xff, part.marker];
    segment.extend(size.to_be_bytes());
    segment.extend(data);
    Ok(Some((part.start, part.data.end, segment)))
}

/// Writes the MPF index of the image and the gain maps kept after it over the
/// old index in `part`. The gain maps follow the image at once when the rest
/// of the trailer goes, and stay where they are when it stays.
fn write_index(
    splices: &mut Vec<(u64, u64, Vec<u8>)>,
    part: &Segment,
    image_end: u64,
    images: &[gain_map::Image],
    clear_trailer: bool,
) -> Result<(), Error> {
    let own = splices.len();
    splices.push((
        part.start,
        part.data.end,
        vec![0; gain_map::index_len(images.len())],
    ));
    // where a byte that no splice replaces ends up
    let moved_to = |at: u64| {
        let shift: i64 = splices
            .iter()
            .filter(|(_, end, _)| *end <= at)
            .map(|(start, end, bytes)| bytes.len() as i64 - (end - start) as i64)
            .sum();
        at.saturating_add_signed(shift)
    };
    let word = |value: u64| {
        u32::try_from(value).map_err(|_| Error::UnsafeRewrite("a gain map out of reach"))
    };
    // the offsets count from the TIFF header after the marker, length and `MPF\0`
    let header = moved_to(part.start) + 8;
    let primary = moved_to(image_end);
    let mut next = primary;
    let mut entries = Vec::with_capacity(images.len());
    for image in images {
        let at = if clear_trailer {
            next
        } else {
            moved_to(image.start)
        };
        let size = if clear_trailer {
            image.bytes.len() as u64
        } else {
            image.length
        };
        next += size;
        entries.push((image.attribute, word(size)?, word(at - header)?));
    }
    splices[own].2 = gain_map::index_segment(word(primary)?, &entries);
    splices.sort_by_key(|(start, _, _)| *start);
    Ok(())
}

/// Points Canon's OriginalDecisionDataOffset at its record again once the
/// record moves: the offset counts from the start of the file, and the record
/// moves with the maker note that holds it.
fn relocate_decision_data(
    input: &mut (impl Read + Seek),
    part: &Segment,
    splices: &mut Vec<(u64, u64, Vec<u8>)>,
) -> Result<(), Error> {
    // the entry of tag 0x83, int32u, one value, in either byte order
    let entries = [
        ([0x83, 0, 4, 0, 1, 0, 0, 0], false),
        ([0, 0x83, 0, 4, 0, 0, 0, 1], true),
    ];
    let find = |data: &[u8], needle: &[u8]| data.windows(needle.len()).position(|w| w == needle);
    let mut old = vec![0; (part.data.end - part.start) as usize];
    input.seek(SeekFrom::Start(part.start))?;
    input.read_exact(&mut old)?;
    let Some((entry, big, value)) = entries.iter().find_map(|&(entry, big)| {
        let value: [u8; 4] = *old.get(find(&old, &entry)? + 8..)?.first_chunk()?;
        Some((entry, big, value))
    }) else {
        return Ok(());
    };
    let offset = u64::from(if big {
        u32::from_be_bytes(value)
    } else {
        u32::from_le_bytes(value)
    });
    if !(part.start..part.data.end).contains(&offset) {
        return Ok(());
    }
    let Some(record) = crate::makernotes::decision_data(input, offset)?.ok() else {
        return Ok(());
    };
    let own = splices
        .iter()
        .position(|(start, end, _)| *start <= part.start && part.start < *end);
    let start = own.map_or(part.start, |own| splices[own].0);
    let shift: i64 = splices
        .iter()
        .filter(|(_, end, _)| *end <= start)
        .map(|(start, end, bytes)| bytes.len() as i64 - (end - start) as i64)
        .sum();
    let bytes = own.map_or(&old, |own| &splices[own].2);
    let (Some(at), Some(field)) = (find(bytes, &record), find(bytes, &entry)) else {
        return Ok(());
    };
    let new = start
        .checked_add_signed(shift)
        .and_then(|start| u32::try_from(start + at as u64).ok())
        .ok_or(Error::InvalidJpeg("original decision data offset"))?;
    if u64::from(new) == offset {
        return Ok(());
    }
    let mut bytes = bytes.clone();
    let new = if big {
        new.to_be_bytes()
    } else {
        new.to_le_bytes()
    };
    bytes[field + 8..field + 12].copy_from_slice(&new);
    match own {
        Some(own) => splices[own].2 = bytes,
        None => splices.push((part.start, part.data.end, bytes)),
    }
    Ok(())
}

/// Extended XMP of one GUID: the full size and the chunks by offset.
type Chunks<'a> = (u32, BTreeMap<u32, &'a [u8]>);

/// Joins the main XMP segments and the extended XMP their GUID names, as
/// the reference does before rewriting.
pub(crate) fn super_segment(
    main: &[(usize, Vec<u8>)],
    extended: &[(usize, Vec<u8>)],
    warnings: &mut Vec<String>,
) -> Result<Option<Vec<u8>>, Error> {
    if main.is_empty() && extended.is_empty() {
        return Ok(None);
    }
    let mut data = Vec::new();
    for (_, bytes) in main {
        data.extend_from_slice(&bytes[XMP_ID.len()..]);
    }
    let text = String::from_utf8_lossy(&data);
    let good = text.find(":HasExtendedXMP").and_then(|at| {
        let rest = text[at + 15..].trim_start();
        let rest = rest
            .strip_prefix('=')
            .map(|r| r.trim_start().trim_start_matches(['\'', '"']))
            .or_else(|| rest.strip_prefix('>'))?;
        let guid: String = rest
            .chars()
            .take_while(char::is_ascii_alphanumeric)
            .collect();
        (guid.len() == 32).then_some(guid)
    });
    let mut chunks: BTreeMap<&[u8], Chunks<'_>> = BTreeMap::new();
    for (_, bytes) in extended {
        let chunk = &bytes[XMP_EXTENSION_ID.len()..];
        if chunk.len() < 40 || !chunk[..32].iter().all(u8::is_ascii_alphanumeric) {
            return Err(Error::UnsafeRewrite("invalid extended XMP"));
        }
        let number = |at: usize| u32::from_be_bytes(chunk[at..at + 4].try_into().expect("4 bytes"));
        let entry = chunks
            .entry(&chunk[..32])
            .or_insert((number(32), Default::default()));
        if entry.0 != number(32) {
            return Err(Error::UnsafeRewrite("inconsistent extended XMP size"));
        }
        entry.1.insert(number(36), &chunk[40..]);
    }
    for (guid, (size, pieces)) in chunks {
        let guid = String::from_utf8_lossy(guid).into_owned();
        if good.as_deref() != Some(guid.as_str()) {
            warnings.push(format!("Ignored non-standard extended XMP (GUID {guid})"));
            continue;
        }
        let mut at = 0u32;
        let mut joined = Vec::new();
        while at < size {
            let Some(piece) = pieces.get(&at).filter(|piece| !piece.is_empty()) else {
                break;
            };
            joined.extend_from_slice(piece);
            at = at.saturating_add(u32::try_from(piece.len()).unwrap_or(u32::MAX));
        }
        if at != size {
            return Err(Error::UnsafeRewrite("incomplete extended XMP"));
        }
        data.extend(joined);
    }
    Ok(Some(data))
}

/// Extended XMP segments: the GUID, the full size and each chunk's offset.
fn extended_segments(guid: &str, data: &[u8]) -> Vec<u8> {
    let room = MAX_SEGMENT_DATA - 75;
    let mut out = Vec::new();
    for (index, chunk) in data.chunks(room).enumerate() {
        let size = u16::try_from(chunk.len() + 75 + 2).expect("chunk fits");
        out.extend([0xff, 0xe1]);
        out.extend(size.to_be_bytes());
        out.extend(XMP_EXTENSION_ID);
        out.extend(guid.as_bytes());
        out.extend(u32::try_from(data.len()).unwrap_or(u32::MAX).to_be_bytes());
        out.extend(
            u32::try_from(index * room)
                .unwrap_or(u32::MAX)
                .to_be_bytes(),
        );
        out.extend(chunk);
    }
    out
}

const JFIF_FIELDS: [&str; 3] = ["ResolutionUnit", "XResolution", "YResolution"];

fn jfif_field(selector: &TagSelector) -> Option<usize> {
    JFIF_FIELDS
        .iter()
        .position(|name| name.eq_ignore_ascii_case(&selector.name))
}

fn writes_jfif(selector: &TagSelector) -> bool {
    selector.group == Some(Group::Jfif) && jfif_field(selector).is_some()
}

/// An unqualified edit that EXIF takes and that also updates existing JFIF.
fn shadows_jfif(selector: &TagSelector) -> bool {
    selector.group.is_none() && jfif_field(selector).is_some()
}

/// Edits the density of the JFIF APP0 `data`, as the reference's binary
/// data writer does: the fields are mandatory, so deletes do nothing, and
/// a missing segment is created only by a `JFIF:` edit.
fn apply_jfif(
    data: Option<&[u8]>,
    edits: &[(&TagSelector, Option<&Value>)],
    may_create: bool,
    warnings: &mut Vec<String>,
) -> Result<(Option<Vec<u8>>, Vec<bool>), Error> {
    let mut applied = vec![false; edits.len()];
    // the reference refuses a value out of range before it looks at the file
    for (selector, value) in edits {
        if selector.group == Some(Group::Jfif)
            && jfif_field(selector) != Some(0)
            && let Some(value) = value
            && match value {
                Value::Text(text) => text.trim().parse::<f64>().ok(),
                other => other.as_f64(),
            }
            .is_some_and(|number| number > 65535.0)
        {
            return Err(Error::InvalidValue {
                tag: (*selector).clone(),
                reason: "Value above int16u maximum",
            });
        }
    }
    let creates = data.is_none()
        && edits
            .iter()
            .any(|(selector, value)| value.is_some() && selector.group == Some(Group::Jfif));
    if creates && !may_create {
        warnings.push("Not creating JFIF in JPEG with Adobe APP14".into());
        return Ok((None, applied));
    }
    let mut out = match data {
        Some(data) if data.len() >= 12 => data.to_vec(),
        Some(_) => return Ok((None, applied)),
        None if creates => b"JFIF\0\x01\x02\x01\0\x48\0\x48\0\0".to_vec(),
        None => return Ok((None, applied)),
    };
    for ((selector, value), applied) in edits.iter().zip(&mut applied) {
        let Some(value) = value else {
            continue;
        };
        let field = jfif_field(selector).expect("JFIF field");
        let number = match value {
            Value::Text(text) => text.trim().parse::<f64>().ok(),
            other => other.as_f64(),
        };
        if field == 0 {
            let unit = match value {
                Value::Text(text) if text.eq_ignore_ascii_case("None") => Some(0),
                Value::Text(text) if text.eq_ignore_ascii_case("inches") => Some(1),
                Value::Text(text) if text.eq_ignore_ascii_case("cm") => Some(2),
                Value::Unsigned(_) | Value::Signed(_) => number
                    .filter(|unit| (0.0..=255.0).contains(unit))
                    .map(|unit| unit as u8),
                _ => None,
            };
            if let Some(unit) = unit {
                out[7] = unit;
                *applied = true;
            }
            continue;
        }
        let Some(number) = number.filter(|number| number.fract() == 0.0 && *number >= 0.0) else {
            continue;
        };
        if number > 65535.0 {
            // an unqualified edit still goes to EXIF
            warnings.push(format!(
                "Value above int16u maximum for JFIF:{}",
                JFIF_FIELDS[field]
            ));
            continue;
        }
        let at = 6 + field * 2;
        out[at..at + 2].copy_from_slice(&(number as u16).to_be_bytes());
        *applied = true;
    }
    Ok((applied.contains(&true).then_some(out), applied))
}

fn selector_and_value(edit: &Edit) -> (&TagSelector, Option<&Value>) {
    match edit {
        Edit::Set(selector, value) => (selector, Some(value)),
        Edit::Remove(selector) => (selector, None),
        Edit::AddItems(..) | Edit::RemoveItems(..) => unreachable!("routed to IPTC"),
        Edit::ClearExif | Edit::ClearAll | Edit::ClearExcept(_) => unreachable!("routed to EXIF"),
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
        let cleared = [false; 4];
        assert_eq!(insertion(&segments, &classes, &cleared, Class::Exif), 12);
        assert_eq!(
            insertion(&segments, &classes, &cleared, Class::Photoshop),
            22
        );
        assert_eq!(insertion(&segments, &classes, &cleared, Class::Icc), 32);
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
