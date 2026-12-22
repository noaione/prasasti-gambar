//! TIFF files: the EXIF structure is the file, and IFD0 can hold XMP, IPTC,
//! Photoshop resources and an ICC profile.

use std::collections::HashSet;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::ops::Range;

use super::{blocks, jpeg::mie, jpeg::soft, jpeg::trailer, jumbf, leaf, plist};
use crate::{
    Diagnostic, Edit, EditOutcome, Error, Group, Metadata, ReadOptions, Tag, TagSelector, Value,
    WriteOptions, WriteReport, exif, icc, iptc, photoshop, xmp,
};

/// Whether `head` starts with a TIFF, BigTIFF, HD Photo or Panasonic RAW
/// header.
pub(crate) fn detect(head: &[u8]) -> bool {
    [
        &b"II\x2a\0"[..],
        b"MM\0\x2a",
        b"II\x2b\0",
        b"MM\0\x2b",
        b"II\xbc\0",
        b"II\xbc\x01",
        b"IIU\0",
        // Olympus ORF and DNG camera profiles
        b"IIRO",
        b"IIRS",
        b"MMOR",
        b"MMSR",
        b"IIRC",
        b"MMCR",
    ]
    .iter()
    .any(|signature| head.starts_with(signature))
}

/// The TIFF-based RAW formats the reference names from the file extension,
/// with their MIME types.
const RAW_TYPES: &[(&str, &str)] = &[
    ("3FR", "image/x-hasselblad-3fr"),
    ("ARW", "image/x-sony-arw"),
    ("CR2", "image/x-canon-cr2"),
    ("DCR", "image/x-kodak-dcr"),
    ("ERF", "image/x-epson-erf"),
    ("FFF", "image/x-hasselblad-fff"),
    ("GPR", "image/x-gopro-gpr"),
    ("IIQ", "image/x-raw"),
    ("K25", "image/x-kodak-k25"),
    ("KDC", "image/x-kodak-kdc"),
    ("MEF", "image/x-mamiya-mef"),
    ("MOS", "image/x-raw"),
    ("NEF", "image/x-nikon-nef"),
    ("NRW", "image/x-nikon-nrw"),
    ("PEF", "image/x-pentax-pef"),
    ("RW2", "image/x-panasonic-rw2"),
    ("RWL", "image/x-leica-rwl"),
    ("SR2", "image/x-sony-sr2"),
    ("SRF", "image/x-sony-srf"),
    ("SRW", "image/x-samsung-srw"),
];

/// The TIFF-based types the reference names from the header alone.
const HEADER_TYPES: &[(&str, &str)] = &[
    ("Canon 1D RAW", "image/x-raw"),
    ("DCP", "application/octet-stream"),
    ("ORF", "image/x-olympus-orf"),
    ("RAW", "image/x-raw"),
];

/// The reference's TIFF type for a file with this extension.
pub(crate) fn tiff_type(extension: Option<&str>) -> &'static str {
    extension
        .and_then(|extension| {
            RAW_TYPES
                .iter()
                .find(|(kind, _)| kind.eq_ignore_ascii_case(extension))
        })
        .map_or("TIFF", |(kind, _)| kind)
}

pub(crate) fn read(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
    extension: Option<&str>,
) -> Result<Metadata, Error> {
    let mut budget = options.max_metadata_bytes;
    let (tiff, len, end) = exif::open_tiff(input, &mut budget, tiff_type(extension), true)?;
    let mut output = Metadata::default();
    let kind = tiff.tiff_type.unwrap_or("TIFF");
    let (kind, mime) = if tiff.big {
        ("BTF", "image/x-tiff-big")
    } else if tiff.hdp_version.is_some() {
        ("HDP", "image/vnd.ms-photo")
    } else if tiff.ifd0_entry(0xc612).is_some() && kind != "GPR" {
        // the reference keeps GoPro's DNG-based GPR type
        ("DNG", "image/x-adobe-dng")
    } else if let Some(&(kind, mime)) = RAW_TYPES
        .iter()
        .chain(HEADER_TYPES)
        .find(|(raw, _)| *raw == kind)
    {
        (kind, mime)
    } else {
        ("TIFF", "image/tiff")
    };
    let extension = if kind == "Canon 1D RAW" {
        "TIF"
    } else {
        &kind[..3]
    };
    output.tags.extend([
        Tag::new(Group::File, "FileType", kind.into()),
        Tag::new(Group::File, "FileTypeExtension", extension.into()),
        Tag::new(Group::File, "MIMEType", mime.into()),
    ]);
    output.tags[1].display = Some(extension.to_ascii_lowercase());
    let (kept_tags, kept_diagnostics) = (output.tags.len(), output.diagnostics.len());
    let mut pieces = crate::makernotes::Pieces::default();
    let mut embedded = tiff.tags(0, &mut output, options, Some(&pieces));
    // values outside the directories (maker note data, the SR2 chain, which
    // learns each range from the last): load them and read again, a few
    // rounds at most
    for _ in 0..4 {
        let mut loaded = false;
        for (start, end) in pieces.wanted() {
            let size = (end - start) as u64;
            if end as u64 > len || size > budget {
                continue;
            }
            budget -= size;
            input.seek(SeekFrom::Start(start as u64))?;
            let mut bytes = vec![0; end - start];
            input.read_exact(&mut bytes)?;
            pieces.load(start, bytes);
            loaded = true;
        }
        if !loaded {
            break;
        }
        output.tags.truncate(kept_tags);
        output.diagnostics.truncate(kept_diagnostics);
        embedded = tiff.tags(0, &mut output, options, Some(&pieces));
    }
    // the entries the tolerant walk skipped
    exif::warn(&tiff, 0, &mut output);
    let mut warnings = Vec::new();
    let mut iptc_count = 0;
    let mut icc_count = 0;
    let mut standard_seen = false;
    let mut blocks = Vec::new();
    let mut documents = 0;
    for (id, directory, at, block) in embedded {
        let standard_iptc = id == 0x83bb && directory == Group::Ifd0 && !standard_seen;
        standard_seen |= standard_iptc;
        let mut found = Metadata::default();
        let messages = match id {
            0x8606 => leaf::extract(&block, tiff.order, &mut found, options.unknown_tags),
            // HasselbladXML, after four bytes of its own
            0xc519 => {
                let mut block = block;
                // a value that states more than the file holds is read as far
                // as it goes, as the reference does
                if block.is_empty()
                    && let Some((at, size)) = tiff.truncated_xml
                    && at < len
                    && let size = size.min((len - at).try_into().unwrap_or(usize::MAX))
                    && size as u64 <= budget
                {
                    budget -= size as u64;
                    input.seek(SeekFrom::Start(at))?;
                    block = vec![0; size];
                    input.read_exact(&mut block)?;
                }
                plist::extract(block.get(4..).unwrap_or_default(), &mut found);
                Vec::new()
            }
            // Content Credentials
            0xcd41 => {
                jumbf::extract_block(block, 0, &mut documents, &mut found, options);
                found
                    .diagnostics
                    .drain(..)
                    .map(|item| item.message)
                    .collect()
            }
            0x02bc => xmp::extract(&block, &mut found),
            0x83bb if block.is_empty() => vec!["[minor] Empty IPTC-NAA data".into()],
            0x83bb if standard_iptc => {
                let current = photoshop::hex(&photoshop::md5(&block));
                found
                    .tags
                    .push(Tag::new(Group::File, "CurrentIPTCDigest", current.into()));
                iptc::extract(&block, &mut found, options.unknown_tags)
            }
            // AFCP_IPTC, which Hasselblad writes as well as IPTC-NAA
            0x83bb | 0x8568 => {
                iptc::extract_numbered(&block, &mut found, &mut iptc_count, options.unknown_tags)
            }
            0x8649 => photoshop::extract_tiff(
                &block,
                &mut iptc_count,
                &mut icc_count,
                &mut found,
                options,
            ),
            _ => icc::extract_numbered(&block, &mut icc_count, &mut found, options.unknown_tags),
        };
        warnings.extend(messages);
        blocks.push((at, found.tags));
    }
    // Insert each block at its IFD entry, starting with the last position.
    for (at, tags) in blocks.into_iter().rev() {
        output.tags.splice(at..at, tags);
    }
    let digest = |group, name| output.get(&TagSelector::qualified(group, name));
    if let Some(current) = digest(Group::File, "CurrentIPTCDigest")
        && let Some(stored) = digest(Group::Photoshop, "IPTCDigest")
        && stored.value() != current.value()
    {
        warnings.push(photoshop::STALE_IPTC_DIGEST.into());
    }
    // the reference identifies trailers after every TIFF-based file
    if let Some(end) = tiff.image_end(end).filter(|&end| end <= len) {
        let trailers = trailer::scan(input, end, len, false)?;
        warnings.extend(trailer::extract(
            input,
            &trailers,
            &mut output,
            &mut iptc_count,
            &mut budget,
            options,
        )?);
    }
    // The last occurrence of a tag in the same XMP namespace or ICC profile is preferred.
    if kind == "TIFF" {
        let mut seen_xmp = HashSet::new();
        let mut seen_icc = HashSet::new();
        for tag in output.tags.iter_mut().rev() {
            let duplicate = (tag.group == Group::Xmp
                && !seen_xmp.insert((tag.location().to_owned(), tag.name().to_owned())))
                || (matches!(
                    tag.group,
                    Group::IccProfile
                        | Group::IccHeader
                        | Group::IccView
                        | Group::IccMeas
                        | Group::IccChrm
                        | Group::IccCicp
                        | Group::IccClrt
                        | Group::IccMeta
                ) && !seen_icc.insert((tag.group, tag.name().to_owned())));
            if duplicate {
                tag.priority = 0;
            }
        }
    }
    output
        .diagnostics
        .extend(warnings.into_iter().map(|message| Diagnostic {
            location: None,
            offset: 0,
            message,
        }));
    exif::composites(&mut output);
    Ok(output)
}

/// Rewrites a TIFF file the way the reference does: the directories and
/// their values first, then each page's image strips or tiles in order.
/// The reference uses the filename to distinguish aliases of the HD Photo signature.
pub(crate) fn photo_alias(output: &mut Metadata, extension: &str) {
    let (kind, mime) = if extension.eq_ignore_ascii_case("jxr") {
        ("JXR", "image/jxr")
    } else if extension.eq_ignore_ascii_case("wdp") {
        ("WDP", "image/vnd.ms-photo")
    } else {
        return;
    };
    if output.tags.first().is_some_and(|tag| {
        tag.group == Group::File && tag.name() == "FileType" && tag.value() == &Value::from("HDP")
    }) {
        output.tags[0] = Tag::new(Group::File, "FileType", kind.into());
        output.tags[1] = Tag::new(Group::File, "FileTypeExtension", kind.into());
        output.tags[1].display = Some(kind.to_ascii_lowercase());
        output.tags[2] = Tag::new(Group::File, "MIMEType", mime.into());
    }
}

pub(crate) fn rewrite(
    input: &mut (impl Read + Seek),
    output: &mut impl Write,
    edits: &[Edit],
    options: &WriteOptions,
) -> Result<WriteReport, Error> {
    rewrite_forced(input, output, edits, options, false)
}

/// [`rewrite`] that, with `force`, writes the TIFF structure again even
/// when no edit applies, as the reference's `WriteTIFF` does for an
/// embedded TIFF such as a DOS EPS preview.
pub(crate) fn rewrite_forced(
    input: &mut (impl Read + Seek),
    output: &mut impl Write,
    edits: &[Edit],
    options: &WriteOptions,
    force: bool,
) -> Result<WriteReport, Error> {
    rewrite_source(input, output, edits, options, force, None)
}

/// The MRW TIFF segment is already buffered, including out-of-note previews.
pub(super) fn rewrite_ttw(
    source: &[u8],
    output: &mut impl Write,
    edits: &[Edit],
    options: &WriteOptions,
) -> Result<WriteReport, Error> {
    rewrite_source(
        &mut io::Cursor::new(source),
        output,
        edits,
        options,
        false,
        Some(source),
    )
}

fn rewrite_source(
    input: &mut (impl Read + Seek),
    output: &mut impl Write,
    edits: &[Edit],
    options: &WriteOptions,
    force: bool,
    source: Option<&[u8]>,
) -> Result<WriteReport, Error> {
    let mut budget = ReadOptions::default().max_metadata_bytes;
    let (mut tiff, len, mut tiff_end) = exif::open_tiff(input, &mut budget, "TIFF", false)?;
    // shortcut: a Panasonic RAW file keeps its own header, fixed raw data
    // offset and a JpgFromRaw with full EXIF; port WriteJpgFromRaw and
    // PatchRawDataOffset to rewrite one
    if matches!(tiff.tiff_type, Some("RW2" | "RWL" | "RAW")) {
        return Err(Error::UnsafeRewrite(
            "Panasonic RAW files are not rewritten yet",
        ));
    }
    // shortcut: the writer emits a plain TIFF header, which would turn these
    // into TIFF files; port their headers and write policies to rewrite them
    if matches!(tiff.tiff_type, Some("ORF" | "DCP" | "Canon 1D RAW")) {
        return Err(Error::UnsafeRewrite(
            "Olympus ORF, DNG profile and Canon 1D RAW files are not rewritten yet",
        ));
    }
    let clear_pos = edits.iter().rposition(Edit::is_clear_all);
    let active_offset = clear_pos.map_or(0, |pos| pos + 1);
    let mut exif_edits = Vec::new();
    let mut xmp_edits = Vec::new();
    let mut xmp_edit_only = Vec::new();
    let mut iptc_edits = Vec::new();
    let mut digest_edits = Vec::new();
    let mut icc_edits = Vec::new();
    let mut outcomes = vec![EditOutcome::Absent; edits.len()];
    let mut exif_positions = Vec::new();
    if let Some(pos) = clear_pos {
        exif_positions.push(pos);
        exif_edits.push(Edit::ClearExif);
    }
    // MIE trailers take their own tags and the unqualified names of others
    let mie_indices: Vec<usize> = (active_offset..edits.len())
        .filter(|index| mie::takes(&edits[*index]))
        .collect();
    let mie_edits: Vec<&Edit> = mie_indices.iter().map(|index| &edits[*index]).collect();
    let mie_secondary: Vec<bool> = mie_edits
        .iter()
        .map(|edit| {
            edit.selector().is_some_and(|selector| {
                selector.group.is_none()
                    && (exif::writes(selector)
                        || iptc::writes(selector)
                        || photoshop::writes_resource(selector)
                        || icc::writes(selector)
                        || xmp::writes(selector))
            })
        })
        .collect();
    let mie_plan = mie::plan(&mie_edits, &mie_secondary)?;
    // FotoStation and PhotoMechanic trailers edit their soft-edit tags
    let soft_indices: Vec<usize> = (active_offset..edits.len())
        .filter(|index| soft::takes(&edits[*index]))
        .collect();
    let soft_edits: Vec<&Edit> = soft_indices.iter().map(|index| &edits[*index]).collect();
    let soft_secondary: Vec<bool> = soft_edits
        .iter()
        .map(|edit| {
            edit.selector().is_some_and(|selector| {
                selector.group.is_none()
                    && (exif::writes(selector)
                        || iptc::writes(selector)
                        || photoshop::writes_resource(selector)
                        || icc::writes(selector)
                        || xmp::writes(selector)
                        || mie::writes(selector))
            })
        })
        .collect();
    let soft_plan = soft::plan(&soft_edits, &soft_secondary)?;
    // the reference deletes the JUMBF of a TIFF file, unlike its other blocks
    let jumbf_removals: Vec<usize> = (0..edits.len())
        .filter(|&index| {
            Some(index) == clear_pos && !edits[index].keeps_block(crate::KeepBlock::Jumbf)
                || index >= active_offset && jumbf::removes_all(&edits[index])
        })
        .collect();
    for (index, edit) in edits.iter().enumerate() {
        if edit.is_clear_all()
            || jumbf::removes_all(edit)
            || is_clear_trailer(edit)
            || edit.selector().is_some_and(|selector| {
                selector.group == Some(Group::Mie) || selector.group.is_some() && soft::takes(edit)
            })
        {
            continue;
        }
        let active = index >= active_offset;
        let (selector, value) = match edit {
            Edit::Set(selector, value) => (selector, Some(value)),
            Edit::Remove(selector) => (selector, None),
            Edit::AddItems(selector, value) | Edit::RemoveItems(selector, value) => {
                if exif::writes(selector) {
                    if active {
                        exif_positions.push(index);
                        exif_edits.push(edit.clone());
                    }
                    if xmp::shadows(selector) && active {
                        xmp_edits.push((index, (selector, Some(value))));
                        xmp_edit_only.push(!exif::avoided(selector));
                    }
                } else if iptc::writes(selector) {
                    if active {
                        iptc_edits.push((index, edit));
                    }
                    if xmp::shadows(selector) && active {
                        xmp_edits.push((index, (selector, Some(value))));
                        xmp_edit_only.push(!exif::avoided(selector));
                    }
                } else if xmp::writes(selector) {
                    if active {
                        xmp_edits.push((index, (selector, Some(value))));
                        xmp_edit_only.push(exif::outranks_xmp(selector));
                    }
                } else if !mie::writes(selector) && !soft::writes(selector) {
                    return Err(Error::UnsupportedTag(selector.clone()));
                }
                continue;
            }
            Edit::ClearExif => {
                if active {
                    exif_positions.push(index);
                    exif_edits.push(edit.clone());
                }
                continue;
            }
            Edit::ClearAll | Edit::ClearExcept(_) => unreachable!("handled above"),
        };
        let shared = exif::writes(selector) || iptc::writes(selector);
        if shared && xmp::shadows(selector) && active {
            xmp_edits.push((index, (selector, value)));
            xmp_edit_only.push(!exif::avoided(selector));
        }
        if exif::writes(selector) {
            if active {
                exif_positions.push(index);
                exif_edits.push(edit.clone());
                if photoshop::shadows_resource(selector) {
                    digest_edits.push((index, (selector, value)));
                }
            }
        } else if iptc::writes(selector) {
            if active {
                iptc_edits.push((index, edit));
            }
        } else if photoshop::writes_resource(selector) {
            if active {
                digest_edits.push((index, (selector, value)));
            }
        } else if icc::writes(selector) {
            if active {
                icc_edits.push((index, (selector, value)));
            }
        } else if xmp::writes(selector) {
            if active {
                xmp_edits.push((index, (selector, value)));
                xmp_edit_only.push(exif::outranks_xmp(selector));
            }
        } else if !mie::writes(selector) && !soft::writes(selector) {
            return Err(Error::UnsupportedTag(selector.clone()));
        }
    }
    let keep_xmp = clear_pos.is_some_and(|pos| edits[pos].keeps_block(crate::KeepBlock::Xmp));
    let keep_iptc = clear_pos.is_some_and(|pos| edits[pos].keeps_block(crate::KeepBlock::Iptc));
    let keep_photoshop =
        clear_pos.is_some_and(|pos| edits[pos].keeps_block(crate::KeepBlock::Photoshop));
    let keep_icc = clear_pos.is_some_and(|pos| edits[pos].keeps_block(crate::KeepBlock::Icc));
    let mut raw = Vec::new();
    let mut warnings = Vec::new();
    let mut cleared_blocks = false;
    let toolkit = xmp::toolkit(options);
    let xmp_selected: Vec<&Edit> = xmp_edits.iter().map(|(index, _)| &edits[*index]).collect();
    if !xmp_edits.is_empty() {
        let existing = if clear_pos.is_some() && !keep_xmp {
            None
        } else {
            tiff.ifd0_entry(0x02bc)
        };
        if clear_pos.is_some() && !keep_xmp && tiff.ifd0_entry(0x02bc).is_some() {
            cleared_blocks = true;
            raw.push((0x02bc, exif::Kind::Byte, None));
        }
        let (packet, applied) = xmp::apply(
            existing,
            &xmp_selected,
            &xmp_edit_only,
            &toolkit,
            if tiff.has_nested_tiff_blocks() {
                xmp::Carrier::Tiff
            } else {
                xmp::Carrier::Embedded
            },
            &mut warnings,
        )?;
        if let Some(packet) = packet {
            let packet = Some(packet.packet).filter(|packet| !packet.is_empty());
            raw.retain(|(id, ..)| *id != 0x02bc);
            raw.push((0x02bc, exif::Kind::Byte, packet));
        }
        save_outcomes(&mut outcomes, &xmp_edits, applied);
    } else if clear_pos.is_some() && !keep_xmp && tiff.ifd0_entry(0x02bc).is_some() {
        cleared_blocks = true;
        raw.push((0x02bc, exif::Kind::Byte, None));
    }
    let raw_iptc = tiff.ifd0_entry(0x83bb);
    let raw_irb = tiff.ifd0_entry(0x8649);
    let original_iptc = if clear_pos.is_some() && !keep_iptc {
        None
    } else {
        raw_iptc
    };
    let original_irb = if clear_pos.is_some() && !keep_photoshop {
        None
    } else {
        raw_irb
    };
    let iptc_selected: Vec<&Edit> = iptc_edits.iter().map(|(_, edit)| *edit).collect();
    let mut new_iptc = None;
    let mut new_irb = None;
    if !iptc_edits.is_empty() {
        let (block, applied) = iptc::apply(
            original_iptc,
            &iptc_selected,
            options.iptc_time_offset_minutes,
            &mut warnings,
        )?;
        if let Some(mut block) = block {
            // Photoshop and Nikon expect the field type to be LONG.
            block.resize(block.len().next_multiple_of(4), 0);
            new_iptc = Some(block);
        }
        save_outcomes(&mut outcomes, &iptc_edits, applied);
    }
    if let Some(irb) = original_irb
        && (!iptc_selected.is_empty() || !xmp_selected.is_empty())
    {
        let edited = photoshop::edit_tiff_resources(
            irb,
            &iptc_selected,
            options.iptc_time_offset_minutes,
            &xmp_selected,
            &xmp_edit_only,
            &toolkit,
            &mut warnings,
        )?;
        new_irb = edited.bytes;
        save_outcomes(&mut outcomes, &iptc_edits, edited.iptc);
        save_outcomes(&mut outcomes, &xmp_edits, edited.xmp);
    }
    if !digest_edits.is_empty() {
        let (digested, applied) = photoshop::apply_resources(
            new_irb.as_deref().or(original_irb).unwrap_or_default(),
            &values(&digest_edits),
            original_iptc,
            new_iptc.as_deref().or(original_iptc),
        )?;
        if digested.is_some() {
            new_irb = digested;
        }
        save_outcomes(&mut outcomes, &digest_edits, applied);
    }
    if let Some(block) = new_iptc {
        raw.push((
            0x83bb,
            exif::Kind::Long,
            Some(block).filter(|bytes| !bytes.is_empty()),
        ));
    } else if clear_pos.is_some() && !keep_iptc && raw_iptc.is_some() {
        cleared_blocks = true;
        raw.push((0x83bb, exif::Kind::Long, None));
    }
    if let Some(irb) = new_irb {
        raw.push((
            0x8649,
            tiff.ifd0_kind(0x8649).unwrap_or(exif::Kind::Byte),
            Some(irb).filter(|bytes| !bytes.is_empty()),
        ));
    } else if clear_pos.is_some() && !keep_photoshop && !keep_iptc && raw_irb.is_some() {
        cleared_blocks = true;
        raw.push((
            0x8649,
            tiff.ifd0_kind(0x8649).unwrap_or(exif::Kind::Byte),
            None,
        ));
    }
    let mut icc_meta = None;
    let mut icc_deleted_warned = false;
    if !icc_edits.is_empty() {
        let present = if clear_pos.is_some() && !keep_icc {
            false
        } else {
            tiff.ifd0_entry(0x8773).is_some()
        };
        let (replacement, applied) = icc::apply(present, values(&icc_edits))?;
        if applied.contains(&true)
            && let Some(replacement) = replacement
        {
            icc_meta = Some(replacement);
            if replacement.is_none() {
                icc_deleted_warned = true;
                warnings.push(icc::DELETED_WARNING.to_owned());
            }
            raw.push((
                0x8773,
                exif::Kind::Undefined,
                replacement.map(<[u8]>::to_vec),
            ));
        } else if clear_pos.is_some() && !keep_icc && tiff.ifd0_entry(0x8773).is_some() {
            cleared_blocks = true;
            icc_deleted_warned = true;
            warnings.push(icc::DELETED_WARNING.to_owned());
            raw.push((0x8773, exif::Kind::Undefined, None));
        }
        save_outcomes(&mut outcomes, &icc_edits, applied);
    } else if clear_pos.is_some() && !keep_icc && tiff.ifd0_entry(0x8773).is_some() {
        cleared_blocks = true;
        icc_deleted_warned = true;
        warnings.push(icc::DELETED_WARNING.to_owned());
        raw.push((0x8773, exif::Kind::Undefined, None));
    }
    if !jumbf_removals.is_empty() && tiff.ifd0_entry(0xcd41).is_some() {
        raw.push((0xcd41, exif::Kind::Undefined, None));
        for &index in &jumbf_removals {
            outcomes[index] = EditOutcome::Applied;
        }
    }
    if clear_pos.is_some() && tiff.ifd0_entry(0xcea1).is_some() {
        raw.push((0xcea1, exif::Kind::Ascii, None));
        cleared_blocks = true;
    }
    if let Some(pos) = clear_pos
        && cleared_blocks
    {
        outcomes[pos] = EditOutcome::Applied;
    }
    let clear_trailer = clear_pos
        .is_some_and(|pos| !edits[pos].keeps_block(crate::KeepBlock::Trailer))
        || edits.iter().any(is_clear_trailer);
    let mut has_image_end = false;
    let (trailers, blocked_oneplus) = if source.is_none()
        && tiff.tiff_type == Some("TIFF")
        && !tiff.big
        && tiff.hdp_version.is_none()
        && tiff.ifd0_entry(0xc612).is_none()
        && let Some(end) = tiff.image_end(tiff_end).filter(|&end| end <= len)
    {
        tiff_end = end;
        has_image_end = true;
        if clear_trailer {
            (Vec::new(), false)
        } else {
            trailer::for_writing(trailer::scan(input, end, len, true)?)
        }
    } else {
        (Vec::new(), false)
    };
    let hd_photo = tiff.hdp_version.is_some();
    let nested_clear =
        clear_pos.is_some() && (!keep_xmp || !keep_iptc || !keep_photoshop || !keep_icc);
    let mut nested_cleared = false;
    let nested_changed = if !nested_clear
        && xmp_selected.is_empty()
        && iptc_selected.is_empty()
        && icc_edits.is_empty()
    {
        false
    } else {
        tiff.edit_nested_tiff_blocks(|path, id, kind, contents| match id {
            0x02bc if clear_pos.is_some() && !keep_xmp => {
                nested_cleared = true;
                Ok(Some((kind, Vec::new())))
            }
            // only IFD0 is a standard place for XMP, and the reference edits
            // no other
            0x02bc if !xmp_selected.is_empty() => {
                let warning = format!("Not editing non-standard XMP at TIFF-{path}-XMP");
                if !warnings.contains(&warning) {
                    warnings.push(warning);
                }
                Ok(None)
            }
            0x83bb if clear_pos.is_some() && !keep_iptc && iptc_selected.is_empty() => {
                nested_cleared = true;
                Ok(Some((kind, Vec::new())))
            }
            0x83bb if !iptc_selected.is_empty() => {
                if clear_pos.is_some() && !keep_iptc {
                    nested_cleared = true;
                }
                let (replacement, applied) = iptc::apply(
                    if clear_pos.is_some() && !keep_iptc {
                        None
                    } else {
                        Some(contents)
                    },
                    &iptc_selected,
                    options.iptc_time_offset_minutes,
                    &mut warnings,
                )?;
                save_outcomes(&mut outcomes, &iptc_edits, applied);
                let Some(mut replacement) = replacement else {
                    return Ok((clear_pos.is_some() && !keep_iptc).then(|| (kind, Vec::new())));
                };
                replacement.resize(replacement.len().next_multiple_of(kind.width()), 0);
                Ok(Some((kind, replacement)))
            }
            0x8649
                if clear_pos.is_some()
                    && !keep_photoshop
                    && !keep_iptc
                    && iptc_selected.is_empty()
                    && xmp_selected.is_empty() =>
            {
                nested_cleared = true;
                Ok(Some((kind, Vec::new())))
            }
            0x8649 if !iptc_selected.is_empty() || !xmp_selected.is_empty() => {
                if clear_pos.is_some() && !keep_photoshop && !keep_iptc {
                    nested_cleared = true;
                    return Ok(Some((kind, Vec::new())));
                }
                let edited = photoshop::edit_tiff_resources(
                    contents,
                    &iptc_selected,
                    options.iptc_time_offset_minutes,
                    &xmp_selected,
                    &xmp_edit_only,
                    &toolkit,
                    &mut warnings,
                )?;
                save_outcomes(&mut outcomes, &iptc_edits, edited.iptc);
                save_outcomes(&mut outcomes, &xmp_edits, edited.xmp);
                Ok(edited.bytes.map(|bytes| (kind, bytes)))
            }
            0x8773 if clear_pos.is_some() && !keep_icc && icc_edits.is_empty() => {
                nested_cleared = true;
                if !icc_deleted_warned {
                    icc_deleted_warned = true;
                    warnings.push(icc::DELETED_WARNING.to_owned());
                }
                Ok(Some((kind, Vec::new())))
            }
            0x8773 if !icc_edits.is_empty() => {
                let (replacement, applied) =
                    icc::apply(!(clear_pos.is_some() && !keep_icc), values(&icc_edits))?;
                let changed = applied.contains(&true);
                save_outcomes(&mut outcomes, &icc_edits, applied);
                if changed && let Some(replacement) = replacement {
                    icc_meta = Some(replacement);
                    if replacement.is_none() && !icc_deleted_warned {
                        icc_deleted_warned = true;
                        warnings.push(icc::DELETED_WARNING.to_owned());
                    }
                    return Ok(Some((
                        kind,
                        replacement.map(<[u8]>::to_vec).unwrap_or_default(),
                    )));
                }
                if clear_pos.is_some() && !keep_icc {
                    nested_cleared = true;
                    if !icc_deleted_warned {
                        icc_deleted_warned = true;
                        warnings.push(icc::DELETED_WARNING.to_owned());
                    }
                    return Ok(Some((kind, Vec::new())));
                }
                Ok(None)
            }
            _ => Ok(None),
        })?
    };
    if let Some(pos) = clear_pos
        && nested_cleared
    {
        outcomes[pos] = EditOutcome::Applied;
    }
    let (file, exif_report) = exif::apply_file(
        tiff,
        &exif_edits,
        &raw,
        nested_changed || force,
        options,
        source,
    )?;
    for (index, outcome) in exif_positions.into_iter().zip(exif_report.outcomes()) {
        // the edit may already have applied to the XMP copy
        if *outcome == EditOutcome::Applied {
            outcomes[index] = *outcome;
        }
    }
    let mut report = WriteReport { outcomes, warnings };
    let mut deleting_trailer = false;
    if clear_trailer && has_image_end {
        let mut extra_start = tiff_end;
        // alignment: ExifTool ignores a single trailing zero byte that pads
        // an odd-length image block when checking whether a trailer exists.
        if extra_start < len && !extra_start.is_multiple_of(2) {
            let mut byte = [0];
            input.seek(SeekFrom::Start(extra_start))?;
            input.read_exact(&mut byte)?;
            if byte[0] == 0 {
                extra_start += 1;
            }
        }
        if extra_start < len {
            deleting_trailer = true;
            if let Some(pos) = clear_pos
                && !edits[pos].keeps_block(crate::KeepBlock::Trailer)
            {
                report.outcomes[pos] = EditOutcome::Applied;
            }
            for (index, edit) in edits.iter().enumerate() {
                if index >= active_offset && is_clear_trailer(edit) {
                    report.outcomes[index] = EditOutcome::Applied;
                }
            }
        }
    }
    if file.is_none()
        && !deleting_trailer
        && (iptc_edits.is_empty() && mie_plan.is_empty() && soft_plan.is_empty()
            || trailers.is_empty())
    {
        copy(input, output, 0, len)?;
        return Ok(report);
    }
    let first = trailers.last().map_or(len, |found| found.start);
    let mut offset = tiff_end;
    let mut pieces = Vec::new();
    let mut header = None;
    if let Some(file) = file {
        let mut bytes = file.bytes;
        offset = bytes.len() as u64;
        for (at, kind, starts, sizes) in &file.image {
            for (index, (&start, &size)) in starts.iter().zip(sizes).enumerate() {
                if start.checked_add(size).is_none_or(|end| end > first) {
                    return Err(Error::InvalidExif("image data outside the file"));
                }
                let pad = !offset.is_multiple_of(2);
                offset = offset
                    .checked_add(u64::from(pad))
                    .ok_or(Error::LimitExceeded("TIFF file bytes"))?;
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
                offset = offset
                    .checked_add(size)
                    .ok_or(Error::LimitExceeded("TIFF file bytes"))?;
                pieces.push((start, size, pad));
                tiff_end = tiff_end.max(start + size);
            }
        }
        header = Some(bytes);
    }
    // MRW TTW has no TIFF trailer. Its referenced preview is written
    // with the maker note and any leftover bytes in the old TTW are dropped.
    let prefix = if deleting_trailer || source.is_some() {
        len..len
    } else {
        trailer_prefix(input, tiff_end, first)?
    };
    // The reference word-aligns HD Photo image data and the start of TIFF trailers.
    let pad_image = (hd_photo && header.is_some() || !trailers.is_empty() || deleting_trailer)
        && !offset.is_multiple_of(2);
    offset = offset
        .checked_add(u64::from(pad_image))
        .and_then(|offset| offset.checked_add(prefix.end - prefix.start))
        .ok_or(Error::LimitExceeded("TIFF file bytes"))?;

    let selected: Vec<_> = iptc_edits.iter().map(|(_, edit)| *edit).collect();
    let mut applied = vec![false; selected.len()];
    let mut replacements = Vec::new();
    let trailer_edits = trailer::TrailerEdits {
        iptc: &selected,
        offset_minutes: options.iptc_time_offset_minutes,
        meta: Some(mie::MetaEdits {
            icc: icc_meta,
            exif: &exif_edits,
            options,
            density: None,
            xmp: &xmp_selected,
            xmp_edit_only: &xmp_edit_only,
            toolkit: &toolkit,
            trailing: Some("TIFF"),
        }),
        mie: &mie_plan,
        soft: &soft_plan,
    };
    for found in trailers.iter().rev() {
        let range = found.start..found.end;
        let original_len = range.end - range.start;
        let change = if found.needs_rewrite(&trailer_edits) {
            let data = blocks::bytes(input, range.clone(), &mut budget)?;
            Some(found.rebuild(
                &data,
                offset,
                &trailer_edits,
                &mut applied,
                &mut report.warnings,
            )?)
        } else {
            None
        };
        offset = offset
            .checked_add(
                change
                    .as_ref()
                    .map_or(original_len, |bytes| bytes.len() as u64),
            )
            .ok_or(Error::LimitExceeded("TIFF file bytes"))?;
        replacements.push((range, change));
    }
    for ((index, _), applied) in iptc_edits.into_iter().zip(applied) {
        if applied {
            report.outcomes[index] = EditOutcome::Applied;
        }
    }
    for (index, applied) in mie_indices
        .iter()
        .zip(mie_plan.applied())
        .chain(soft_indices.iter().zip(soft_plan.applied()))
    {
        if applied {
            report.outcomes[*index] = EditOutcome::Applied;
        }
    }
    if !report.changed() && !force {
        copy(input, output, 0, len)?;
        return Ok(report);
    }
    if blocked_oneplus {
        return Err(Error::UnsafeRewrite("Error rewriting OnePlus trailer"));
    }

    if let Some(bytes) = header {
        output.write_all(&bytes)?;
    } else {
        copy(input, output, 0, tiff_end)?;
    }
    for (start, size, pad) in pieces {
        if pad {
            output.write_all(&[0])?;
        }
        copy(input, output, start, size)?;
    }
    if pad_image {
        output.write_all(&[0])?;
    }
    copy(input, output, prefix.start, prefix.end - prefix.start)?;
    for (range, changes) in replacements {
        if let Some(bytes) = changes {
            output.write_all(&bytes)?;
        } else {
            copy(input, output, range.start, range.end - range.start)?;
        }
    }
    Ok(report)
}

/// The reference keeps unknown data after the TIFF structure when it holds
/// anything but zero bytes, skipping one zero byte that pads an odd end.
fn trailer_prefix(
    input: &mut (impl Read + Seek),
    start: u64,
    len: u64,
) -> Result<Range<u64>, Error> {
    let mut start = start;
    if start % 2 == 1 && start < len {
        let mut byte = [0];
        input.seek(SeekFrom::Start(start))?;
        input.read_exact(&mut byte)?;
        start += u64::from(byte[0] == 0);
    }
    if start >= len {
        return Ok(len..len);
    }
    input.seek(SeekFrom::Start(start))?;
    let mut chunk = vec![0; 64 * 1024];
    let mut left = len - start;
    while left > 0 {
        let size = chunk.len().min(usize::try_from(left).unwrap_or(usize::MAX));
        input.read_exact(&mut chunk[..size])?;
        if chunk[..size].iter().any(|&byte| byte != 0) {
            return Ok(start..len);
        }
        left -= size as u64;
    }
    Ok(len..len)
}

fn is_clear_trailer(edit: &Edit) -> bool {
    matches!(edit, Edit::Remove(selector)
        if selector.group == Some(Group::Trailer) && selector.name.eq_ignore_ascii_case("All"))
}

fn copy(
    input: &mut (impl Read + Seek),
    output: &mut impl Write,
    start: u64,
    size: u64,
) -> Result<(), Error> {
    input.seek(SeekFrom::Start(start))?;
    if io::copy(&mut input.take(size), output)? != size {
        return Err(Error::InvalidExif("truncated TIFF input"));
    }
    Ok(())
}

type IndexedEdit<'a> = (usize, (&'a TagSelector, Option<&'a Value>));

fn values<'a>(edits: &[IndexedEdit<'a>]) -> Vec<(&'a TagSelector, Option<&'a Value>)> {
    edits.iter().map(|(_, edit)| *edit).collect()
}

fn save_outcomes<T>(outcomes: &mut [EditOutcome], edits: &[(usize, T)], applied: Vec<bool>) {
    for ((index, _), applied) in edits.iter().zip(applied) {
        if applied {
            outcomes[*index] = EditOutcome::Applied;
        }
    }
}
