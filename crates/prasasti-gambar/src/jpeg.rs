use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::ops::Range;

use crate::{
    Diagnostic, Edit, EditOutcome, Error, Group, Metadata, ReadOptions, Tag, TagSelector, Value,
    WriteOptions, WriteReport,
};
use crate::{exif, icc, iptc, photoshop};

const EXIF_ID: &[u8] = b"Exif\0\0";
const ICC_ID: &[u8] = b"ICC_PROFILE\0";
pub(crate) const PHOTOSHOP_ID: &[u8] = b"Photoshop 3.0\0";
const PHOTOSHOP_OLD_ID: &[u8] = b"Adobe_Photoshop2.5:";
// the old header is followed by eight bytes the reference skips
const PHOTOSHOP_OLD_HEADER: usize = 27;
const MAX_HEADER_SEGMENTS: usize = 4096;

struct Segment {
    marker: u8,
    start: u64,
    data: Range<u64>,
}

impl Segment {
    fn bytes(&self, input: &mut (impl Read + Seek)) -> Result<Vec<u8>, Error> {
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

fn header(input: &mut (impl Read + Seek)) -> Result<(Vec<Segment>, u64), Error> {
    let file_len = input.seek(SeekFrom::End(0))?;
    input.rewind()?;
    if file_len < 2 || [byte(input)?, byte(input)?] != [0xff, 0xd8] {
        return Err(Error::UnsupportedFormat);
    }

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
            return Ok((segments, file_len));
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

fn verify_scan(
    input: &mut (impl Read + Seek),
    first_scan: &Segment,
    file_len: u64,
) -> Result<(), Error> {
    input.seek(SeekFrom::Start(first_scan.data.end))?;
    let mut input = BufReader::new(input);
    let mut code = first_scan.marker;
    loop {
        if code == 0xd9 {
            return if input.stream_position()? == file_len {
                Ok(())
            } else {
                Err(Error::UnsafeRewrite("data follows the end-of-image marker"))
            };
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

pub(crate) fn read(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
) -> Result<Metadata, Error> {
    let (segments, _) = header(input)?;
    let mut output = Metadata::default();
    output.tags.extend([
        Tag::new(Group::File, "FileType", "JPEG".into()),
        Tag::new(Group::File, "FileTypeExtension", "JPG".into()),
        Tag::new(Group::File, "MIMEType", "image/jpeg".into()),
    ]);
    output.tags[1].display = Some("jpg".into());
    let mut budget = options.max_metadata_bytes;
    let mut irb: Option<(u64, Vec<u8>)> = None;
    // ICC chunks by sequence number, with the declared chunk count
    let mut icc_chunks: Vec<(u8, u8, u64, Vec<u8>)> = Vec::new();
    for (index, part) in segments.iter().enumerate() {
        if matches!(part.marker, 0xe0 | 0xe1 | 0xe2 | 0xed | 0xfe) {
            budget = budget
                .checked_sub(part.data.end - part.data.start)
                .ok_or(Error::LimitExceeded("JPEG metadata bytes"))?;
        }
        match part.marker {
            0xe1 => {
                let bytes = part.bytes(input)?;
                if let Some(bytes) = bytes.strip_prefix(EXIF_ID)
                    && let Err(error) = exif::extract(
                        bytes,
                        part.data.start + EXIF_ID.len() as u64,
                        &mut output,
                        options,
                    )
                {
                    output.diagnostics.push(Diagnostic {
                        offset: part.start,
                        message: error.to_string(),
                    });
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
                }
            }
            0xe2 => {
                let bytes = part.bytes(input)?;
                if let Some([sequence, count, rest @ ..]) = bytes.strip_prefix(ICC_ID) {
                    icc_chunks.push((*sequence, *count, part.start, rest.to_vec()));
                }
            }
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
                }
                // consecutive APP13 segments continue one resource stream
                let continues = match segments.get(index + 1) {
                    Some(next) if next.marker == 0xed && irb.is_some() => {
                        next.bytes(input)?.starts_with(PHOTOSHOP_ID)
                    }
                    _ => false,
                };
                if !continues && let Some((start, data)) = irb.take() {
                    for message in photoshop::extract(&data, true, &mut output) {
                        output.diagnostics.push(Diagnostic {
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
                let end = bytes
                    .iter()
                    .position(|byte| *byte == 0)
                    .unwrap_or(bytes.len());
                output.tags.push(Tag::new(
                    Group::File,
                    "Comment",
                    String::from_utf8_lossy(&bytes[..end]).into_owned().into(),
                ));
            }
            _ => {}
        }
    }
    icc_profile(icc_chunks, &mut output);
    exif::composites(&mut output);
    iptc::composites(&mut output);
    Ok(output)
}

/// Joins ICC chunks in sequence order and decodes the profile.
fn icc_profile(mut chunks: Vec<(u8, u8, u64, Vec<u8>)>, output: &mut Metadata) {
    let Some(&(_, count, start, _)) = chunks.first() else {
        return;
    };
    chunks.sort_by_key(|chunk| chunk.0);
    let ordered = chunks.len() == usize::from(count)
        && chunks
            .iter()
            .enumerate()
            .all(|(index, chunk)| usize::from(chunk.0) == index + 1);
    if !ordered {
        // shortcut: the reference also reads partly valid chunk sets
        output.diagnostics.push(Diagnostic {
            offset: start,
            message: "Invalid or extraneous ICC_Profile chunk(s)".into(),
        });
        return;
    }
    let data: Vec<u8> = chunks.into_iter().flat_map(|chunk| chunk.3).collect();
    for message in icc::extract(&data, output) {
        output.diagnostics.push(Diagnostic {
            offset: start,
            message,
        });
    }
}

pub(crate) fn rewrite(
    input: &mut (impl Read + Seek),
    output: &mut impl Write,
    edits: &[Edit],
    options: &WriteOptions,
) -> Result<WriteReport, Error> {
    let (segments, file_len) = header(input)?;
    let mut existing = None;
    let mut density = None;
    let mut insert_at = 2;
    let mut multiple_exif = false;
    let mut multipicture = false;
    // runs of consecutive Photoshop APP13 segments: (first, last, combined data)
    let mut irbs: Vec<(usize, usize, Vec<u8>)> = Vec::new();
    let mut old_irb = false;
    for (index, part) in segments.iter().enumerate() {
        match part.marker {
            0xe0 => {
                let bytes = part.bytes(input)?;
                if let [b'J', b'F', b'I', b'F', 0, _, _, unit, x1, x2, y1, y2, ..] =
                    bytes.as_slice()
                {
                    density = Some(Density {
                        unit: *unit,
                        x: u16::from_be_bytes([*x1, *x2]),
                        y: u16::from_be_bytes([*y1, *y2]),
                    });
                    if part.start == insert_at {
                        insert_at = part.data.end;
                    }
                }
            }
            0xe1 => {
                let bytes = part.bytes(input)?;
                if bytes.starts_with(EXIF_ID) {
                    if existing.is_some() {
                        multiple_exif = true;
                    } else {
                        existing = Some((part, bytes));
                    }
                }
            }
            0xe2 if part.bytes(input)?.starts_with(b"MPF\0") => {
                multipicture = true;
            }
            0xed => {
                let bytes = part.bytes(input)?;
                if let Some(rest) = bytes.strip_prefix(PHOTOSHOP_ID) {
                    match irbs.last_mut() {
                        Some((_, last, data)) if *last + 1 == index => {
                            *last = index;
                            data.extend_from_slice(rest);
                        }
                        _ => irbs.push((index, index, rest.to_vec())),
                    }
                } else if bytes.starts_with(PHOTOSHOP_OLD_ID) {
                    old_irb = true;
                }
            }
            _ => {}
        }
    }

    // route each edit to the first metadata family that writes it, as the
    // reference prefers EXIF over IPTC
    let mut exif_edits = Vec::new();
    let mut iptc_edits: Vec<(&TagSelector, Option<&Value>)> = Vec::new();
    let mut routes = Vec::with_capacity(edits.len());
    for edit in edits {
        let selector = match edit {
            Edit::ClearExif => None,
            Edit::Set(selector, _) | Edit::Remove(selector) => Some(selector),
        };
        if selector.is_none_or(exif::writes) {
            exif_edits.push(edit.clone());
            routes.push(false);
        } else if let Some(selector) = selector.filter(|selector| iptc::writes(selector)) {
            let value = match edit {
                Edit::Set(_, value) => Some(value),
                _ => None,
            };
            iptc_edits.push((selector, value));
            routes.push(true);
        } else {
            return Err(Error::UnsupportedTag(
                selector.expect("checked above").clone(),
            ));
        }
    }

    let before = existing.as_ref().map(|(_, bytes)| &bytes[EXIF_ID.len()..]);
    let (replacement, exif_report) = exif::apply(before, &exif_edits, options, density)?;
    let mut new_irb = None;
    let mut iptc_applied = Vec::new();
    if !iptc_edits.is_empty() {
        if irbs.len() > 1 || old_irb {
            return Err(Error::UnsafeRewrite(
                "multiple or legacy Photoshop segments",
            ));
        }
        let irb = irbs.first().map(|(_, _, data)| data.as_slice());
        let block = irb.map(photoshop::iptc_block).transpose()?.flatten();
        let (new_iptc, applied) = iptc::apply(block, &iptc_edits)?;
        iptc_applied = applied;
        new_irb = new_iptc
            .map(|block| photoshop::with_iptc(irb.unwrap_or_default(), &block))
            .transpose()?;
    }
    let (mut exif_outcomes, mut iptc_outcomes) = (
        exif_report.outcomes().iter(),
        iptc_applied.iter().map(|applied| {
            if *applied {
                EditOutcome::Applied
            } else {
                EditOutcome::Absent
            }
        }),
    );
    let report = WriteReport {
        outcomes: routes
            .iter()
            .map(|iptc| {
                if *iptc {
                    iptc_outcomes.next()
                } else {
                    exif_outcomes.next().copied()
                }
                .expect("one outcome per routed edit")
            })
            .collect(),
    };
    if !report.changed() {
        input.rewind()?;
        io::copy(input, output)?;
        return Ok(report);
    }
    if (exif_report.changed() && multiple_exif) || multipicture {
        return Err(Error::UnsafeRewrite(
            "multiple EXIF segments or MPF offsets",
        ));
    }
    verify_scan(
        input,
        segments.last().expect("header ends at SOS or EOI"),
        file_len,
    )?;

    // (start, end, bytes) replacements in output order
    let mut splices: Vec<(u64, u64, Vec<u8>)> = Vec::new();
    if exif_report.changed() {
        let mut bytes = Vec::new();
        if let Some(tiff) = replacement {
            let size =
                u16::try_from(2 + EXIF_ID.len() + tiff.len()).map_err(|_| Error::ExifTooLarge)?;
            bytes.extend([0xff, 0xe1]);
            bytes.extend(size.to_be_bytes());
            bytes.extend(EXIF_ID);
            bytes.extend(tiff);
        }
        let (start, end) = existing
            .as_ref()
            .map_or((insert_at, insert_at), |(part, _)| {
                (part.start, part.data.end)
            });
        splices.push((start, end, bytes));
    }
    if let Some(irb) = new_irb {
        let (start, end) = if let Some((first, last, _)) = irbs.first() {
            (segments[*first].start, segments[*last].data.end)
        } else {
            // the reference creates APP13 after JFIF APP0 and EXIF APP1
            let exif_end = existing.as_ref().map_or(0, |(part, _)| part.data.end);
            let at = segments
                .iter()
                .find(|part| part.start >= exif_end && part.marker != 0xe0)
                .expect("header ends at SOS or EOI")
                .start;
            (at, at)
        };
        splices.push((start, end, photoshop_segments(&irb)));
    }
    splices.sort_by_key(|(start, _, _)| *start);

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

/// Splits IRB data over as many APP13 segments as it needs, each with the
/// Photoshop header, as the reference does.
fn photoshop_segments(irb: &[u8]) -> Vec<u8> {
    const MAX_DATA: usize = 0xfffd - PHOTOSHOP_ID.len();
    let mut out = Vec::with_capacity(irb.len() + 18);
    for chunk in irb.chunks(MAX_DATA) {
        let size = u16::try_from(2 + PHOTOSHOP_ID.len() + chunk.len()).expect("chunk fits");
        out.extend([0xff, 0xed]);
        out.extend(size.to_be_bytes());
        out.extend(PHOTOSHOP_ID);
        out.extend(chunk);
    }
    out
}
