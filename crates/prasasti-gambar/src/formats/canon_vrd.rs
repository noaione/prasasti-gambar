//! Canon Digital Photo Professional recipe files: VRD (a CanonVRD record on
//! its own) and DR4 (a version 4 directory on its own).

use std::io::{Read, Seek, SeekFrom};

use super::blocks;
use crate::makernotes::canonvrd;
use crate::{Diagnostic, Error, Metadata, ReadOptions};

/// The reference's DR4 test: `IIII`, version 4 or 5, then `\0\x04\0` (its
/// character class also lets `|` through).
pub(super) fn detect_dr4(head: &[u8]) -> bool {
    head.len() >= 8
        && head.starts_with(b"IIII")
        && matches!(head[4], 4 | 5 | b'|')
        && &head[5..8] == b"\0\x04\0"
}

pub(super) fn detect_vrd(head: &[u8]) -> bool {
    head.len() >= 0x1c && head.starts_with(canonvrd::SIGNATURE)
}

pub(super) fn read_vrd(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
    budget: &mut u64,
) -> Result<Metadata, Error> {
    let mut output = blocks::file("VRD", "VRD", "application/octet-stream");
    let len = input.seek(SeekFrom::End(0))?;
    // the record ends at the end of the file, sized by its footer
    let size = match len.checked_sub(0x40) {
        Some(at) => canonvrd::record_size(&blocks::bytes(input, at..len, budget)?)
            .map(|size| size as u64)
            .filter(|&size| size <= len),
        None => None,
    };
    let read = match size {
        Some(size) => {
            let record = blocks::bytes(input, len - size..len, budget)?;
            canonvrd::record(&record, len - size, options.unknown_tags, &mut output)
        }
        None => false,
    };
    if !read {
        output.diagnostics.push(Diagnostic {
            location: None,
            offset: 0,
            message: "Format error in VRD file".into(),
        });
    }
    Ok(output)
}

pub(super) fn read_dr4(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
    budget: &mut u64,
) -> Result<Metadata, Error> {
    let mut output = blocks::file("DR4", "DR4", "application/octet-stream");
    let len = input.seek(SeekFrom::End(0))?;
    let data = blocks::bytes(input, 0..len, budget)?;
    canonvrd::dr4_file(&data, options.unknown_tags, &mut output);
    Ok(output)
}
