use std::collections::BTreeMap;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::ops::Range;

use crate::{Diagnostic, Error, Group, Metadata, ReadOptions, Tag, Value};
mod app;
mod gain_map;
mod jumbf;
pub(super) mod mie;
mod mpf;
pub(super) mod soft;
pub(super) mod trailer;
mod write;

use super::crw;
use crate::{exif, icc, photoshop, xmp};

pub(crate) use mpf::image_starts;
pub(crate) use write::{rewrite, super_segment as join_extended_xmp};

pub(super) const EXIF_ID: &[u8] = b"Exif\0\0";

/// Where the TIFF data of an APP1 EXIF segment starts, and the warning the
/// reference gives for its header: it accepts up to four bytes of garbage
/// before `Exif\0`, in any case, and any byte after it.
fn exif_header(bytes: &[u8]) -> Option<(usize, Option<&'static str>)> {
    let at = (0..=4).find(|&at| {
        bytes
            .get(at..at + 5)
            .is_some_and(|id| id.eq_ignore_ascii_case(b"Exif\0"))
            && bytes.len() > at + 5
    })?;
    let warning = if at > 0 {
        Some("[minor] Unknown garbage at start of EXIF segment")
    } else if !bytes.starts_with(EXIF_ID) {
        Some("[minor] Incorrect EXIF segment identifier")
    } else {
        None
    };
    Some((at + EXIF_ID.len(), warning))
}
pub(super) const ICC_ID: &[u8] = b"ICC_PROFILE\0";
pub(super) const PHOTOSHOP_ID: &[u8] = b"Photoshop 3.0\0";
pub(super) const XMP_ID: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
pub(super) const XMP_EXTENSION_ID: &[u8] = b"http://ns.adobe.com/xmp/extension/\0";
pub(super) const PHOTOSHOP_OLD_ID: &[u8] = b"Adobe_Photoshop2.5:";
// the old header is followed by eight bytes the reference skips
const PHOTOSHOP_OLD_HEADER: usize = 27;
const MAX_HEADER_SEGMENTS: usize = 4096;

pub(super) struct Segment {
    pub(super) marker: u8,
    pub(super) start: u64,
    pub(super) data: Range<u64>,
}

impl Segment {
    pub(super) fn bytes(&self, input: &mut (impl Read + Seek)) -> Result<Vec<u8>, Error> {
        input.seek(SeekFrom::Start(self.data.start))?;
        let size =
            usize::try_from(self.data.end - self.data.start).expect("JPEG segment length is u16");
        let mut bytes = vec![0; size];
        input.read_exact(&mut bytes)?;
        Ok(bytes)
    }
}

fn byte(input: &mut impl Read) -> Result<u8, Error> {
    let mut bytes = [0];
    input.read_exact(&mut bytes).map_err(|error| {
        if error.kind() == io::ErrorKind::UnexpectedEof {
            Error::InvalidJpeg("unexpected end of file")
        } else {
            error.into()
        }
    })?;
    Ok(bytes[0])
}

fn marker(input: &mut impl Read) -> Result<u8, Error> {
    if byte(input)? != 0xff {
        return Err(Error::InvalidJpeg("expected a marker"));
    }
    loop {
        let marker = byte(input)?;
        if marker != 0xff {
            return Ok(marker);
        }
    }
}

fn segment(
    input: &mut (impl Read + Seek),
    marker: u8,
    start: u64,
    file_len: u64,
) -> Result<Segment, Error> {
    let size = match marker {
        0x01 | 0xd0..=0xd9 => 0,
        0x00 => return Err(Error::InvalidJpeg("unexpected stuffed byte outside a scan")),
        _ => u64::from(u16::from_be_bytes([byte(input)?, byte(input)?]))
            .checked_sub(2)
            .ok_or(Error::InvalidJpeg("invalid segment length"))?,
    };
    let data_start = input.stream_position()?;
    let data_end = data_start
        .checked_add(size)
        .filter(|end| *end <= file_len)
        .ok_or(Error::InvalidJpeg(
            "segment runs beyond the end of the file",
        ))?;
    Ok(Segment {
        marker,
        start,
        data: data_start..data_end,
    })
}

pub(super) const EXV_HEADER: &[u8] = b"\xff\x01Exiv2";

pub(crate) fn detect(head: &[u8]) -> bool {
    head.starts_with(b"\xff\xd8") || head.starts_with(EXV_HEADER)
}

pub(crate) fn create_sidecar(
    output: &mut impl Write,
    edits: &[crate::Edit],
    options: &crate::WriteOptions,
) -> Result<crate::WriteReport, Error> {
    let mut input = std::io::Cursor::new(b"\xff\x01Exiv2\xff\xd9");
    let mut data = Vec::new();
    let report = rewrite(&mut input, &mut data, edits, options)?;
    if report.changed() {
        output.write_all(&data)?;
    }
    Ok(report)
}

pub(super) fn header(input: &mut (impl Read + Seek)) -> Result<(Vec<Segment>, u64, bool), Error> {
    let file_len = input.seek(SeekFrom::End(0))?;
    input.rewind()?;
    if file_len < 2 {
        return Err(Error::UnsupportedFormat);
    }
    let exv = match [byte(input)?, byte(input)?] {
        [0xff, 0xd8] => false,
        [0xff, 1] if file_len >= EXV_HEADER.len() as u64 => {
            let mut rest = [0; 5];
            input.read_exact(&mut rest)?;
            if rest != EXV_HEADER[2..] {
                return Err(Error::UnsupportedFormat);
            }
            true
        }
        _ => return Err(Error::UnsupportedFormat),
    };

    let mut segments = Vec::new();
    loop {
        if segments.len() == MAX_HEADER_SEGMENTS {
            return Err(Error::LimitExceeded("JPEG header segment count"));
        }
        let start = input.stream_position()?;
        let code = marker(input)?;
        let part = segment(input, code, start, file_len)?;
        input.seek(SeekFrom::Start(part.data.end))?;
        segments.push(part);
        if matches!(code, 0xda | 0xd9) {
            return Ok((segments, file_len, exv));
        }
    }
}

fn entropy_marker(input: &mut impl BufRead) -> Result<u8, Error> {
    loop {
        let buffer = input.fill_buf()?;
        if buffer.is_empty() {
            return Err(Error::InvalidJpeg("missing end-of-image marker"));
        }
        if let Some(index) = buffer.iter().position(|byte| *byte == 0xff) {
            input.consume(index + 1);
            let mut code = byte(input)?;
            while code == 0xff {
                code = byte(input)?;
            }
            if !matches!(code, 0x00 | 0xd0..=0xd7) {
                return Ok(code);
            }
        } else {
            let size = buffer.len();
            input.consume(size);
        }
    }
}

/// Walks the scans to the end-of-image marker and returns where the data
/// after it, the trailer, starts.
pub(super) fn verify_scan(
    input: &mut (impl Read + Seek),
    first_scan: &Segment,
    file_len: u64,
) -> Result<u64, Error> {
    input.seek(SeekFrom::Start(first_scan.data.end))?;
    let mut input = BufReader::new(input);
    let mut code = first_scan.marker;
    loop {
        if code == 0xd9 {
            return Ok(input.stream_position()?);
        }
        let from_entropy = matches!(code, 0xda | 0xdc);
        let start = input.stream_position()?;
        code = if from_entropy {
            entropy_marker(&mut input)?
        } else {
            marker(&mut input)?
        };
        if matches!(code, 0xe0..=0xef) {
            return Err(Error::UnsafeRewrite(
                "application data after the first scan",
            ));
        }
        let part = segment(&mut input, code, start, file_len)?;
        input.seek(SeekFrom::Start(part.data.end))?;
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Density {
    pub unit: u8,
    pub x: u16,
    pub y: u16,
}

fn number(group: Group, name: &'static str, number: impl Into<u64>) -> Tag {
    Tag::new(group, name, Value::Unsigned(number.into()))
}

fn jfif(bytes: &[u8], output: &mut Metadata) {
    let Some(header) = bytes.get(5..14) else {
        return;
    };
    let group = Group::Jfif;
    let mut version = Tag::new(
        group,
        "JFIFVersion",
        Value::Text(format!("{} {}", header[0], header[1])),
    );
    version.display = Some(format!("{}.{:02}", header[0], header[1]));
    output.tags.push(version);
    let mut unit = number(group, "ResolutionUnit", header[2]);
    unit.display = Some(match header[2] {
        0 => "None".into(),
        1 => "inches".into(),
        2 => "cm".into(),
        unknown => format!("Unknown ({unknown})"),
    });
    output.tags.extend([
        unit,
        number(
            group,
            "XResolution",
            u16::from_be_bytes([header[3], header[4]]),
        ),
        number(
            group,
            "YResolution",
            u16::from_be_bytes([header[5], header[6]]),
        ),
    ]);
}

fn frame(marker: u8, bytes: &[u8], output: &mut Metadata) {
    let [precision, h1, h2, w1, w2, components, rest @ ..] = bytes else {
        return;
    };
    let width = u16::from_be_bytes([*w1, *w2]);
    let height = u16::from_be_bytes([*h1, *h2]);
    let group = Group::File;
    let mut encoding = number(group, "EncodingProcess", marker - 0xc0);
    encoding.display = Some(
        match marker {
            0xc0 => "Baseline DCT, Huffman coding",
            0xc1 => "Extended sequential DCT, Huffman coding",
            0xc2 => "Progressive DCT, Huffman coding",
            0xc3 => "Lossless, Huffman coding",
            0xc5 => "Differential sequential DCT, Huffman coding",
            0xc6 => "Differential progressive DCT, Huffman coding",
            0xc7 => "Differential lossless, Huffman coding",
            0xc9 => "Extended sequential DCT, arithmetic coding",
            0xca => "Progressive DCT, arithmetic coding",
            0xcb => "Lossless, arithmetic coding",
            0xcd => "Differential sequential DCT, arithmetic coding",
            0xce => "Differential progressive DCT, arithmetic coding",
            _ => "Differential lossless, arithmetic coding",
        }
        .into(),
    );
    output.tags.extend([
        number(group, "ImageWidth", width),
        number(group, "ImageHeight", height),
        encoding,
        number(group, "BitsPerSample", *precision),
        number(group, "ColorComponents", *components),
    ]);
    if let [1, y, _, 2, cb, _, 3, cr, _, ..] = rest
        && *components == 3
        && cb == cr
        && cb >> 4 != 0
        && cb & 15 != 0
        && y >> 4 != 0
        && y & 15 != 0
        && (y >> 4) % (cb >> 4) == 0
        && (y & 15) % (cb & 15) == 0
    {
        let x = (y >> 4) / (cb >> 4);
        let y = (y & 15) / (cb & 15);
        let mut tag = Tag::new(group, "YCbCrSubSampling", Value::Text(format!("{x} {y}")));
        tag.display = Some(match (x, y) {
            (1, 1) => "YCbCr4:4:4 (1 1)".into(),
            (2, 1) => "YCbCr4:2:2 (2 1)".into(),
            (2, 2) => "YCbCr4:2:0 (2 2)".into(),
            (1, 2) => "YCbCr4:4:0 (1 2)".into(),
            (4, 1) => "YCbCr4:1:1 (4 1)".into(),
            (4, 2) => "YCbCr4:1:0 (4 2)".into(),
            _ => format!("Unknown ({x} {y})"),
        });
        output.tags.push(tag);
    }
}

/// Whether EXIF data starts with a TIFF header; one that does not continues
/// the EXIF segment before it (the reference's multi-segment EXIF).
pub(super) fn is_tiff(data: &[u8]) -> bool {
    data.starts_with(b"MM\0\x2a") || data.starts_with(b"II\x2a\0")
}

pub(crate) fn read(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
) -> Result<Metadata, Error> {
    let (segments, file_len, exv) = header(input)?;
    let mut output = if exv {
        crate::formats::blocks::file("EXV", "EXV", "image/x-exv")
    } else {
        crate::formats::blocks::file("JPEG", "JPG", "image/jpeg")
    };
    let mut budget = options.max_metadata_bytes;
    let mut irb: Option<(u64, Vec<u8>)> = None;
    let mut standard_iptc = true;
    let mut iptc_count = 0;
    // ICC chunks by sequence number, with the declared chunk count
    let mut icc_chunks: Vec<(u8, u8, u64, Vec<u8>)> = Vec::new();
    let mut extended: Extended = BTreeMap::new();
    let mut mpf_images = Vec::new();
    let mut fpxr = crate::formats::fpx::Fpxr::default();
    let mut app_state = app::State::default();
    let mut jumbf = jumbf::App11::default();
    let mut jps = false;
    let mut flir = crate::makernotes::flir::Chunks::default();
    let warn = |output: &mut Metadata, offset: u64, message: String| {
        output.diagnostics.push(Diagnostic {
            location: None,
            offset,
            message,
        });
    };
    // EXIF continuation segments already joined to the one before them
    let mut joined = 0;
    for (index, part) in segments.iter().enumerate() {
        if joined > index {
            continue;
        }
        if matches!(part.marker, 0xe0..=0xef | 0xfe) {
            budget = budget
                .checked_sub(part.data.end - part.data.start)
                .ok_or(Error::LimitExceeded("JPEG metadata bytes"))?;
        }
        let next_marker = segments.get(index + 1).map(|next| next.marker);
        match part.marker {
            0xe1 => {
                let bytes = part.bytes(input)?;
                if let Some(packet) = bytes.strip_prefix(XMP_ID) {
                    for message in xmp::extract(packet, &mut output) {
                        warn(&mut output, part.start, message);
                    }
                } else if bytes.starts_with(b"FLIR\0") && bytes.len() >= 8 {
                    if let Some(data) = flir.add(&bytes, &mut output) {
                        crate::makernotes::flir::fff(
                            &data,
                            "APP1",
                            options.unknown_tags,
                            &mut output,
                        );
                    }
                } else if let Some(chunk) = bytes.strip_prefix(XMP_EXTENSION_ID) {
                    // GUID, total size and offset, then the data
                    match chunk {
                        _ if chunk.len() <= 40 => {
                            warn(
                                &mut output,
                                part.start,
                                "Invalid extended XMP segment".into(),
                            );
                        }
                        _ if !chunk[..32].iter().all(u8::is_ascii_alphanumeric) => {
                            warn(&mut output, part.start, "Invalid extended XMP GUID".into());
                        }
                        _ => {
                            let number = |at: usize| {
                                u32::from_be_bytes(chunk[at..at + 4].try_into().expect("4 bytes"))
                            };
                            let (size, offset) = (number(32), number(36));
                            let entry = extended
                                .entry(chunk[..32].to_vec())
                                .or_insert_with(|| (size, BTreeMap::new()));
                            if entry.0 != size {
                                warn(
                                    &mut output,
                                    part.start,
                                    "Inconsistent extended XMP size".into(),
                                );
                            }
                            entry.0 = size;
                            entry.1.insert(offset, chunk[40..].to_vec());
                        }
                    }
                } else if let Some((skip, warning)) = exif_header(&bytes) {
                    if let Some(message) = warning {
                        warn(&mut output, part.start, message.into());
                    }
                    let mut tiff = bytes[skip..].to_vec();
                    joined = index + 1;
                    while let Some(next) = segments.get(joined).filter(|next| next.marker == 0xe1) {
                        let more = next.bytes(input)?;
                        let Some(more) = more.strip_prefix(EXIF_ID).filter(|more| !is_tiff(more))
                        else {
                            break;
                        };
                        if joined == index + 1 {
                            warn(
                                &mut output,
                                part.start,
                                "[minor] File contains multi-segment EXIF".into(),
                            );
                        }
                        budget = budget
                            .checked_sub(next.data.end - next.data.start)
                            .ok_or(Error::LimitExceeded("JPEG metadata bytes"))?;
                        tiff.extend_from_slice(more);
                        joined += 1;
                    }
                    if let Err(error) =
                        exif::extract(&tiff, part.data.start + skip as u64, &mut output, options)
                    {
                        output.diagnostics.push(Diagnostic {
                            location: None,
                            offset: part.start,
                            message: error.to_string(),
                        });
                    }
                    outside_thumbnail(input, file_len, &mut output, &mut budget)?;
                }
            }
            0xe0 => {
                let bytes = part.bytes(input)?;
                if bytes.starts_with(b"JFIF\0") {
                    jfif(&bytes, &mut output);
                } else if let Some(image) = bytes
                    .strip_prefix(b"JFXX\0\x10")
                    .filter(|image| image.starts_with(&[0xff, 0xd8]))
                {
                    output.tags.push(Tag::new(
                        Group::Jfxx,
                        "ThumbnailImage",
                        Value::Bytes(image.to_vec()),
                    ));
                } else if crw::detect(&bytes) {
                    // old Canon compacts keep a CIFF heap here
                    let found = crw::read(&mut io::Cursor::new(&bytes[..]), options)?;
                    let heap = found
                        .tags
                        .into_iter()
                        .filter(|tag| tag.group != Group::File);
                    output.tags.extend(heap.map(|mut tag| {
                        // the reference's group for a segment's heap
                        tag.location = Some("CIFF".into());
                        tag
                    }));
                    output.diagnostics.extend(found.diagnostics);
                } else {
                    app::app0(&bytes, &mut output);
                }
            }
            0xe2 => {
                let bytes = part.bytes(input)?;
                if let Some([sequence, count, rest @ ..]) = bytes.strip_prefix(ICC_ID) {
                    icc_chunks.push((*sequence, *count, part.start, rest.to_vec()));
                } else if bytes.starts_with(b"FPXR\0") {
                    let last = !next_is_fpxr(input, &segments, index)?;
                    fpxr.segment(&bytes, last, part.start, &mut output, options);
                } else if let Some(rest) = bytes.strip_prefix(b"MPF\0") {
                    // the image offsets count from the MPF TIFF header
                    match mpf::extract(rest, part.data.start + 4, &mut output) {
                        Ok(found) => mpf_images.extend(found),
                        Err(message) => warn(&mut output, part.start, message),
                    }
                } else {
                    app::app2(&bytes, &mut app_state, &mut output);
                }
                if next_marker != Some(0xe2) {
                    app::preview(&mut app_state, &mut output);
                }
            }
            0xe3 => {
                jps |= app::app3(&part.bytes(input)?, &mut app_state, &mut output);
                if next_marker != Some(0xe4) {
                    app::preview(&mut app_state, &mut output);
                }
            }
            0xe4 => {
                let bytes = part.bytes(input)?;
                if bytes.starts_with(b"FPXR\0") {
                    let last = !next_is_fpxr(input, &segments, index)?;
                    fpxr.segment(&bytes, last, part.start, &mut output, options);
                } else {
                    app::app4(&bytes, &mut app_state, part.start, &mut output, options);
                }
                if next_marker != Some(0xe5) {
                    app::preview(&mut app_state, &mut output);
                }
            }
            0xe5 => app::app5(&part.bytes(input)?, &mut app_state, &mut output),
            0xe6 => app::app6(&part.bytes(input)?, part.data.start, &mut output, options),
            0xe8 => app::app8(&part.bytes(input)?, &mut output),
            0xe9 => app::app9(&part.bytes(input)?, part.start, &mut output),
            0xea => app::app10(&part.bytes(input)?, &mut output),
            0xeb => {
                let bytes = part.bytes(input)?;
                if !bytes.starts_with(b"HDR_RI ") {
                    jumbf.segment(&bytes, part.data.start, &mut output, options);
                    continue;
                }
                let continues = match segments.get(index + 1) {
                    Some(next) if next.marker == 0xeb => next.bytes(input)?.starts_with(b"HDR_RI "),
                    _ => false,
                };
                app::app11(&bytes, continues, &mut app_state, part.start, &mut output);
            }
            0xec => app::app12(&part.bytes(input)?, part.start, &mut output),
            0xee => app::app14(&part.bytes(input)?, &mut output),
            0xef => app::app15(&part.bytes(input)?, &mut output),
            0xed => {
                let bytes = part.bytes(input)?;
                if let Some((_, combined)) = &mut irb {
                    // a continuation segment, checked below before it was queued
                    combined.extend_from_slice(&bytes[PHOTOSHOP_ID.len()..]);
                } else if let Some(rest) = bytes.strip_prefix(PHOTOSHOP_ID) {
                    irb = Some((part.start, rest.to_vec()));
                } else if bytes.starts_with(PHOTOSHOP_OLD_ID) {
                    irb = bytes
                        .get(PHOTOSHOP_OLD_HEADER..)
                        .map(|rest| (part.start, rest.to_vec()));
                } else {
                    app::app13(&bytes, &mut output);
                }
                // consecutive APP13 segments continue one resource stream
                let continues = match segments.get(index + 1) {
                    Some(next) if next.marker == 0xed && irb.is_some() => {
                        next.bytes(input)?.starts_with(PHOTOSHOP_ID)
                    }
                    _ => false,
                };
                if !continues && let Some((start, data)) = irb.take() {
                    for message in photoshop::extract_jpeg(
                        &data,
                        &mut standard_iptc,
                        &mut iptc_count,
                        &mut output,
                        options,
                    ) {
                        output.diagnostics.push(Diagnostic {
                            location: None,
                            offset: start,
                            message,
                        });
                    }
                }
            }
            0xc0..=0xcf if !matches!(part.marker, 0xc4 | 0xc8 | 0xcc) => {
                frame(part.marker, &part.bytes(input)?, &mut output);
            }
            0xfe => {
                let bytes = part.bytes(input)?;
                // trailing NULs go; invalid UTF-8 prints as '?', as in the reference
                let end = bytes
                    .iter()
                    .rposition(|byte| *byte != 0)
                    .map_or(0, |at| at + 1);
                let mut comment =
                    Tag::new(Group::File, "Comment", exif::fix_utf8(&bytes[..end]).into());
                comment.priority = 0;
                output.tags.push(comment);
            }
            _ => {}
        }
    }
    // a JPS segment makes the reference report a JPEG as JPS
    if jps && !exv {
        let file = crate::formats::blocks::file("JPS", "JPS", "image/x-jps");
        output.tags.splice(..3, file.tags);
    }
    let start = segments.last().map_or(0, |part| part.start);
    jumbf.finish(start, &mut output);
    extended_xmp(extended, &mut output, start);
    icc_profile(icc_chunks, &mut output, options.unknown_tags);
    mpf_images_read(input, mpf_images, &mut output, &mut budget)?;
    // trailers follow the end of the image; a stream that cannot be walked
    // to its end has none the reader trusts
    if let Some(last) = segments.last()
        && let Ok(image_end) = verify_scan(input, last, file_len)
    {
        let trailers = trailer::scan(input, image_end, file_len, true)?;
        for message in trailer::extract(
            input,
            &trailers,
            &mut output,
            &mut iptc_count,
            &mut budget,
            options,
        )? {
            warn(&mut output, image_end, message);
        }
        for message in trailer::google(input, image_end, file_len, &mut output, &mut budget)? {
            warn(&mut output, image_end, message);
        }
    }
    exif::composites(&mut output);
    app_state.composites(&mut output);
    Ok(output)
}

/// JPEG-based extensions for which the reference reports a distinct type.
pub(crate) fn photo_alias(output: &mut Metadata, extension: &str) {
    let alias = ["MPO", "THM", "INSP"]
        .into_iter()
        .find(|alias| alias.eq_ignore_ascii_case(extension));
    if let Some(alias) = alias
        && output.tags.first().is_some_and(|tag| {
            tag.group == Group::File
                && tag.name() == "FileType"
                && tag.value() == &Value::from("JPEG")
        })
    {
        output.tags[0] = Tag::new(Group::File, "FileType", alias.into());
        output.tags[1] = Tag::new(Group::File, "FileTypeExtension", alias.into());
        output.tags[1].display = Some(alias.to_ascii_lowercase());
    }
}

/// Reads an IFD1 thumbnail that lies past the EXIF segment from the file,
/// as the reference's `ExtractImage` does; its offset is absolute.
fn outside_thumbnail(
    input: &mut (impl Read + Seek),
    file_len: u64,
    output: &mut Metadata,
    budget: &mut u64,
) -> Result<(), Error> {
    let ifd1 = |name| {
        output
            .get(&crate::TagSelector::qualified(Group::Ifd1, name))
            .and_then(|tag| tag.value().as_u64())
    };
    if output
        .get(&crate::TagSelector::qualified(
            Group::Ifd1,
            "ThumbnailImage",
        ))
        .is_some()
    {
        return Ok(());
    }
    let (Some(start), Some(length)) = (ifd1("ThumbnailOffset"), ifd1("ThumbnailLength")) else {
        return Ok(());
    };
    let Some(end) = start
        .checked_add(length)
        .filter(|end| length > 0 && *end <= file_len)
    else {
        return Ok(());
    };
    let mut image = crate::formats::blocks::bytes(input, start..end, budget)?;
    if image.get(1..4) == Some(&[0xd8, 0xff, 0xdb]) {
        // the reference repairs a damaged first SOI byte
        image[0] = 0xff;
    }
    let at = output
        .tags
        .iter()
        .rposition(|tag| tag.group == Group::Ifd1)
        .map_or(output.tags.len(), |at| at + 1);
    output.tags.insert(
        at,
        Tag::new(Group::Ifd1, "ThumbnailImage", Value::Bytes(image)),
    );
    Ok(())
}

/// Whether the segment after `index` is an FPXR segment of the same marker,
/// which the reference reads before it finishes the FlashPix streams.
fn next_is_fpxr(
    input: &mut (impl Read + Seek),
    segments: &[Segment],
    index: usize,
) -> Result<bool, Error> {
    let Some(next) = segments
        .get(index + 1)
        .filter(|next| next.marker == segments[index].marker)
    else {
        return Ok(false);
    };
    Ok(next.bytes(input)?.starts_with(b"FPXR\0"))
}

/// Extended XMP by GUID: the total size and the chunks by offset.
type Extended = BTreeMap<Vec<u8>, (u32, BTreeMap<u32, Vec<u8>>)>;

/// Reads the extended XMP that the standard packet names, as the reference
/// does by default, and reports the others.
fn extended_xmp(extended: Extended, output: &mut Metadata, offset: u64) {
    let good = output
        .get(&crate::TagSelector::named("HasExtendedXMP"))
        .map(|tag| tag.value().to_string())
        .unwrap_or_default();
    for (guid, (size, chunks)) in extended {
        let guid = String::from_utf8_lossy(&guid).into_owned();
        let mut data = Vec::new();
        let mut at = 0u32;
        while at < size {
            let Some(chunk) = chunks.get(&at) else {
                break;
            };
            data.extend_from_slice(chunk);
            at = at.saturating_add(u32::try_from(chunk.len()).unwrap_or(u32::MAX));
            if chunk.is_empty() {
                break;
            }
        }
        let mut messages = Vec::new();
        if at != size {
            messages.push(format!("Incomplete extended XMP (GUID {guid})"));
        } else if guid == good {
            messages = xmp::extract(&data, output);
        } else {
            messages.push(format!("Ignored non-standard extended XMP (GUID {guid})"));
        }
        for message in messages {
            output.diagnostics.push(Diagnostic {
                location: None,
                offset,
                message,
            });
        }
    }
}

/// Reads the images MPF lists place in the file, as the reference does when
/// it extracts binary data: the first large thumbnail is `PreviewImage` and
/// the others take their entry's `MPImage` group name; the first entry, the
/// main image, is looked at last. Images count against the metadata budget
/// like any other block.
fn mpf_images_read(
    input: &mut (impl Read + Seek),
    mut images: Vec<mpf::Image>,
    output: &mut Metadata,
    budget: &mut u64,
) -> Result<(), Error> {
    let file_len = input.seek(SeekFrom::End(0))?;
    if !images.is_empty() {
        images.rotate_left(1);
    }
    let mut did_preview = false;
    for image in images {
        if image.start == 0 || image.length == 0 {
            continue;
        }
        let preview = !did_preview && image.kind & 0x0f_0000 == 0x01_0000;
        did_preview |= preview;
        let name = if preview {
            "PreviewImage"
        } else {
            image.location.as_str()
        };
        // a plain read of the reference lists an image outside the file
        // without a warning; only extracting it with `-b` warns
        let Some(range) = image
            .start
            .checked_add(image.length)
            .filter(|end| *end <= file_len)
            .map(|end| image.start..end)
        else {
            continue;
        };
        let bytes = crate::formats::blocks::bytes(input, range, budget)?;
        let mut tag = Tag::new(Group::Mpf, name, Value::Bytes(bytes));
        tag.location = Some(image.location.as_str().into());
        output.tags.push(tag);
    }
    Ok(())
}

/// Joins ICC chunks as the reference does: the first chunk sets the total,
/// a chunk with another total ends the set, duplicates are appended, and the
/// profile is decoded once as many chunks as the total have arrived.
fn icc_profile(chunks: Vec<(u8, u8, u64, Vec<u8>)>, output: &mut Metadata, unknown_tags: bool) {
    let warn = |output: &mut Metadata, offset, message: &str| {
        output.diagnostics.push(Diagnostic {
            location: None,
            offset,
            message: message.into(),
        });
    };
    let mut total = None;
    let mut count: Option<usize> = None;
    let mut slots: Vec<Option<Vec<u8>>> = vec![None; 256];
    let mut last = 0;
    for (number, chunks_total, start, data) in chunks {
        last = start;
        match total {
            Some(total) if total != chunks_total => count = None,
            Some(_) => {}
            None => {
                total = Some(chunks_total);
                count = Some(0);
                if chunks_total == 0 {
                    warn(output, start, "ICC_Profile chunk count is zero");
                }
            }
        }
        let Some(seen) = count.as_mut() else {
            warn(output, start, "Invalid or extraneous ICC_Profile chunk(s)");
            continue;
        };
        match &mut slots[usize::from(number)] {
            Some(slot) => {
                warn(output, start, "Duplicate ICC_Profile chunk number(s)");
                slot.extend(data);
            }
            slot => *slot = Some(data),
        }
        *seen += 1;
        if *seen >= usize::from(chunks_total) {
            count = None;
            let data: Vec<u8> = slots
                .iter_mut()
                .filter_map(Option::take)
                .flatten()
                .collect();
            for message in icc::extract(&data, output, unknown_tags) {
                warn(output, start, &message);
            }
        }
    }
    if count.is_some() {
        warn(output, last, "[minor] Incomplete ICC_Profile record");
    }
}
