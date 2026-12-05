//! An MIE trailer's EXIF, ICC, IPTC and XMP rewritten the way the
//! reference's `WriteMIEGroup` does. `formats::mie` reads it.

use std::borrow::Cow;
use std::ops::Range;

use crate::formats::blocks::{compress, decompress};
use crate::jpeg::Density;
use crate::{Edit, Error, WriteOptions, exif, iptc, xmp};

/// The blocks of the `Meta` group the writer edits or creates, in the
/// sorted order of MIE elements.
const BLOCKS: [&[u8]; 4] = [b"EXIF", b"ICCProfile", b"IPTC", b"XMP"];

/// The EXIF, ICC and XMP edits of a write, which the reference applies to
/// the `Meta` group as well as to the file's own blocks.
pub(in crate::formats) struct MetaEdits<'a> {
    pub icc: crate::icc::Replacement<'a>,
    pub exif: &'a [Edit],
    pub options: &'a WriteOptions,
    pub density: Option<Density>,
    pub xmp: &'a [&'a Edit],
    pub xmp_edit_only: &'a [bool],
    pub toolkit: &'a str,
}

/// One MIE element: `start` is its `~` sync byte and `value` its data. For an
/// uncompressed group, `value` runs from its contents to its terminator.
struct Element<'a> {
    format: u8,
    tag: &'a [u8],
    start: usize,
    value: Range<usize>,
}

const MAX_DEPTH: u8 = 16;

fn invalid() -> Error {
    Error::UnsafeRewrite("a malformed MIE trailer")
}

fn is_group(format: u8) -> bool {
    format & 0xf3 == 0x10
}

fn is_compressed(format: u8) -> bool {
    format & 0x04 != 0
}

fn big_endian(format: u8) -> bool {
    format & 0x08 == 0
}

fn element(data: &[u8], at: usize, big: bool, depth: u8) -> Option<Element<'_>> {
    let header = data.get(at..at.checked_add(4)?)?;
    if header[0] != b'~' {
        return None;
    }
    let (format, tag_end) = (header[1], at + 4 + usize::from(header[2]));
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
    let mut end = value.checked_add(usize::try_from(len).ok()?)?;
    data.get(value..end)?;
    // like the reference, an uncompressed group runs to its terminator
    // whatever length its header gives
    if !tag.is_empty() && is_group(format) && !is_compressed(format) {
        end = group(data, value, big_endian(format), depth.checked_sub(1)?)?.2;
    }
    Some(Element {
        format,
        tag,
        start: at,
        value: value..end,
    })
}

/// The elements of the group whose contents start at `at`, then where its
/// terminator starts and ends.
fn group(
    data: &[u8],
    mut at: usize,
    big: bool,
    depth: u8,
) -> Option<(Vec<Element<'_>>, usize, usize)> {
    let mut elements = Vec::new();
    loop {
        let element = element(data, at, big, depth)?;
        if element.tag.is_empty() {
            return Some((elements, at, element.value.end));
        }
        at = element.value.end;
        elements.push(element);
    }
}

/// The `0MIE` header and the elements of the main group.
fn main(data: &[u8]) -> Option<(Element<'_>, Vec<Element<'_>>, usize)> {
    let format = *data.get(1)?;
    if !data.starts_with(b"~") || !matches!(format, 0x10 | 0x18) {
        return None;
    }
    let big = big_endian(format);
    let header = element(data, 0, big, MAX_DEPTH).filter(|header| header.tag == b"0MIE")?;
    let (elements, _, end) = group(data, header.value.start, big, MAX_DEPTH)?;
    Some((header, elements, end))
}

#[derive(Clone, Copy, PartialEq)]
enum Level {
    Main,
    Meta,
    Other,
}

struct Writer<'a, 'e> {
    edits: &'a [&'e Edit],
    meta: Option<&'a MetaEdits<'a>>,
    applied: &'a mut [bool],
    offset_minutes: Option<i16>,
    warnings: &'a mut Vec<String>,
    budget: u64,
}

fn push(out: &mut Vec<u8>, format: u8, tag: &[u8], value: &[u8], big: bool) -> Result<(), Error> {
    let order = |bytes: &[u8]| {
        let mut bytes = bytes.to_vec();
        if !big {
            bytes.reverse();
        }
        bytes
    };
    let (code, extended) = match value.len() {
        len @ 0..253 => (len as u8, Vec::new()),
        len => match u16::try_from(len) {
            Ok(len) => (255, order(&len.to_be_bytes())),
            Err(_) => {
                let len = u32::try_from(len)
                    .ok()
                    .filter(|len| *len <= 0x7fff_ffff)
                    .ok_or(Error::LimitExceeded("MIE element bytes"))?;
                (254, order(&len.to_be_bytes()))
            }
        },
    };
    let tag_len = u8::try_from(tag.len()).map_err(|_| invalid())?;
    out.extend([b'~', format, tag_len, code]);
    out.extend(tag);
    out.extend(extended);
    out.extend(value);
    Ok(())
}

impl Writer<'_, '_> {
    /// The edited IPTC block, or `None` when there is none to write.
    fn iptc(&mut self, old: Option<&[u8]>) -> Result<Option<Vec<u8>>, Error> {
        let (replacement, outcomes) =
            iptc::apply(old, self.edits, self.offset_minutes, self.warnings)?;
        for (applied, outcome) in self.applied.iter_mut().zip(outcomes) {
            *applied |= outcome;
        }
        Ok(replacement
            .or_else(|| old.map(<[u8]>::to_vec))
            .filter(|block| !block.is_empty()))
    }

    /// The edited block of a `Meta` element, `None` when there is none to
    /// write. `compact` XMP sits in compressed data, which the reference
    /// writes without padding.
    fn block(
        &mut self,
        tag: &[u8],
        old: Option<&[u8]>,
        compact: bool,
    ) -> Result<Option<Vec<u8>>, Error> {
        let kept = || old.map(<[u8]>::to_vec);
        let new = match (tag, self.meta) {
            (b"IPTC", _) => return self.iptc(old),
            (b"EXIF", Some(meta)) => {
                let (replacement, report) =
                    exif::apply(old, meta.exif, meta.options, meta.density)?;
                for warning in report.warnings() {
                    if !self.warnings.contains(warning) {
                        self.warnings.push(warning.clone());
                    }
                }
                if report.changed() {
                    replacement
                } else {
                    kept()
                }
            }
            (b"ICCProfile", Some(meta)) => match meta.icc {
                Some(profile) => profile.map(<[u8]>::to_vec),
                None => kept(),
            },
            (b"XMP", Some(meta)) if !meta.xmp.is_empty() => {
                let carrier = if compact {
                    xmp::Carrier::ReadOnly
                } else {
                    xmp::Carrier::Embedded
                };
                let (packet, _) = xmp::apply(
                    old,
                    meta.xmp,
                    meta.xmp_edit_only,
                    meta.toolkit,
                    carrier,
                    self.warnings,
                )?;
                packet.map(|rewritten| rewritten.packet).or_else(kept)
            }
            _ => kept(),
        };
        Ok(new.filter(|block| !block.is_empty()))
    }

    /// The elements the reference creates for a missing `key`: a block of
    /// the `Meta` group, or the group itself with its blocks.
    fn create(&mut self, key: &[u8], level: Level, big: bool) -> Result<Vec<u8>, Error> {
        let mut out = Vec::new();
        if level == Level::Meta {
            if let Some(block) = self.block(key, None, false)? {
                push(&mut out, 0x00, key, &block, big)?;
            }
            return Ok(out);
        }
        for block in BLOCKS {
            out.extend(self.create(block, Level::Meta, big)?);
        }
        if out.is_empty() {
            return Ok(out);
        }
        let mut group = vec![b'~', if big { 0x10 } else { 0x18 }, 4, 0];
        group.extend(b"Meta");
        group.extend(out);
        group.extend(b"~\0\0\0");
        Ok(group)
    }

    /// Writes a value the reference compressed, compressed again when that
    /// is smaller.
    fn push_packed(
        out: &mut Vec<u8>,
        format: u8,
        tag: &[u8],
        value: &[u8],
        big: bool,
    ) -> Result<(), Error> {
        let packed = compress(value)?;
        if packed.len() < value.len() {
            push(out, format | 0x04, tag, &packed, big)
        } else {
            push(out, format, tag, value, big)
        }
    }

    /// Rewrites the group whose contents start at `at` into `out`, returning
    /// where its terminator ends. Free space goes and group headers lose
    /// their lengths, as in the reference.
    fn group(
        &mut self,
        data: &[u8],
        mut at: usize,
        big: bool,
        level: Level,
        packed: bool,
        out: &mut Vec<u8>,
    ) -> Result<usize, Error> {
        // the blocks, or the Meta group holding them, still to be placed
        let mut pending: Vec<&[u8]> = match level {
            Level::Main => vec![b"Meta"],
            Level::Meta => BLOCKS.to_vec(),
            Level::Other => Vec::new(),
        };
        loop {
            let element = element(data, at, big, MAX_DEPTH).ok_or_else(invalid)?;
            let tag = element.tag;
            // free space goes before anything is placed
            if !tag.is_empty() && element.format == 0x80 {
                at = element.value.end;
                continue;
            }
            // elements are sorted by tag name
            while let Some(&key) = pending.first()
                && (tag.is_empty() || tag >= key)
            {
                pending.remove(0);
                if tag != key {
                    out.extend(self.create(key, level, big)?);
                }
            }
            if tag.is_empty() {
                if level != Level::Main {
                    out.extend(b"~\0\0\0");
                }
                return Ok(element.value.end);
            }
            at = element.value.end;
            let value = &data[element.value.clone()];
            let format = element.format;
            if is_group(format) && !is_compressed(format) {
                let inner = if level == Level::Main && tag == b"Meta" {
                    Level::Meta
                } else {
                    Level::Other
                };
                out.extend([b'~', format, tag.len() as u8, 0]);
                out.extend(tag);
                self.group(
                    data,
                    element.value.start,
                    big_endian(format),
                    inner,
                    packed,
                    out,
                )?;
            } else if level == Level::Main && tag == b"Meta" && is_group(format) {
                let contents = decompress(value, &mut self.budget)?;
                let mut body = Vec::new();
                self.group(
                    &contents,
                    0,
                    big_endian(format),
                    Level::Meta,
                    true,
                    &mut body,
                )?;
                if body.len() > 4 {
                    Self::push_packed(out, format & !0x04, tag, &body, big)?;
                }
            } else if level == Level::Meta && BLOCKS.contains(&tag) && !is_group(format) {
                let old = if is_compressed(format) {
                    Cow::Owned(decompress(value, &mut self.budget)?)
                } else {
                    Cow::Borrowed(value)
                };
                let block = self.block(tag, Some(&old), is_compressed(format) || packed)?;
                // blocks other than IPTC that stay the same are copied as they are
                if tag != b"IPTC" && block.as_deref() == Some(&old[..]) {
                    out.extend(&data[element.start..element.value.end]);
                } else if let Some(block) = block {
                    // elements of a compressed group are not compressed again
                    if is_compressed(format) && !packed {
                        Self::push_packed(out, 0x00, tag, &block, big)?;
                    } else {
                        push(out, 0x00, tag, &block, big)?;
                    }
                }
            } else {
                out.extend(&data[element.start..element.value.end]);
            }
        }
    }
}

/// Rewrites the trailer like the reference, editing the EXIF, IPTC and XMP
/// of its `Meta` group or adding them, and ends it with the new trailer size.
pub(super) fn edit(
    data: &[u8],
    edits: &[&Edit],
    meta: Option<&MetaEdits<'_>>,
    applied: &mut [bool],
    offset_minutes: Option<i16>,
    warnings: &mut Vec<String>,
) -> Result<Vec<u8>, Error> {
    let (header, _, end) = main(data).ok_or_else(invalid)?;
    if end != data.len() {
        return Err(invalid());
    }
    let big = big_endian(header.format);
    let mut writer = Writer {
        edits,
        meta,
        applied,
        offset_minutes,
        warnings,
        budget: crate::ReadOptions::default().max_metadata_bytes,
    };
    let mut out = vec![b'~', header.format, 4, 0xfe];
    out.extend(b"0MIE\0\0\0\0");
    writer.group(data, header.value.start, big, Level::Main, false, &mut out)?;
    // the file-level terminator holds the trailer size
    let size = u32::try_from(out.len() + 10)
        .ok()
        .filter(|size| *size <= 0x7fff_ffff)
        .ok_or(Error::LimitExceeded("MIE trailer bytes"))?;
    out.extend(b"~\0\0\x06");
    out.extend(if big {
        size.to_be_bytes()
    } else {
        size.to_le_bytes()
    });
    out.extend([header.format, 4]);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Group, TagSelector};

    fn keywords(value: &str) -> Edit {
        Edit::Set(
            TagSelector::qualified(Group::Iptc, "Keywords"),
            value.into(),
        )
    }

    fn edited(data: &[u8], edit: &Edit) -> Vec<u8> {
        let mut applied = [false];
        let out = edit_with(data, edit, &mut applied);
        assert!(applied[0]);
        out
    }

    /// The IPTC block of a trailer's `Meta` group.
    fn read_iptc(data: &[u8], budget: &mut u64) -> Option<Vec<u8>> {
        let (_, elements, _) = main(data)?;
        let meta = elements
            .iter()
            .find(|element| element.tag == b"Meta" && is_group(element.format))?;
        let contents = &data[meta.value.clone()];
        let (contents, start) = if is_compressed(meta.format) {
            (Cow::Owned(decompress(contents, budget).ok()?), 0)
        } else {
            (Cow::Borrowed(data), meta.value.start)
        };
        let (elements, ..) = group(&contents, start, big_endian(meta.format), MAX_DEPTH)?;
        let iptc = elements
            .iter()
            .find(|element| element.tag == b"IPTC" && !is_group(element.format))?;
        let value = &contents[iptc.value.clone()];
        if is_compressed(iptc.format) {
            decompress(value, budget).ok()
        } else {
            Some(value.to_vec())
        }
    }

    fn edit_with(data: &[u8], edit: &Edit, applied: &mut [bool]) -> Vec<u8> {
        super::edit(data, &[edit], None, applied, None, &mut Vec::new()).unwrap()
    }

    #[test]
    fn gains_iptc_like_the_reference() {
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

        let edited = edited(&before, &keywords("grown and longer"));
        assert_eq!(edited, after);
        assert_eq!(read_iptc(&edited, &mut 1024).as_deref(), Some(&iptc[8..]));

        let remove = Edit::Remove(TagSelector::qualified(Group::Iptc, "Keywords"));
        assert_eq!(edit_with(&edited, &remove, &mut [false]), before);
    }

    /// Trailers the reference rewrote for `-IPTC:Keywords=grown`: one
    /// without a `Meta` group, one with a sized `Meta` group and free space,
    /// a compressed `Meta` group and a compressed IPTC element.
    #[test]
    fn rewrites_like_the_reference() {
        let cases: [(&[u8], &[u8]); 4] = [
            (
                include_bytes!("../../../tests/data/mie/no-meta.bin"),
                include_bytes!("../../../tests/data/mie/no-meta-edited.bin"),
            ),
            (
                include_bytes!("../../../tests/data/mie/sized-meta.bin"),
                include_bytes!("../../../tests/data/mie/sized-meta-edited.bin"),
            ),
            (
                include_bytes!("../../../tests/data/mie/compressed-meta.bin"),
                include_bytes!("../../../tests/data/mie/compressed-meta-edited.bin"),
            ),
            (
                include_bytes!("../../../tests/data/mie/compressed-iptc.bin"),
                include_bytes!("../../../tests/data/mie/compressed-iptc-edited.bin"),
            ),
        ];
        for (before, after) in cases {
            assert_eq!(edited(before, &keywords("grown")), after);
        }
        // both compressed inputs are read too
        for (before, _) in &cases[2..] {
            let block = read_iptc(before, &mut 1024).unwrap();
            assert!(block.starts_with(b"\x1c\x02\x19"));
        }
    }

    #[test]
    fn compresses_iptc_that_was_compressed() {
        let before = include_bytes!("../../../tests/data/mie/compressed-iptc.bin");
        let long = "grown ".repeat(10);
        let after = edited(before, &keywords(&long));
        let iptc = read_iptc(&after, &mut 1024).unwrap();
        assert!(
            iptc.windows(long.len())
                .any(|bytes| bytes == long.as_bytes())
        );
        // stored compressed: the 60-byte keyword is not in the trailer as is
        assert!(
            !after
                .windows(long.len())
                .any(|bytes| bytes == long.as_bytes())
        );
    }
}
