//! Canon CRW: a CIFF heap of records and nested heaps
//! (`CanonRaw::ProcessCRW` and `ProcessCanonRaw`).

use std::collections::HashSet;
use std::io::{Read, Seek, SeekFrom};

use super::blocks;
use crate::makernotes::{self, Parent};
use crate::{ByteOrder, Diagnostic, Error, Metadata, ReadOptions, xmp};

/// Nested heaps the walk follows before it stops.
const MAX_DEPTH: usize = 16;

pub(super) fn detect(head: &[u8]) -> bool {
    head.len() >= 14
        && matches!(&head[..2], b"II" | b"MM")
        && matches!(&head[6..14], b"HEAPCCDR" | b"HEAPJPGM")
}

struct Walk<'a, R> {
    input: &'a mut R,
    order: ByteOrder,
    budget: u64,
    seen: HashSet<u64>,
    /// The records, as `canonraw` reads them.
    records: Vec<u8>,
}

pub(super) fn read(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
) -> Result<Metadata, Error> {
    let mut budget = options.max_metadata_bytes;
    let header = blocks::bytes(input, 0..14, &mut budget)?;
    let order = if &header[..2] == b"II" {
        ByteOrder::Little
    } else {
        ByteOrder::Big
    };
    let start = u64::from(order.u32(&header[2..]));
    let size = input.seek(SeekFrom::End(0))?;
    let mut output = blocks::file("CRW", "CRW", "image/x-canon-crw");
    let mut walk = Walk {
        input,
        order,
        budget,
        seen: HashSet::new(),
        records: Vec::new(),
    };
    if walk.heap(start, size.saturating_sub(start), 0, 0).is_none() {
        output.diagnostics.push(Diagnostic {
            location: None,
            offset: start,
            message: "CRW file format error".into(),
        });
    }
    let (make, model) = make_model(&walk.records);
    let parent = Parent {
        make,
        model,
        block: None,
        tiff_type: "",
        software: String::new(),
        exif_order: order,
    };
    makernotes::canon_raw(&walk.records, order, &parent, &mut output, options);
    vrd(&mut walk, size, &mut output);
    Ok(output)
}

/// The XMP block of a CanonVRD trailer (`ProcessCanonVRD`): a header and a
/// 0x40-byte footer, both starting with the signature and the data size,
/// around blocks of type, size and data.
/// shortcut: only the XMP block is read; the edit-data blocks of Canon's
/// Digital Photo Professional are not decoded
fn vrd<R: Read + Seek>(walk: &mut Walk<'_, R>, size: u64, output: &mut Metadata) {
    const SIGNATURE: &[u8] = b"CANON OPTIONAL DATA\0";
    let Some(footer) = size.checked_sub(0x40).and_then(|at| walk.read(at, 0x40)) else {
        return;
    };
    if !footer.starts_with(SIGNATURE) {
        return;
    }
    let length = u64::from(ByteOrder::Big.u32(&footer[20..]));
    let Some(start) = size.checked_sub(length + 0x5c) else {
        return;
    };
    if walk.read(start, 20).as_deref() != Some(SIGNATURE) {
        output.diagnostics.push(Diagnostic {
            location: None,
            offset: start,
            message: "Bad CanonVRD trailer".into(),
        });
        return;
    }
    let (mut at, end) = (start + 0x1c, start + 0x1c + length);
    while at + 8 <= end {
        let Some(head) = walk.read(at, 8) else {
            return;
        };
        let (kind, length) = (
            ByteOrder::Big.u32(&head),
            u64::from(ByteOrder::Big.u32(&head[4..])),
        );
        if kind == 0xffff_00f6
            && let Some(data) = walk.read(at + 8, length)
        {
            let warnings = xmp::extract(&data, output);
            output
                .diagnostics
                .extend(warnings.into_iter().map(|message| Diagnostic {
                    location: None,
                    offset: at,
                    message,
                }));
        }
        at += 8 + length;
    }
}

impl<R: Read + Seek> Walk<'_, R> {
    /// Reads the heap at `start`: its directory offset is in its last four
    /// bytes, and every pointer counts from its start.
    fn heap(&mut self, start: u64, size: u64, id: u16, depth: usize) -> Option<()> {
        let end = start.checked_add(size)?.checked_sub(4)?;
        let offset = u64::from(self.order.u32(&self.read(end, 4)?));
        let directory = start + offset;
        if depth > MAX_DEPTH || !self.seen.insert(directory) {
            // shortcut: the reference warns about a double-referenced heap
            return Some(());
        }
        let count = u64::from(self.order.u16(&self.read(directory, 2)?));
        let entries = self.read(directory + 2, 10 * count)?;
        for entry in entries.as_chunks::<10>().0 {
            let tag = self.order.u16(entry);
            if tag & 0x8000 != 0 {
                // shortcut: the reference warns about a bad entry
                return Some(());
            }
            let record = tag & 0x3fff;
            let kind = (tag >> 8) & 0x38;
            let length = u64::from(self.order.u32(&entry[2..]));
            let pointer = start + u64::from(self.order.u32(&entry[6..]));
            let value = if tag & 0x4000 != 0 {
                entry[2..10].to_vec()
            } else if matches!(kind, 0x28 | 0x30) {
                self.heap(pointer, length, record, depth + 1)?;
                continue;
            } else {
                // shortcut: large values such as RawData are read whole
                // within the metadata budget; the reference reads only
                // values up to 512 bytes and subdirectories
                match self.read(pointer, length) {
                    Some(value) => value,
                    None => continue,
                }
            };
            self.records.extend(id.to_be_bytes());
            // the flag for a value in its entry goes along
            self.records.extend((tag & 0x7fff).to_be_bytes());
            self.records.extend((value.len() as u32).to_be_bytes());
            self.records.extend(value);
        }
        Some(())
    }

    fn read(&mut self, at: u64, length: u64) -> Option<Vec<u8>> {
        blocks::bytes(self.input, at..at.checked_add(length)?, &mut self.budget).ok()
    }
}

/// Make and Model from the CanonRawMakeModel record, which the tables'
/// conditions need before they read it.
fn make_model(records: &[u8]) -> (String, String) {
    let mut rest = records;
    while let Some(head) = rest.get(..8) {
        let size = ByteOrder::Big.u32(&head[4..]) as usize;
        let value = rest.get(8..8 + size).unwrap_or_default();
        if ByteOrder::Big.u16(&head[2..]) == 0x080a {
            let text = |bytes: &[u8]| {
                let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
                String::from_utf8_lossy(&bytes[..end]).into_owned()
            };
            return (
                text(value.get(..6).unwrap_or(value)),
                text(value.get(6..).unwrap_or_default()),
            );
        }
        rest = rest.get(8 + size..).unwrap_or_default();
    }
    Default::default()
}
