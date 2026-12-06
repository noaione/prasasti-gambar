//! FLIR thermal files: FFF images (FileType FLIR) and AFF or FFF frame
//! sequences (SEQ), read with the records of `makernotes/flir`.

use std::io::{Read, Seek, SeekFrom};

use super::blocks;
use crate::makernotes::flir;
use crate::{ByteOrder, Error, Metadata, ReadOptions};

/// The reference's `[AF]FF\0` test.
pub(super) fn detect(head: &[u8]) -> bool {
    head.starts_with(b"FFF\0") || head.starts_with(b"AFF\0")
}

/// Reads the first frame. `seq` is the file's `.seq` extension, which makes
/// an FFF frame a SEQ file as the reference's sub-type rule does.
pub(super) fn read(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
    budget: &mut u64,
    seq: bool,
) -> Result<Metadata, Error> {
    let len = input.seek(SeekFrom::End(0))?;
    let header = blocks::bytes(input, 0..len.min(0x40), budget)?;
    let mut output = if header.starts_with(b"FFF\0") && !seq {
        blocks::file("FLIR", "FFF", "image/x-flir-fff")
    } else {
        blocks::file("SEQ", "SEQ", "image/x-flir-seq")
    };
    // shortcut: only the first frame is read, as without the reference's
    // ExtractEmbedded; read later frames when that option exists
    let span = frame_span(input, &header, len, budget)?;
    let frame = blocks::bytes(input, 0..span, budget)?;
    if flir::fff(&frame, "FLIR", options.unknown_tags, &mut output).is_none() {
        return Err(Error::InvalidContainer("FLIR header is truncated"));
    }
    Ok(output)
}

/// The bytes the first frame's directory and records cover, within the file.
fn frame_span(
    input: &mut (impl Read + Seek),
    header: &[u8],
    len: u64,
    budget: &mut u64,
) -> Result<u64, Error> {
    let Some(order) = header.get(0x14..0x18).and_then(|version| {
        [ByteOrder::Big, ByteOrder::Little]
            .into_iter()
            .find(|order| (100..200).contains(&order.u32(version)))
    }) else {
        return Ok(header.len() as u64);
    };
    let at = u64::from(order.u32(&header[0x18..]));
    let end = at + u64::from(order.u32(&header[0x1c..])) * 0x20;
    if end > len {
        return Ok(len);
    }
    let directory = blocks::bytes(input, at..end, budget)?;
    let span = directory
        .as_chunks::<0x20>()
        .0
        .iter()
        .map(|entry| u64::from(order.u32(&entry[0x0c..])) + u64::from(order.u32(&entry[0x10..])))
        .fold(end, u64::max);
    Ok(span.min(len))
}
