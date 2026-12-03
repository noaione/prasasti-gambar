//! ISO base media box framing shared by still-image carriers.

use std::io::{self, Read, Seek, SeekFrom, Write};
use std::ops::Range;

use crate::Error;

#[derive(Clone)]
pub(super) struct BoxHeader {
    pub id: [u8; 4],
    pub span: Range<u64>,
    pub data: Range<u64>,
    pub to_end: bool,
}

pub(super) fn u32be(data: &[u8]) -> u32 {
    u32::from_be_bytes(data[..4].try_into().expect("four bytes"))
}

pub(super) fn scan(
    input: &mut (impl Read + Seek),
    span: Range<u64>,
) -> Result<Vec<BoxHeader>, Error> {
    let mut at = span.start;
    let mut output = Vec::new();
    while at < span.end {
        if span.end - at < 8 {
            return Err(Error::InvalidContainer("truncated box header"));
        }
        input.seek(SeekFrom::Start(at))?;
        let mut header = [0; 8];
        input.read_exact(&mut header)?;
        let size = u32be(&header);
        let (length, header_size) = match size {
            0 => (span.end - at, 8),
            1 if span.end - at >= 16 => {
                let mut extended = [0; 8];
                input.read_exact(&mut extended)?;
                (u64::from_be_bytes(extended), 16)
            }
            1 => return Err(Error::InvalidContainer("truncated extended box header")),
            _ => (u64::from(size), 8),
        };
        if length < header_size || length > span.end - at {
            return Err(Error::InvalidContainer("box extends outside its parent"));
        }
        output.push(BoxHeader {
            id: header[4..].try_into().expect("four-byte box ID"),
            span: at..at + length,
            data: at + header_size..at + length,
            to_end: size == 0,
        });
        at += length;
    }
    Ok(output)
}

pub(super) fn header(id: &[u8; 4], length: u64) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::with_capacity(16);
    if let Ok(size) = u32::try_from(length.saturating_add(8)) {
        bytes.extend(size.to_be_bytes());
        bytes.extend(id);
    } else {
        let size = length
            .checked_add(16)
            .ok_or(Error::LimitExceeded("box bytes"))?;
        bytes.extend(1u32.to_be_bytes());
        bytes.extend(id);
        bytes.extend(size.to_be_bytes());
    }
    Ok(bytes)
}

pub(super) fn append(out: &mut Vec<u8>, id: &[u8; 4], data: &[u8]) -> Result<(), Error> {
    out.extend(header(id, data.len() as u64)?);
    out.extend(data);
    Ok(())
}

pub(super) fn copy(
    input: &mut (impl Read + Seek),
    output: &mut impl Write,
    span: Range<u64>,
) -> Result<(), Error> {
    input.seek(SeekFrom::Start(span.start))?;
    let size = span.end - span.start;
    if io::copy(&mut input.take(size), output)? != size {
        return Err(Error::InvalidContainer("truncated box payload"));
    }
    Ok(())
}
