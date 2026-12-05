//! FLIF header and raw-deflate metadata chunks.

use flate2::{Compression, read::DeflateDecoder, write::DeflateEncoder};
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::ops::Range;

use super::blocks::{self, Family};
use crate::{
    Diagnostic, Edit, Error, Group, Metadata, ReadOptions, Tag, Value, WriteOptions, WriteReport,
    exif, xmp,
};

const FAMILIES: [(Family, [u8; 4]); 3] = [
    (Family::Exif, *b"eXif"),
    (Family::Xmp, *b"eXmp"),
    (Family::Icc, *b"iCCP"),
];
const EXIF_PREFIX: &[u8] = b"Exif\0\0";

pub(crate) fn detect(head: &[u8]) -> bool {
    matches!(head, [b'F', b'L', b'I', b'F', b'0'..=0x6f, b'0'..=b'2', ..])
}

struct Chunk {
    id: [u8; 4],
    data: Range<u64>,
}

impl Chunk {
    fn family(&self) -> Option<Family> {
        FAMILIES
            .iter()
            .find_map(|(family, id)| (*id == self.id).then_some(*family))
    }
}

struct Scan {
    header: [u8; 6],
    dimensions: [u64; 2],
    frames: Option<u64>,
    first: u64,
    chunks: Vec<Chunk>,
    image: u64,
    encoding: u8,
    end: u64,
}

fn read_int(input: &mut impl Read, add: u64) -> Result<u64, Error> {
    let mut value = 0u64;
    for _ in 0..10 {
        let mut byte = [0];
        input.read_exact(&mut byte)?;
        value = value
            .checked_mul(128)
            .map(|value| value | u64::from(byte[0] & 127))
            .ok_or(Error::InvalidContainer("FLIF integer overflow"))?;
        if byte[0] < 128 {
            return value
                .checked_add(add)
                .ok_or(Error::InvalidContainer("FLIF integer overflow"));
        }
    }
    Err(Error::InvalidContainer("invalid FLIF integer"))
}

fn scan(input: &mut (impl Read + Seek)) -> Result<Scan, Error> {
    let end = input.seek(SeekFrom::End(0))?;
    input.rewind()?;
    let mut input = BufReader::new(input);
    let mut header = [0; 6];
    input.read_exact(&mut header)?;
    if !detect(&header) {
        return Err(Error::UnsupportedFormat);
    }
    let dimensions = [read_int(&mut input, 1)?, read_int(&mut input, 1)?];
    let frames = (header[4] > b'H')
        .then(|| read_int(&mut input, 2))
        .transpose()?;
    let first = input.stream_position()?;
    let mut chunks = Vec::new();
    loop {
        let at = input.stream_position()?;
        let mut id = [0; 4];
        input.read_exact(&mut id)?;
        if id[0] < 32 {
            return Ok(Scan {
                header,
                dimensions,
                frames,
                first,
                chunks,
                image: at,
                encoding: id[0],
                end,
            });
        }
        let size = read_int(&mut input, 0)?;
        let start = input.stream_position()?;
        let stop = start
            .checked_add(size)
            .filter(|stop| *stop <= end)
            .ok_or(Error::InvalidContainer("truncated FLIF chunk"))?;
        input.seek(SeekFrom::Start(stop))?;
        chunks.push(Chunk {
            id,
            data: start..stop,
        });
    }
}

fn inflate(
    input: &mut (impl Read + Seek),
    chunk: &Chunk,
    budget: &mut u64,
) -> Result<Vec<u8>, Error> {
    let compressed = blocks::bytes(input, chunk.data.clone(), budget)?;
    let mut out = Vec::new();
    DeflateDecoder::new(compressed.as_slice())
        .take(budget.saturating_add(1))
        .read_to_end(&mut out)
        .map_err(|_| Error::InvalidContainer("invalid raw-deflate metadata"))?;
    *budget = budget
        .checked_sub(out.len() as u64)
        .ok_or(Error::LimitExceeded("decompressed metadata bytes"))?;
    Ok(out)
}

fn tag(output: &mut Metadata, name: &str, value: Value, display: Option<&str>) {
    let mut tag = Tag::new(Group::File, name, value);
    tag.display = display.map(str::to_owned);
    output.tags.push(tag);
}

pub(crate) fn read(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
) -> Result<Metadata, Error> {
    let scan = scan(input)?;
    let mut output = blocks::file("FLIF", "FLIF", "image/flif");
    let type_code = scan.header[4];
    let display = match type_code {
        b'1' => Some("Grayscale (non-interlaced)"),
        b'3' => Some("RGB (non-interlaced)"),
        b'4' => Some("RGBA (non-interlaced)"),
        b'A' => Some("Grayscale (interlaced)"),
        b'C' => Some("RGB (interlaced)"),
        b'D' => Some("RGBA (interlaced)"),
        b'Q' => Some("Grayscale Animation (non-interlaced)"),
        b'S' => Some("RGB Animation (non-interlaced)"),
        b'T' => Some("RGBA Animation (non-interlaced)"),
        b'a' => Some("Grayscale Animation (interlaced)"),
        b'c' => Some("RGB Animation (interlaced)"),
        b'd' => Some("RGBA Animation (interlaced)"),
        _ => None,
    };
    let value = if type_code.is_ascii_digit() {
        Value::Unsigned(u64::from(type_code - b'0'))
    } else {
        char::from(type_code).to_string().into()
    };
    tag(&mut output, "ImageType", value, display);
    let depth = usize::from(scan.header[5] - b'0');
    tag(
        &mut output,
        "BitDepth",
        Value::Unsigned(depth as u64),
        Some(["Custom", "8", "16"][depth]),
    );
    for (name, value) in ["ImageWidth", "ImageHeight", "AnimationFrames"]
        .into_iter()
        .zip(scan.dimensions.into_iter().chain(scan.frames))
    {
        tag(&mut output, name, Value::Unsigned(value), None);
    }
    let mut budget = options.max_metadata_bytes;
    for chunk in &scan.chunks {
        let Some(family) = chunk.family() else {
            continue;
        };
        match inflate(input, chunk, &mut budget) {
            Ok(data) => family.extract(
                if family == Family::Exif {
                    data.get(6..).unwrap_or_default()
                } else {
                    &data
                },
                chunk.data.start,
                &mut output,
                options,
            ),
            Err(Error::InvalidContainer(_)) => output.diagnostics.push(Diagnostic {
                location: None,
                offset: chunk.data.start,
                message: format!(
                    "Error inflating FLIF {} chunk",
                    String::from_utf8_lossy(&chunk.id)
                ),
            }),
            Err(error) => return Err(error),
        }
    }
    tag(
        &mut output,
        "Encoding",
        Value::Unsigned(scan.encoding.into()),
        (scan.encoding == 0).then_some("FLIF16"),
    );
    exif::composites(&mut output);
    Ok(output)
}

fn copy(
    input: &mut (impl Read + Seek),
    output: &mut impl Write,
    range: Range<u64>,
) -> Result<(), Error> {
    input.seek(SeekFrom::Start(range.start))?;
    let size = range.end - range.start;
    if io::copy(&mut input.take(size), output)? != size {
        return Err(Error::InvalidContainer("truncated FLIF input"));
    }
    Ok(())
}

fn write_chunk_header(output: &mut impl Write, id: &[u8; 4], mut size: u64) -> Result<(), Error> {
    let mut bytes = [0; 10];
    let mut index = bytes.len() - 1;
    bytes[index] = (size & 127) as u8;
    size >>= 7;
    while size != 0 {
        index -= 1;
        bytes[index] = ((size & 127) as u8) | 128;
        size >>= 7;
    }
    output.write_all(id)?;
    output.write_all(&bytes[index..])?;
    Ok(())
}

pub(crate) fn rewrite(
    input: &mut (impl Read + Seek),
    output: &mut impl Write,
    edits: &[Edit],
    options: &WriteOptions,
) -> Result<WriteReport, Error> {
    let scan = scan(input)?;
    let mut budget = ReadOptions::default().max_metadata_bytes;
    let chunks = scan
        .chunks
        .iter()
        .enumerate()
        .filter_map(|(index, chunk)| chunk.family().map(|family| (index, family)));
    let multiple_exif = chunks
        .clone()
        .filter(|(_, family)| *family == Family::Exif)
        .nth(1)
        .is_some();
    let clears_exif = edits
        .iter()
        .any(|edit| matches!(edit, Edit::ClearExif) || edit.is_clear_all());
    let edits_exif = edits.iter().any(|edit| {
        !matches!(edit, Edit::ClearExif) && !edit.is_clear_all() && Family::Exif.writes(edit)
    });
    if multiple_exif && edits_exif && !clears_exif {
        return Err(Error::UnsafeRewrite(
            "IFD0 pointer references previous IFD0 directory",
        ));
    }
    let (changes, mut report) = blocks::rewrite_repeated(
        edits,
        &FAMILIES.map(|(family, _)| family),
        options,
        false,
        xmp::Carrier::ReadOnly,
        chunks,
        |index, family| {
            let mut data = inflate(input, &scan.chunks[index], &mut budget)?;
            if family == Family::Exif {
                if !data.starts_with(EXIF_PREFIX) {
                    return Err(Error::UnsafeRewrite("invalid FLIF EXIF prefix"));
                }
                data.drain(..EXIF_PREFIX.len());
            }
            Ok(data)
        },
    )?;
    if multiple_exif && edits_exif && clears_exif {
        report
            .warnings
            .push("[minor] Not recreating duplicate EXIF".into());
    }
    if !report.changed() {
        copy(input, output, 0..scan.end)?;
        return Ok(report);
    }
    let mut added = Vec::new();
    let mut replacements = std::collections::BTreeMap::new();
    for (family, index, data) in changes {
        let mut compressed = Vec::new();
        if !data.is_empty() {
            let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
            if family == Family::Exif {
                encoder.write_all(EXIF_PREFIX)?;
            }
            encoder.write_all(&data)?;
            compressed = encoder.finish()?;
        }
        let id = FAMILIES
            .iter()
            .find(|(supported, _)| *supported == family)
            .expect("supported FLIF family")
            .1;
        if let Some(index) = index {
            replacements.insert(index, compressed);
        } else {
            added.push((id, compressed));
        }
    }
    copy(input, output, 0..scan.first)?;
    for (index, chunk) in scan.chunks.into_iter().enumerate() {
        if let Some(bytes) = replacements.remove(&index) {
            if !bytes.is_empty() {
                write_chunk_header(output, &chunk.id, bytes.len() as u64)?;
                output.write_all(&bytes)?;
            }
        } else {
            write_chunk_header(output, &chunk.id, chunk.data.end - chunk.data.start)?;
            copy(input, output, chunk.data)?;
        }
    }
    for (id, bytes) in added {
        if !bytes.is_empty() {
            write_chunk_header(output, &id, bytes.len() as u64)?;
            output.write_all(&bytes)?;
        }
    }
    copy(input, output, scan.image..scan.end)?;
    Ok(report)
}
