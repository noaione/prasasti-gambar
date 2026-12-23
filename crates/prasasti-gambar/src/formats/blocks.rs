//! Shared metadata blocks used by chunk and box carriers.

use flate2::{Compression, read::ZlibDecoder, write::ZlibEncoder};
use std::io::{Read, Seek, SeekFrom, Write};
use std::ops::Range;
use std::sync::LazyLock;

use regex::Regex;

use super::{jumbf, leaf, plist};

use crate::{
    ByteOrder, Diagnostic, Edit, EditOutcome, Error, Group, Metadata, ReadOptions, Tag,
    WriteOptions, WriteReport, exif, icc, iptc, photoshop, xmp,
};

pub(super) fn file(kind: &str, extension: &str, mime: &str) -> Metadata {
    let mut output = Metadata::default();
    output.tags.extend([
        Tag::new(Group::File, "FileType", kind.into()),
        Tag::new(Group::File, "FileTypeExtension", extension.into()),
        Tag::new(Group::File, "MIMEType", mime.into()),
    ]);
    output.tags[1].display = Some(extension.to_ascii_lowercase());
    output
}

pub(super) fn bytes(
    input: &mut (impl Read + Seek),
    range: Range<u64>,
    budget: &mut u64,
) -> Result<Vec<u8>, Error> {
    let size = range.end - range.start;
    *budget = budget
        .checked_sub(size)
        .ok_or(Error::LimitExceeded("metadata bytes"))?;
    let mut bytes =
        vec![0; usize::try_from(size).map_err(|_| Error::LimitExceeded("metadata bytes"))?];
    input.seek(SeekFrom::Start(range.start))?;
    input.read_exact(&mut bytes)?;
    Ok(bytes)
}

/// A BITMASK print: the named bits, others as `[bit]`, or the zero label.
pub(super) fn bits(labels: &[(u32, &str)], zero: &str, value: u32) -> String {
    if value == 0 {
        return zero.to_owned();
    }
    (0..32)
        .filter(|bit| value & (1 << bit) != 0)
        .map(|bit| {
            labels
                .iter()
                .find_map(|(key, name)| (*key == bit).then(|| (*name).to_owned()))
                .unwrap_or_else(|| format!("[{bit}]"))
        })
        .collect::<Vec<_>>()
        .join(", ")
}

const ALL: [Family; 5] = [
    Family::Exif,
    Family::Iptc,
    Family::Icc,
    Family::Xmp,
    Family::Irb,
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Family {
    Exif,
    Iptc,
    Icc,
    Xmp,
    Irb,
}

pub(super) fn extract_exif(
    data: &[u8],
    at: u64,
    output: &mut Metadata,
    options: &ReadOptions,
    tracking: Option<exif::DirectoryTracking<'_>>,
) {
    let embedded = exif::extract_with_tracking(data, Group::Ifd0, at, output, options, tracking);
    match embedded {
        Ok(embedded) => {
            for (id, _, position, block) in embedded.into_iter().rev() {
                let mut found = Metadata::default();
                match id {
                    0xcd41 => {
                        let mut documents = 0;
                        jumbf::extract_block(block, at, &mut documents, &mut found, options);
                        output.tags.splice(position..position, found.tags);
                        output.diagnostics.extend(found.diagnostics);
                        continue;
                    }
                    0x8606 => {
                        let order = if data.starts_with(b"II") {
                            ByteOrder::Little
                        } else {
                            ByteOrder::Big
                        };
                        let warnings =
                            leaf::extract(&block, order, &mut found, options.unknown_tags);
                        output.tags.splice(position..position, found.tags);
                        output
                            .diagnostics
                            .extend(warnings.into_iter().map(|message| Diagnostic {
                                location: None,
                                offset: at,
                                message,
                            }));
                        continue;
                    }
                    0xc519 => {
                        plist::extract(block.get(4..).unwrap_or_default(), &mut found);
                        output.tags.splice(position..position, found.tags);
                        continue;
                    }
                    0x02bc => Family::Xmp,
                    0x83bb => Family::Iptc,
                    0x8649 => Family::Irb,
                    _ => Family::Icc,
                }
                .extract(&block, at, &mut found, options);
                output.tags.splice(position..position, found.tags);
                output.diagnostics.extend(found.diagnostics);
            }
        }
        Err(error) => output.diagnostics.push(Diagnostic {
            location: None,
            offset: at,
            message: error.to_string(),
        }),
    }
}

impl Family {
    pub(super) fn extract(
        self,
        data: &[u8],
        at: u64,
        output: &mut Metadata,
        options: &ReadOptions,
    ) {
        let messages = match self {
            Self::Exif => return extract_exif(data, at, output, options, None),
            Self::Iptc => {
                let digest = photoshop::hex(&photoshop::md5(data));
                output
                    .tags
                    .push(Tag::new(Group::File, "CurrentIPTCDigest", digest.into()));
                iptc::extract(data, output, options.unknown_tags)
            }
            Self::Icc => icc::extract(data, output, options.unknown_tags),
            Self::Xmp => xmp::extract(data, output),
            Self::Irb => photoshop::extract(data, true, output, options),
        };
        output
            .diagnostics
            .extend(messages.into_iter().map(|message| Diagnostic {
                location: None,
                offset: at,
                message,
            }));
    }

    pub(super) fn writes(self, edit: &Edit) -> bool {
        if edit.is_clear_all() {
            let block = match self {
                Self::Iptc => crate::KeepBlock::Iptc,
                Self::Icc => crate::KeepBlock::Icc,
                Self::Xmp => crate::KeepBlock::Xmp,
                Self::Irb => crate::KeepBlock::Photoshop,
                Self::Exif => return true,
            };
            return !edit.keeps_block(block);
        }
        let Some(selector) = edit.selector() else {
            return self == Self::Exif;
        };
        if edit.on_items() {
            return match self {
                Self::Exif => exif::writes(selector),
                Self::Iptc => !exif::writes(selector) && iptc::writes(selector),
                Self::Xmp => {
                    !iptc::writes(selector) && !exif::writes(selector) && xmp::writes(selector)
                }
                _ => false,
            };
        }
        match self {
            Self::Exif => exif::writes(selector),
            Self::Iptc => iptc::writes(selector),
            Self::Icc => icc::writes(selector),
            Self::Xmp => xmp::writes(selector),
            Self::Irb => false,
        }
    }
}

pub(super) type Changes = Vec<(Family, Vec<u8>)>;

pub(super) fn rewrite(
    edits: &[Edit],
    families: &[Family],
    options: &WriteOptions,
    webp_exif: bool,
    xmp_carrier: xmp::Carrier,
    existing: impl FnMut(Family) -> Result<Option<Vec<u8>>, Error>,
) -> Result<(Changes, WriteReport), Error> {
    rewrite_secondary(
        edits,
        &[],
        families,
        options,
        webp_exif,
        xmp_carrier,
        existing,
    )
}

/// [`rewrite`] where `secondary[index]` marks an edit whose preferred home is
/// elsewhere (a PNG text name, say): it only reaches blocks that exist, and
/// is no error where no block takes it. Inside a block it is routed as any
/// other edit: the first family creates the tag, XMP copies are edit-only.
pub(super) fn rewrite_secondary(
    edits: &[Edit],
    secondary: &[bool],
    families: &[Family],
    options: &WriteOptions,
    webp_exif: bool,
    xmp_carrier: xmp::Carrier,
    mut existing: impl FnMut(Family) -> Result<Option<Vec<u8>>, Error>,
) -> Result<(Changes, WriteReport), Error> {
    rewrite_available(
        edits,
        secondary,
        families,
        options,
        webp_exif,
        xmp_carrier,
        |family| existing(family).map(Loaded::Read),
    )
}

pub(super) enum Loaded {
    Read(Option<Vec<u8>>),
    Unavailable(String),
}

/// Lets a carrier preserve an unreadable block while editing other blocks.
pub(super) fn rewrite_available(
    edits: &[Edit],
    secondary: &[bool],
    families: &[Family],
    options: &WriteOptions,
    webp_exif: bool,
    xmp_carrier: xmp::Carrier,
    mut existing: impl FnMut(Family) -> Result<Loaded, Error>,
) -> Result<(Changes, WriteReport), Error> {
    let secondary = |index: usize| secondary.get(index).copied().unwrap_or(false);
    let mut report = WriteReport {
        outcomes: vec![EditOutcome::Absent; edits.len()],
        warnings: Vec::new(),
    };
    let routes = edits
        .iter()
        .enumerate()
        .map(|(index, edit)| {
            if edit.is_clear_all() {
                Ok(None)
            } else if let Some(family) = families.iter().find(|family| family.writes(edit)) {
                Ok(Some(*family))
            } else if secondary(index) {
                Ok(None)
            } else {
                match edit {
                    Edit::ClearExif | Edit::ClearAll | Edit::ClearExcept(_) => Ok(None),
                    // deleting a known tag this carrier cannot hold is a no-op in the reference
                    Edit::Remove(_) if ALL.iter().any(|family| family.writes(edit)) => Ok(None),
                    Edit::Set(selector, _)
                    | Edit::Remove(selector)
                    | Edit::AddItems(selector, _)
                    | Edit::RemoveItems(selector, _) => {
                        Err(Error::UnsupportedTag(selector.clone()))
                    }
                }
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut changes = Vec::new();
    for &family in families {
        // XMP also takes the copies of names that EXIF or IPTC took
        // (whether it does, whether XMP may only edit an existing tag)
        let shadow = |index: usize| match edits[index].selector() {
            Some(selector)
                if family == Family::Xmp
                    && matches!(routes[index], Some(Family::Exif | Family::Iptc))
                    && families.contains(&Family::Xmp)
                    && xmp::shadows(selector) =>
            {
                Some(!exif::avoided(selector))
            }
            _ => None,
        };
        let clears = |index: usize| edits[index].is_clear_all() && family.writes(&edits[index]);
        let mut selected: Vec<_> = (0..edits.len())
            .filter(|&index| {
                clears(index) || routes[index] == Some(family) || shadow(index).is_some()
            })
            .collect();
        if selected.is_empty() {
            continue;
        }
        let mut before = match existing(family)? {
            Loaded::Read(before) => before,
            Loaded::Unavailable(warning) => {
                report.warnings.push(warning);
                continue;
            }
        };
        let mut cleared_existing = false;
        if let Some(pos) = selected.iter().rposition(|&index| clears(index)) {
            let clear_index = selected[pos];
            if before.is_some() {
                cleared_existing = true;
                report.outcomes[clear_index] = EditOutcome::Applied;
                if family == Family::Icc {
                    report.warnings.push(icc::DELETED_WARNING.to_owned());
                }
            }
            before = None;
            selected.drain(..=pos);
        }
        // a secondary edit does not bring back EXIF that the edits clear
        let cleared = selected
            .iter()
            .any(|&index| matches!(edits[index], Edit::ClearExif));
        if before.is_none() || cleared {
            selected.retain(|&index| !secondary(index) || matches!(edits[index], Edit::ClearExif));
            if selected.is_empty() {
                if cleared_existing {
                    changes.push((family, Vec::new()));
                }
                continue;
            }
        }
        let edit_only: Vec<bool> = selected
            .iter()
            .map(|&index| shadow(index).unwrap_or(false))
            .collect();
        let values = selected.iter().map(|&index| match &edits[index] {
            Edit::Set(selector, value) => (selector, Some(value)),
            Edit::Remove(selector) => (selector, None),
            Edit::AddItems(..) | Edit::RemoveItems(..) => unreachable!("routed to IPTC"),
            Edit::ClearExif => unreachable!("routed to EXIF"),
            Edit::ClearAll | Edit::ClearExcept(_) => unreachable!("stripped above"),
        });
        let (replacement, applied) = match family {
            Family::Exif => {
                let edits: Vec<_> = selected.iter().map(|&index| edits[index].clone()).collect();
                let (replacement, report) =
                    exif::apply_embedded(before.as_deref(), &edits, options, webp_exif)?;
                let applied = report
                    .outcomes()
                    .iter()
                    .map(|outcome| *outcome == EditOutcome::Applied)
                    .collect();
                (replacement.unwrap_or_default(), applied)
            }
            Family::Iptc => {
                let (data, applied) = iptc::apply(
                    before.as_deref(),
                    &selected
                        .iter()
                        .map(|&index| &edits[index])
                        .collect::<Vec<_>>(),
                    options.iptc_time_offset_minutes,
                    &mut report.warnings,
                )?;
                (data.unwrap_or_default(), applied)
            }
            Family::Icc => {
                let (data, applied) = icc::apply(before.is_some(), values)?;
                let data = data.flatten().unwrap_or_default();
                if data.is_empty() && applied.contains(&true) {
                    report.warnings.push(icc::DELETED_WARNING.to_owned());
                }
                (data.to_vec(), applied)
            }
            Family::Xmp => {
                let (packet, applied) = xmp::apply(
                    before.as_deref(),
                    &selected
                        .iter()
                        .map(|&index| &edits[index])
                        .collect::<Vec<_>>(),
                    &edit_only,
                    &xmp::toolkit(options),
                    xmp_carrier,
                    &mut report.warnings,
                )?;
                (
                    packet.map(|packet| packet.packet).unwrap_or_default(),
                    applied,
                )
            }
            Family::Irb => unreachable!("no standalone IRB edits"),
        };
        if applied.contains(&true) {
            changes.push((family, replacement));
        } else if cleared_existing {
            changes.push((family, Vec::new()));
        }
        for (index, applied) in selected.into_iter().zip(applied) {
            if applied {
                report.outcomes[index] = EditOutcome::Applied;
            }
        }
    }
    Ok((changes, report))
}

pub(super) type ChunkChange = (Family, Option<usize>, Vec<u8>);

/// Edits repeated metadata blocks in place, one occurrence at a time.
pub(super) fn rewrite_repeated(
    edits: &[Edit],
    families: &[Family],
    options: &WriteOptions,
    webp_exif: bool,
    xmp_carrier: xmp::Carrier,
    chunks: impl Iterator<Item = (usize, Family)>,
    mut read: impl FnMut(usize, Family) -> Result<Vec<u8>, Error>,
) -> Result<(Vec<ChunkChange>, WriteReport), Error> {
    let mut occurrences = vec![Vec::new(); families.len()];
    for (index, family) in chunks {
        if let Some(slot) = families.iter().position(|&allowed| allowed == family) {
            occurrences[slot].push(index);
        }
    }
    let matching = |family| {
        let slot = families
            .iter()
            .position(|&allowed| allowed == family)
            .expect("routed family");
        &occurrences[slot]
    };
    let most = families
        .iter()
        .filter(|family| edits.iter().any(|edit| family.writes(edit)))
        .map(|&family| matching(family).len())
        .max()
        .unwrap_or(0)
        .max(1);
    let secondary = vec![true; edits.len()];
    let mut changes = Vec::new();
    let mut report = WriteReport {
        outcomes: vec![EditOutcome::Absent; edits.len()],
        warnings: Vec::new(),
    };
    for nth in 0..most {
        let at = |family| matching(family).get(nth).copied();
        let (pass, result) = rewrite_secondary(
            edits,
            if nth == 0 { &[] } else { &secondary },
            families,
            options,
            webp_exif,
            xmp_carrier,
            |family| at(family).map(|index| read(index, family)).transpose(),
        )?;
        changes.extend(
            pass.into_iter()
                .map(|(family, bytes)| (family, at(family), bytes)),
        );
        for (outcome, next) in report.outcomes.iter_mut().zip(result.outcomes) {
            if next == EditOutcome::Applied {
                *outcome = next;
            }
        }
        for warning in result.warnings {
            if !report.warnings.contains(&warning) {
                report.warnings.push(warning);
            }
        }
    }
    Ok((changes, report))
}

pub(super) fn decompress(bytes: &[u8], budget: &mut u64) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    ZlibDecoder::new(bytes)
        .take(budget.saturating_add(1))
        .read_to_end(&mut out)
        .map_err(|_| Error::InvalidContainer("invalid zlib metadata"))?;
    *budget = budget
        .checked_sub(out.len() as u64)
        .ok_or(Error::LimitExceeded("decompressed metadata bytes"))?;
    Ok(out)
}

pub(super) fn compress(bytes: &[u8]) -> Result<Vec<u8>, Error> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(bytes)?;
    Ok(encoder.finish()?)
}

/// Formats a Unix timestamp in UTC, as used by the pinned reference run.
pub(super) fn unix_date(seconds: u32) -> String {
    let (mut year, mut day) = (1970, seconds / 86400);
    let leap = |year: u32| {
        year.is_multiple_of(400) || (year.is_multiple_of(4) && !year.is_multiple_of(100))
    };
    while day >= 365 + u32::from(leap(year)) {
        day -= 365 + u32::from(leap(year));
        year += 1;
    }
    let span = [
        31,
        28 + u32::from(leap(year)),
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let mut month = 0;
    while day >= span[month] {
        day -= span[month];
        month += 1;
    }
    let hour = seconds / 3600 % 24;
    let minute = seconds / 60 % 60;
    let second = seconds % 60;
    format!(
        "{year:04}:{:02}:{:02} {hour:02}:{minute:02}:{second:02}+00:00",
        month + 1,
        day + 1
    )
}

/// The `tag=value` pairs of the text some cameras write, as the reference's
/// ProcessAPP12 finds them: a value ends at a line end, the next pair or a
/// `[section]`.
pub(crate) fn text_pairs(data: &str) -> impl Iterator<Item = (&str, &str)> {
    static TOKEN: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\[[^\]\r\n]*\]|([\w#-]+)=").expect("camera text tokens"));
    let mut tokens = TOKEN.captures_iter(data).peekable();
    std::iter::from_fn(move || {
        loop {
            let token = tokens.next()?;
            let Some(key) = token.get(1) else { continue };
            let start = token.get(0).expect("whole match").end();
            let end = tokens
                .peek()
                .map_or(data.len(), |next| next.get(0).expect("whole match").start());
            let value = data[start..end]
                .split(['\r', '\n', '\0'])
                .next()
                .unwrap_or_default()
                .trim_end();
            if !value.is_empty() {
                return Some((key.as_str(), value));
            }
        }
    })
}

/// The reference's name for a `text_pairs` key it has no entry for: letters,
/// digits, `-` and `_` only, capitalized, and `Tag` before a short or
/// non-alphabetic one.
pub(crate) fn text_tag_name(key: &str) -> String {
    let mut name: String = key
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .collect();
    if let Some(first) = name.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    if name.len() < 2 || !name.starts_with(|c: char| c.is_ascii_alphabetic()) {
        name.insert_str(0, "Tag");
    }
    name
}

/// The reference's `ConvertDuration`.
pub(crate) fn duration(time: f64) -> String {
    if time == 0.0 {
        return "0 s".into();
    }
    let (sign, mut time) = if time > 0.0 { ("", time) } else { ("-", -time) };
    if time < 30.0 {
        return format!("{sign}{time:.2} s");
    }
    time += 0.5;
    let mut hours = (time / 3600.0).trunc();
    time -= hours * 3600.0;
    let minutes = (time / 60.0).trunc();
    time -= minutes * 60.0;
    let mut sign = sign.to_owned();
    if hours > 24.0 {
        let days = (hours / 24.0).trunc();
        hours -= days * 24.0;
        sign = format!("{sign}{days} days ");
    }
    format!("{sign}{hours}:{minutes:02}:{:02}", time.trunc())
}
