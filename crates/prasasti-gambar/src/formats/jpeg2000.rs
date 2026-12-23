//! JPEG 2000 and JPEG XL share ISO base media framing and metadata boxes.

use std::io::{Read, Seek, SeekFrom, Write};

mod jbrd;

use super::{
    blocks::{self, Family},
    boxes::{self, BoxHeader, u32be},
    jumbf,
};
use crate::{
    Diagnostic, Edit, EditOutcome, Error, Group, Metadata, ReadOptions, Tag, Value, WriteOptions,
    WriteReport, exif, xmp,
};

const JP2: &[u8] = b"\0\0\0\x0cjP  \r\n\x87\n";
const JP2_ALT: &[u8] = b"\0\0\0\x0cjP\x1a\x1a\r\n\x87\n";
const JXL: &[u8] = b"\0\0\0\x0cJXL \r\n\x87\n";
const J2C: &[u8] = b"\xff\x4f\xff\x51";
const JXLC: &[u8] = b"\xff\x0a";
const UUID_EXIF: &[u8] = b"JpgTiffExif->JP2";
const UUID_GEO: &[u8] = b"\xb1\x4b\xf8\xbd\x08\x3d\x4b\x43\xa5\xae\x8c\xd7\xd5\xa6\xce\x03";
const UUID_IPTC: &[u8] = b"\x33\xc7\xa4\xd2\xb8\x1d\x47\x23\xa0\xba\xf1\xa3\xe0\x97\xad\x38";
const UUID_XMP: &[u8] = b"\xbe\x7a\xcf\xcb\x97\xa9\x42\xe8\x9c\x71\x99\x94\x91\xe3\xaf\xac";
const UUID_PHOTOSHOP: &[u8] = b"\x2c\x4c\x01\x00\x85\x04\x40\xb9\xa0\x3e\x56\x21\x48\xd6\xdf\xeb";

const METHODS: &[&str] = &[
    "",
    "Enumerated",
    "Restricted ICC",
    "Any ICC",
    "Vendor Color",
];
const APPROXIMATIONS: &[&str] = &[
    "Not Specified",
    "Accurate",
    "Exceptional Quality",
    "Reasonable Quality",
    "Poor Quality",
];
const COLOR_SPACES: &[(u32, &str)] = &[
    (0, "Bi-level"),
    (1, "YCbCr(1)"),
    (3, "YCbCr(2)"),
    (4, "YCbCr(3)"),
    (9, "PhotoYCC"),
    (11, "CMY"),
    (12, "CMYK"),
    (13, "YCCK"),
    (14, "CIELab"),
    (15, "Bi-level(2)"),
    (16, "sRGB"),
    (17, "Grayscale"),
    (18, "sYCC"),
    (19, "CIEJab"),
    (20, "e-sRGB"),
    (21, "ROMM-RGB"),
    (22, "YPbPr(1125/60)"),
    (23, "YPbPr(1250/50)"),
    (24, "e-sYCC"),
];

pub(crate) fn detect(head: &[u8]) -> bool {
    [JXL, JP2, JP2_ALT, JXLC, J2C]
        .into_iter()
        .any(|signature| head.starts_with(signature))
}

fn heading(input: &mut (impl Read + Seek)) -> Result<(u64, [u8; 12]), Error> {
    let size = input.seek(SeekFrom::End(0))?;
    input.rewind()?;
    let mut header = [0; 12];
    input.read_exact(&mut header)?;
    Ok((size, header))
}

fn tag(output: &mut Metadata, name: &str, value: impl Into<Value>, print: Option<&str>) {
    let mut tag = Tag::new(Group::Jpeg2000, name, value.into());
    tag.display = print.map(str::to_owned);
    output.tags.push(tag);
}

fn parse_jxl(data: &[u8], output: &mut Metadata) -> Option<()> {
    let data = data.strip_prefix(JXLC)?;
    let mut pos = 0;
    let mut bits = |count| {
        let mut result = 0u32;
        for bit in 0..count {
            let byte = *data.get(pos / 8)?;
            result |= u32::from((byte >> (pos % 8)) & 1) << bit;
            pos += 1;
        }
        Some(result)
    };
    fn size(bits: &mut impl FnMut(u32) -> Option<u32>, small: bool) -> Option<u32> {
        if small {
            Some((bits(5)? + 1) * 8)
        } else {
            let selector = bits(2)? as usize;
            Some(bits([9, 13, 18, 30][selector])? + 1)
        }
    }
    let small = bits(1)? != 0;
    let height = size(&mut bits, small)?;
    let ratio = bits(3)?;
    let width = if ratio == 0 {
        size(&mut bits, small)?
    } else {
        let (numerator, denominator) =
            [(1, 1), (12, 10), (4, 3), (3, 2), (16, 9), (5, 4), (2, 1)][ratio as usize - 1];
        (u64::from(height) * numerator / denominator) as u32
    };
    let orientation = if bits(1)? == 0 && bits(1)? != 0 {
        bits(3)? + 1
    } else {
        1
    };
    tag(output, "ImageWidth", width, None);
    tag(output, "ImageHeight", height, None);
    tag(
        output,
        "Orientation",
        orientation,
        Some(
            [
                "Horizontal (normal)",
                "Mirror horizontal",
                "Rotate 180",
                "Mirror vertical",
                "Mirror horizontal and rotate 270 CW",
                "Rotate 90 CW",
                "Mirror horizontal and rotate 90 CW",
                "Rotate 270 CW",
            ][orientation as usize - 1],
        ),
    );
    for tag in output.tags.iter_mut().rev().take(3) {
        tag.location = Some("JXL".into());
    }
    Some(())
}

fn read_j2c(
    input: &mut (impl Read + Seek),
    len: u64,
    options: &ReadOptions,
) -> Result<Metadata, Error> {
    let mut output = blocks::file("J2C", "J2C", "image/x-j2c");
    let mut at = 2;
    let mut budget = options.max_metadata_bytes;
    while len.saturating_sub(at) >= 4 {
        input.seek(SeekFrom::Start(at))?;
        let mut header = [0; 4];
        input.read_exact(&mut header)?;
        let [0xff, marker, high, low] = header else {
            return Err(Error::InvalidContainer("bad JPEG 2000 marker"));
        };
        if matches!(marker, 0x90 | 0x93 | 0xd9) {
            break;
        }
        let size = u64::from(u16::from_be_bytes([high, low]));
        if size < 2 || size > len - at - 2 {
            return Err(Error::InvalidContainer("truncated JPEG 2000 marker"));
        }
        let end = at + 2 + size;
        if marker == 0x51 && size >= 38 {
            let data = blocks::bytes(input, at + 4..at + 22, &mut budget)?;
            let width = u32be(&data[2..]).checked_sub(u32be(&data[10..]));
            let height = u32be(&data[6..]).checked_sub(u32be(&data[14..]));
            if let Some((width, height)) = width.zip(height) {
                output
                    .tags
                    .push(Tag::new(Group::File, "ImageWidth", width.into()));
                output
                    .tags
                    .push(Tag::new(Group::File, "ImageHeight", height.into()));
            }
        } else if marker == 0x64 && size >= 4 {
            let header = blocks::bytes(input, at + 4..at + 6, &mut budget)?;
            let reg = u16::from_be_bytes([header[0], header[1]]);
            let bytes = blocks::bytes(input, at + 6..end, &mut budget)?;
            let value = match reg {
                0 | 65535 => Value::Bytes(bytes),
                1 => Value::Text(bytes.iter().map(|&b| char::from(b)).collect()),
                _ => Value::Text(
                    String::from_utf8_lossy(&bytes)
                        .trim_end_matches('\0')
                        .to_owned(),
                ),
            };
            let mut comment = Tag::new(Group::File, "Comment", value);
            comment.priority = 0;
            output.tags.push(comment);
        }
        at = end;
    }
    exif::composites(&mut output);
    Ok(output)
}

fn brand(data: &[u8]) -> &str {
    std::str::from_utf8(data).unwrap_or_default()
}

fn brand_display(brand: &str) -> Option<&'static str> {
    match brand.trim_end_matches(' ') {
        "jp2" => Some("JPEG 2000 Image (.JP2)"),
        "jpm" => Some("JPEG 2000 Compound Image (.JPM)"),
        "jpx" => Some("JPEG 2000 with extensions (.JPX)"),
        "jxl" => Some("JPEG XL Image (.JXL)"),
        "jph" => Some("High-throughput JPEG 2000 (.JPH)"),
        _ => None,
    }
}

fn file_type(
    input: &mut (impl Read + Seek),
    boxes: &[BoxHeader],
    jxl: bool,
) -> Result<Metadata, Error> {
    let available = boxes.iter().find(|item| &item.id == b"ftyp");
    let major = available
        .filter(|item| item.data.end - item.data.start >= 4)
        .map(|item| blocks::bytes(input, item.data.start..item.data.start + 4, &mut 4))
        .transpose()?
        .unwrap_or_default();
    let (name, mime) = if jxl {
        ("JXL", "image/jxl")
    } else {
        match major.as_slice() {
            b"jpm " => ("JPM", "image/jpm"),
            b"jpx " => ("JPX", "image/jpx"),
            b"jph " => ("JPH", "image/jph"),
            _ => ("JP2", "image/jp2"),
        }
    };
    Ok(blocks::file(name, name, mime))
}

fn payload_kind(item: &BoxHeader, prefix: &[u8], jxl: bool) -> Option<(Family, usize)> {
    match (&item.id, prefix) {
        (b"Exif", _) if jxl => Some((Family::Exif, 0)),
        (b"xml ", _) if jxl => Some((Family::Xmp, 0)),
        (b"brob", kind) if jxl && kind.eq_ignore_ascii_case(b"Exif") => Some((Family::Exif, 4)),
        (b"brob", kind) if jxl && kind.eq_ignore_ascii_case(b"xml ") => Some((Family::Xmp, 4)),
        (b"uuid", UUID_EXIF | UUID_GEO) if !jxl => Some((Family::Exif, 16)),
        (b"uuid", UUID_IPTC) if !jxl => Some((Family::Iptc, 16)),
        (b"uuid", UUID_XMP) if !jxl => Some((Family::Xmp, 16)),
        (b"uuid", UUID_PHOTOSHOP) if !jxl => Some((Family::Irb, 16)),
        _ => None,
    }
}

fn lookup(
    input: &mut (impl Read + Seek),
    item: &BoxHeader,
    jxl: bool,
) -> Result<Option<(Family, usize)>, Error> {
    let mut count = match &item.id {
        b"brob" => 4,
        b"uuid" => 16,
        _ => 0,
    };
    let prefix = blocks::bytes(
        input,
        item.data.start..item.data.end.min(item.data.start + count),
        &mut count,
    )?;
    Ok(payload_kind(item, &prefix, jxl))
}

fn brotli(data: &[u8], budget: &mut u64) -> Result<Vec<u8>, Error> {
    let mut plain = Vec::new();
    brotli::Decompressor::new(data, 4096)
        .take(budget.saturating_add(1))
        .read_to_end(&mut plain)
        .map_err(|_| Error::InvalidContainer("invalid Brotli metadata box"))?;
    *budget = budget
        .checked_sub(plain.len() as u64)
        .ok_or(Error::LimitExceeded("Brotli metadata bytes"))?;
    Ok(plain)
}

fn read_jumbf(
    input: &mut (impl Read + Seek),
    item: &BoxHeader,
    output: &mut Metadata,
    options: &ReadOptions,
    budget: &mut u64,
    documents: &mut usize,
) -> Result<(), Error> {
    if &item.id == b"jumb" {
        let data = blocks::bytes(input, item.span.clone(), budget)?;
        // alignment: Jpeg2000.pm uses DirName JUMBFBox rather than JUMBF, so
        // ExifTool omits the raw JUMBF block tag in JP2/JXL containers.
        jumbf::extract(&data, item.span.start, documents, output, options);
        return Ok(());
    }
    if item.data.end - item.data.start <= 4 {
        return Ok(());
    }
    let start = item.data.start;
    let kind = blocks::bytes(input, start..start + 4, &mut 4)?;
    if !kind.eq_ignore_ascii_case(b"jumb") {
        return Ok(());
    }
    let mut warn = |message: String| {
        output.diagnostics.push(Diagnostic {
            location: None,
            offset: start,
            message,
        });
    };
    if kind != b"jumb" {
        let kind = String::from_utf8_lossy(&kind);
        warn(format!(
            "Incorrect case for Brotli '{kind}' data (should be 'jumb')"
        ));
    }
    let data = blocks::bytes(input, start + 4..item.data.end, budget)?;
    match brotli(&data, budget) {
        // alignment: ProcessBrotli omits DirLen when calling ProcessJUMB, so
        // ExifTool allocates a document for the box without emitting its nested tags.
        Ok(_) => *documents += 1,
        Err(Error::InvalidContainer("invalid Brotli metadata box")) => {
            warn("Error decoding 'jumb' brob box".into());
            warn("Try updating to IO::Uncompress::Brotli 0.004 or later".into());
        }
        Err(error) => return Err(error),
    }
    Ok(())
}

pub(super) fn exif_start(data: &[u8]) -> Option<usize> {
    if data.starts_with(b"II\x2a\0") || data.starts_with(b"MM\0\x2a") {
        return Some(0);
    }
    let offset = 4usize.checked_add(u32be(data.get(..4)?) as usize)?;
    (offset <= data.len()).then_some(offset)
}

fn metadata(
    input: &mut (impl Read + Seek),
    item: &BoxHeader,
    family: Family,
    prefix: usize,
    jxl: bool,
    budget: &mut u64,
) -> Result<(Vec<u8>, u64, Vec<u8>), Error> {
    let mut at = item.data.start + prefix as u64;
    let mut data = blocks::bytes(input, at..item.data.end, budget)?;
    if &item.id == b"brob" {
        data = brotli(&data, budget)?;
    }
    let mut header = Vec::new();
    if family == Family::Exif {
        let start = if jxl {
            exif_start(&data).ok_or(Error::InvalidContainer("invalid JPEG XL EXIF offset"))?
        } else if data.starts_with(b"Exif\0\0") {
            6
        } else {
            0
        };
        header = data[..start].to_vec();
        data.drain(..start);
        at += start as u64;
    }
    Ok((data, at, header))
}

pub(crate) fn read(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
) -> Result<Metadata, Error> {
    let (len, signature) = heading(input)?;
    if signature.starts_with(JXLC) {
        let mut output = blocks::file("JXL Codestream", "JXL", "image/jxl");
        let data = blocks::bytes(input, 0..len.min(64), &mut 64)?;
        if parse_jxl(&data, &mut output).is_none() {
            return Err(Error::InvalidContainer(
                "truncated JPEG XL codestream header",
            ));
        }
        exif::composites(&mut output);
        return Ok(output);
    }
    if signature.starts_with(J2C) {
        return read_j2c(input, len, options);
    }
    let jxl = signature == JXL;
    let list = boxes::scan(input, 12..len)?;
    let mut output = file_type(input, &list, jxl)?;
    let mut budget = options.max_metadata_bytes;
    let mut codestream = false;
    let mut documents = 0;
    let reconstruction = if jxl {
        jbrd::Layout::find(input, &list)?
    } else {
        None
    };
    for (index, item) in list.iter().enumerate() {
        if let Some(layout) = &reconstruction
            && index == layout.image()
            && !jbrd::read(input, &list, layout, &mut output, options)
        {
            // the deferred boxes are still worth reading on their own
            for &at in layout.deferred() {
                let item = &list[at];
                if let Some((family, prefix)) = lookup(input, item, jxl)? {
                    let (data, at, _) = metadata(input, item, family, prefix, jxl, &mut budget)?;
                    family.extract(&data, at, &mut output, options);
                }
            }
        }
        if reconstruction
            .as_ref()
            .is_some_and(|layout| layout.defers(index))
        {
            continue;
        }
        if let Some((family, prefix)) = lookup(input, item, jxl)? {
            let (data, at, _) = metadata(input, item, family, prefix, jxl, &mut budget)?;
            if family == Family::Iptc {
                for message in crate::iptc::extract(&data, &mut output, options.unknown_tags) {
                    output.diagnostics.push(crate::Diagnostic {
                        location: None,
                        offset: at,
                        message,
                    });
                }
            } else if family == Family::Exif && !jxl {
                let start = output.tags.len();
                family.extract(&data, at, &mut output, options);
                if let Some(relative) = output.tags[start..].iter_mut().find(|tag| {
                    tag.group == Group::Ifd0
                        && matches!(
                            tag.name(),
                            "StripOffsets" | "PreviewJXLStart" | "EmbeddedJXLStart"
                        )
                }) {
                    relative.converted = relative
                        .raw_value()
                        .as_u64()
                        .and_then(|offset| offset.checked_add(at))
                        .map(Value::Unsigned);
                }
                if let Some(last) = output.tags[start..]
                    .iter()
                    .position(|tag| tag.group == Group::File && tag.name() == "ExifByteOrder")
                    && let Some(first) = output.tags[..start]
                        .iter()
                        .position(|tag| tag.group == Group::File && tag.name() == "ExifByteOrder")
                {
                    output.tags.remove(first);
                    debug_assert!(output.tags[start + last - 1].name() == "ExifByteOrder");
                }
            } else {
                family.extract(&data, at, &mut output, options);
            }
            continue;
        }
        match &item.id {
            b"ftyp" => {
                let data = blocks::bytes(input, item.data.clone(), &mut budget)?;
                if data.len() >= 8 {
                    let major = brand(&data[..4]);
                    tag(&mut output, "MajorBrand", major, brand_display(major));
                    tag(
                        &mut output,
                        "MinorVersion",
                        format!(
                            "{:x}.{:x}.{:x}",
                            u16::from_be_bytes([data[4], data[5]]),
                            data[6],
                            data[7]
                        ),
                        None,
                    );
                    let brands = data[8..]
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .filter(|value| !value.contains(&0))
                        .map(|value| brand(value).into())
                        .collect::<Vec<_>>();
                    if !brands.is_empty() {
                        tag(&mut output, "CompatibleBrands", Value::List(brands), None);
                        output.tags.last_mut().expect("brand tag").list = true;
                    }
                }
            }
            b"jp2h" => read_header(
                input,
                item,
                &mut output,
                options,
                &mut budget,
                &mut documents,
            )?,
            b"jumb" | b"brob" => {
                read_jumbf(
                    input,
                    item,
                    &mut output,
                    options,
                    &mut budget,
                    &mut documents,
                )?;
            }
            b"jbrd" if jxl => {
                tag(&mut output, "JPEGReconstructionData", "Exists", None);
                output.tags.last_mut().expect("pushed").location = Some("JXL".into());
            }
            b"xml " | b"jp2i" if !jxl => {
                let data = blocks::bytes(input, item.data.clone(), &mut budget)?;
                if &item.id == b"jp2i" {
                    Family::Xmp.extract(&data, item.data.start, &mut output, options);
                } else if options.extract_xml_blocks {
                    tag(&mut output, "XML", Value::Bytes(data), None);
                } else {
                    let warnings = xmp::extract_xml(&data, &mut output);
                    output
                        .diagnostics
                        .extend(warnings.into_iter().map(|message| crate::Diagnostic {
                            location: None,
                            offset: item.data.start,
                            message,
                        }));
                }
            }
            b"jxlc" | b"jxlp" if jxl && !codestream => {
                let start = if &item.id == b"jxlp" {
                    let start = item.data.start + 4;
                    if start > item.data.end
                        || blocks::bytes(input, item.data.start..start, &mut 4)? != [0; 4]
                    {
                        continue;
                    }
                    start
                } else {
                    item.data.start
                };
                if start <= item.data.end {
                    let data = blocks::bytes(input, start..item.data.end.min(start + 64), &mut 64)?;
                    codestream = parse_jxl(&data, &mut output).is_some();
                }
            }
            _ => {}
        }
    }
    exif::composites(&mut output);
    Ok(output)
}

fn read_header(
    input: &mut (impl Read + Seek),
    parent: &BoxHeader,
    output: &mut Metadata,
    options: &ReadOptions,
    budget: &mut u64,
    documents: &mut usize,
) -> Result<(), Error> {
    for item in boxes::scan(input, parent.data.clone())? {
        match &item.id {
            b"jumb" | b"brob" => read_jumbf(input, &item, output, options, budget, documents)?,
            b"ihdr" => {
                let data = blocks::bytes(input, item.data, budget)?;
                if data.len() < 14 {
                    return Err(Error::InvalidContainer("truncated JPEG 2000 image header"));
                }
                tag(output, "ImageHeight", u32be(&data), None);
                tag(output, "ImageWidth", u32be(&data[4..]), None);
                tag(
                    output,
                    "NumberOfComponents",
                    u32::from(u16::from_be_bytes([data[8], data[9]])),
                    None,
                );
                let bits = data[10];
                let description = if bits == 255 {
                    "Variable".into()
                } else {
                    format!(
                        "{} Bits, {}",
                        (bits & 127) + 1,
                        if bits & 128 == 0 {
                            "Unsigned"
                        } else {
                            "Signed"
                        }
                    )
                };
                tag(
                    output,
                    "BitsPerComponent",
                    u32::from(bits),
                    Some(&description),
                );
                tag(
                    output,
                    "Compression",
                    u32::from(data[11]),
                    (data[11] == 7).then_some("JPEG 2000"),
                );
            }
            b"res " => {
                for child in boxes::scan(input, item.data)? {
                    let names = match &child.id {
                        b"resc" => [
                            "CaptureYResolution",
                            "CaptureXResolution",
                            "CaptureYResolutionUnit",
                            "CaptureXResolutionUnit",
                        ],
                        b"resd" => [
                            "DisplayYResolution",
                            "DisplayXResolution",
                            "DisplayYResolutionUnit",
                            "DisplayXResolutionUnit",
                        ],
                        _ => continue,
                    };
                    let data = blocks::bytes(input, child.data, budget)?;
                    if data.len() != 10 {
                        return Err(Error::InvalidContainer("invalid JPEG 2000 resolution box"));
                    }
                    let wide = |index| u16::from_be_bytes([data[index], data[index + 1]]);
                    for (name, index) in [(names[0], 0), (names[1], 4)] {
                        let (numerator, denominator) = (wide(index), wide(index + 2));
                        let value = if denominator == 0 {
                            Value::Text(if numerator == 0 { "undef" } else { "inf" }.into())
                        } else {
                            Value::Float(f64::from(numerator) / f64::from(denominator))
                        };
                        tag(output, name, value, None);
                    }
                    let units = [
                        "km", "100 m", "10 m", "m", "10 cm", "cm", "mm", "0.1 mm", "0.01 mm", "um",
                    ];
                    for (name, value) in names[2..].iter().zip(&data[8..]) {
                        let exponent = i32::from(*value as i8);
                        let index = usize::try_from(exponent + 3).ok();
                        tag(
                            output,
                            name,
                            exponent,
                            index.and_then(|index| units.get(index).copied()),
                        );
                    }
                }
            }
            b"colr" => {
                let data = blocks::bytes(input, item.data.clone(), budget)?;
                let [method, precedence, approx, body @ ..] = data.as_slice() else {
                    continue;
                };
                tag(
                    output,
                    "ColorSpecMethod",
                    u32::from(*method),
                    METHODS.get(usize::from(*method)).copied(),
                );
                tag(
                    output,
                    "ColorSpecPrecedence",
                    i32::from(*precedence as i8),
                    None,
                );
                tag(
                    output,
                    "ColorSpecApproximation",
                    u32::from(*approx),
                    APPROXIMATIONS.get(usize::from(*approx)).copied(),
                );
                if matches!(method, 2 | 3) {
                    Family::Icc.extract(body, item.data.start + 3, output, options);
                } else if *method == 1 && body.len() >= 4 {
                    let value = u32be(body);
                    let display = COLOR_SPACES
                        .iter()
                        .find_map(|(id, label)| (*id == value).then_some(*label));
                    tag(output, "ColorSpace", value, display);
                } else if *method != 1 {
                    tag(output, "ColorSpecData", Value::Bytes(body.to_vec()), None);
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn encode(
    family: Family,
    data: &[u8],
    jxl: bool,
    compressed: bool,
    exif_header: &[u8],
) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    // ExifTool keeps an empty compressed XMP stream when the last tag is removed.
    if data.is_empty() && !(compressed && family == Family::Xmp) {
        return Ok(out);
    }
    let id = match (family, jxl) {
        (Family::Exif, true) => b"Exif",
        (Family::Xmp, true) => b"xml ",
        (Family::Exif | Family::Iptc | Family::Xmp, false) => b"uuid",
        _ => unreachable!("not a metadata box"),
    };
    let uuid: &[u8] = match (family, jxl) {
        (Family::Exif, false) => UUID_EXIF,
        (Family::Iptc, false) => UUID_IPTC,
        (Family::Xmp, false) => UUID_XMP,
        _ => &[],
    };
    let mut body = uuid.to_vec();
    if family == Family::Exif {
        body.extend_from_slice(exif_header);
    }
    body.extend(data);
    if compressed {
        let mut compressed = id.to_vec();
        if body.is_empty() {
            // The reference's one-shot encoder uses this empty Brotli stream.
            compressed.push(0x06);
        } else {
            let mut writer = brotli::CompressorWriter::new(&mut compressed, 4096, 11, 22);
            writer.write_all(&body)?;
        }
        boxes::append(&mut out, b"brob", &compressed)?;
    } else {
        boxes::append(&mut out, id, &body)?;
    }
    Ok(out)
}

#[derive(Default)]
struct ColorEdit<'a> {
    positions: Vec<usize>,
    method: Option<u8>,
    precedence: u8,
    approximation: u8,
    space: Option<u32>,
    vendor: Option<&'a [u8]>,
}

impl<'a> ColorEdit<'a> {
    fn set(&mut self, name: &str, value: &'a Value) -> Option<()> {
        let label = |labels: &[&str]| {
            let found = match value {
                Value::Text(value) => labels
                    .iter()
                    .position(|name| name.eq_ignore_ascii_case(value)),
                _ => None,
            };
            found
                .map(|index| index as u64)
                .or_else(|| value.as_u64())
                .and_then(|value| u8::try_from(value).ok())
        };
        match name {
            "colorspecmethod" => self.method = Some(label(METHODS)?),
            "colorspecprecedence" => {
                self.precedence = match value {
                    Value::Signed(value) => i8::try_from(*value).ok()? as u8,
                    value => u8::try_from(value.as_u64()?).ok()?,
                };
            }
            "colorspecapproximation" => self.approximation = label(APPROXIMATIONS)?,
            "colorspace" => {
                self.space = match value {
                    Value::Text(value) => COLOR_SPACES
                        .iter()
                        .find_map(|(code, name)| name.eq_ignore_ascii_case(value).then_some(*code)),
                    value => Some(u32::try_from(value.as_u64()?).ok()?),
                };
                self.space?;
            }
            "colorspecdata" => {
                let Value::Bytes(bytes) = value else {
                    return None;
                };
                self.vendor = Some(bytes);
            }
            _ => return None,
        }
        Some(())
    }

    fn box_data(&self, icc: Option<&[u8]>) -> Result<Option<Vec<u8>>, &'static str> {
        if self.positions.is_empty() && icc.is_none() {
            return Ok(None);
        }
        let method = match self.method.filter(|value| *value != 0) {
            Some(method) => method,
            None if icc.is_some() => 2,
            None if self.space.is_some() => 1,
            None if self.vendor.is_some() => 4,
            None => return Err("Color space not defined"),
        };
        let mut body = vec![method, self.precedence, self.approximation];
        match method {
            1 => body.extend(self.space.ok_or("Must specify ColorSpace")?.to_be_bytes()),
            2 | 3 => body.extend_from_slice(icc.ok_or("Must specify ICC_Profile")?),
            4 => body.extend_from_slice(self.vendor.ok_or("Must specify ColorSpecData")?),
            _ => return Err("Unknown ColorSpecMethod"),
        }
        Ok(Some(body))
    }
}

/// Whether the box is of `kind`, also when Brotli compressed.
fn is_box(input: &mut (impl Read + Seek), item: &BoxHeader, kind: &[u8; 4]) -> Result<bool, Error> {
    if &item.id == kind {
        return Ok(true);
    }
    Ok(&item.id == b"brob"
        && item.data.end - item.data.start >= 4
        && blocks::bytes(input, item.data.start..item.data.start + 4, &mut 4)?
            .eq_ignore_ascii_case(kind))
}

/// Whether the edit deletes a JXL file's JPEG reconstruction data, the only
/// edit of the data itself.
fn removes_reconstruction(edit: &Edit) -> bool {
    matches!(edit, Edit::Remove(selector)
        if selector.group.is_none_or(|group| group == Group::Jpeg2000)
            && selector.name.eq_ignore_ascii_case("JPEGReconstructionData"))
}

pub(crate) fn rewrite(
    input: &mut (impl Read + Seek),
    output: &mut impl Write,
    edits: &[Edit],
    options: &WriteOptions,
) -> Result<WriteReport, Error> {
    let (len, signature) = heading(input)?;
    if signature.starts_with(JXLC) {
        if !options.wrap_jxl_codestream {
            // a bare codestream holds nothing to clear or remove
            let only_removes = edits.iter().all(|edit| {
                matches!(
                    edit,
                    Edit::Remove(_) | Edit::RemoveItems(..) | Edit::ClearExif
                ) || edit.is_clear_all()
            });
            if only_removes {
                boxes::copy(input, output, 0..len)?;
                return Ok(WriteReport {
                    outcomes: vec![EditOutcome::Absent; edits.len()],
                    warnings: Vec::new(),
                });
            }
            return Err(Error::UnsafeRewrite(
                "writing a JPEG XL codestream requires wrapping it in a container",
            ));
        }
        let mut kept = Vec::new();
        let mut positions = Vec::new();
        for (index, edit) in edits.iter().enumerate() {
            // alignment: Jpeg2000.pm leaves jumb boxes untouched on JUMBF:All=.
            if !jumbf::removes_all(edit) && !removes_reconstruction(edit) {
                kept.push(edit.clone());
                positions.push(index);
            }
        }
        let (changes, mut report) = blocks::rewrite(
            &kept,
            &[Family::Exif, Family::Xmp],
            options,
            false,
            xmp::Carrier::Embedded,
            |_| Ok(None),
        )?;
        let mut outcomes = vec![EditOutcome::Absent; edits.len()];
        for (index, outcome) in positions.into_iter().zip(report.outcomes) {
            outcomes[index] = outcome;
        }
        report.outcomes = outcomes;
        if !report.changed() {
            boxes::copy(input, output, 0..len)?;
            return Ok(report);
        }
        let mut header = JXL.to_vec();
        boxes::append(&mut header, b"ftyp", b"jxl \0\0\0\0jxl ")?;
        for (family, data) in changes {
            header.extend(encode(family, &data, true, false, b"\0\0\0\0")?);
        }
        header.extend(boxes::header(b"jxlc", len)?);
        output.write_all(&header)?;
        boxes::copy(input, output, 0..len)?;
        report
            .warnings
            .push("Wrapped JXL codestream in ISO BMFF container".into());
        return Ok(report);
    }
    if signature.starts_with(J2C) {
        return Err(Error::UnsafeRewrite("writing a JPEG 2000 codestream"));
    }
    let jxl = signature == JXL;
    let list = boxes::scan(input, 12..len)?;
    // ExifTool refuses even no-op edits on files with absolute fragment offsets.
    if !edits.is_empty() && list.iter().any(|item| &item.id == b"ftbl") {
        return Err(Error::UnsafeRewrite("fragmented JPX files are read-only"));
    }
    if jxl && let Some(layout) = jbrd::Layout::find(input, &list)? {
        return if edits.iter().any(removes_reconstruction) {
            jbrd::remove(input, output, &list, &layout, edits, options)
        } else {
            jbrd::rewrite(input, output, &list, &layout, len, edits, options)
        };
    }
    let mut budget = ReadOptions::default().max_metadata_bytes;
    let mut kinds = Vec::new();
    let mut headers = Vec::new();
    let mut color = Vec::new();
    let mut exif_headers = vec![Vec::new(); list.len()];
    let mut is_jumb = vec![false; list.len()];
    // the HDR gain maps of JPEG XL
    let mut is_gain = vec![false; list.len()];
    for (index, item) in list.iter().enumerate() {
        let mut kind = lookup(input, item, jxl)?;
        is_jumb[index] = is_box(input, item, b"jumb")?;
        is_gain[index] = jxl && is_box(input, item, b"jhgm")?;
        if kind == Some((Family::Exif, 16)) {
            let prefix = blocks::bytes(input, item.data.start..item.data.start + 16, &mut 16)?;
            if prefix == UUID_GEO {
                kind = None;
            }
        }
        kinds.push(kind);
        if &item.id == b"jp2h" && !jxl {
            let children = boxes::scan(input, item.data.clone())?;
            for child in children.iter().filter(|child| &child.id == b"colr") {
                if child.data.end - child.data.start >= 3 {
                    let method =
                        blocks::bytes(input, child.data.start..child.data.start + 1, &mut 1)?;
                    if matches!(method[0], 2 | 3) {
                        color.push(child.data.start + 3..child.data.end);
                    }
                }
            }
            headers.push((index, children));
        }
    }
    let families: &[_] = if jxl {
        &[Family::Exif, Family::Xmp]
    } else {
        &[Family::Exif, Family::Iptc, Family::Icc, Family::Xmp]
    };
    let mut color_edit = ColorEdit::default();
    let mut xml = None;
    let mut shared = Vec::new();
    let mut positions = Vec::new();
    let mut outcomes = vec![EditOutcome::Absent; edits.len()];
    let have_xml = !jxl && list.iter().any(|item| &item.id == b"xml ");
    let have_jumb = is_jumb.iter().any(|&flag| flag);
    let mut remove_jumb = false;
    let mut remove_gain = false;
    for (index, edit) in edits.iter().enumerate() {
        if edit.is_clear_all() {
            if options.remove_gain_maps && is_gain.iter().any(|&flag| flag) {
                remove_gain = true;
                outcomes[index] = EditOutcome::Applied;
            }
            if !jxl && !edit.keeps_block(crate::KeepBlock::Jp2Xml) {
                if have_xml {
                    outcomes[index] = EditOutcome::Applied;
                }
                xml = Some(&[][..]);
            }
            if !edit.keeps_block(crate::KeepBlock::Jumbf) && have_jumb {
                remove_jumb = true;
                outcomes[index] = EditOutcome::Applied;
            }
            // JP2 colr boxes are permanent in ExifTool; preserve ICC there so
            // blocks::rewrite_repeated does not delete or report colr as cleared.
            let forwarded = if !jxl {
                let mut kept = match edit {
                    Edit::ClearExcept(selectors) => selectors.clone(),
                    _ => Vec::new(),
                };
                if !edit.keeps_icc() {
                    kept.push(crate::TagSelector::named("ICC_Profile"));
                }
                Edit::ClearExcept(kept)
            } else {
                edit.clone()
            };
            shared.push(forwarded);
            positions.push(index);
            continue;
        }
        // alignment: Jpeg2000.pm leaves jumb boxes untouched on JUMBF:All=.
        if jumbf::removes_all(edit) {
            continue;
        }
        // no reconstruction data here, or none that the reference reads
        if jxl && removes_reconstruction(edit) {
            continue;
        }
        // a JXL profile lives in the codestream, which the reference leaves alone
        if jxl
            && let Edit::Set(selector, _) | Edit::Remove(selector) = edit
            && crate::icc::writes(selector)
        {
            continue;
        }
        if !jxl
            && let Edit::Set(selector, _) | Edit::Remove(selector) = edit
            && selector.group.is_none_or(|group| group == Group::Jpeg2000)
        {
            let name = selector.name.to_ascii_lowercase();
            if matches!(
                name.as_str(),
                "colorspecmethod"
                    | "colorspecprecedence"
                    | "colorspecapproximation"
                    | "colorspace"
                    | "colorspecdata"
            ) && (name != "colorspace" || selector.group == Some(Group::Jpeg2000))
            {
                if let Edit::Set(_, value) = edit {
                    color_edit
                        .set(&name, value)
                        .ok_or_else(|| Error::InvalidValue {
                            tag: selector.clone(),
                            reason: "value cannot be stored in a JPEG 2000 color specification",
                        })?;
                    color_edit.positions.push(index);
                }
                continue;
            }
        }
        if !jxl
            && let Edit::Set(selector, _) | Edit::Remove(selector) = edit
            && selector.group.is_none_or(|group| group == Group::Jpeg2000)
            && selector.name.eq_ignore_ascii_case("XML")
        {
            let body = match edit {
                Edit::Set(_, Value::Bytes(bytes)) => bytes.as_slice(),
                Edit::Set(_, Value::Text(text)) => text.as_bytes(),
                Edit::Set(..) => {
                    return Err(Error::InvalidValue {
                        tag: selector.clone(),
                        reason: "JPEG 2000 XML takes a document as text or bytes",
                    });
                }
                _ => &[],
            };
            if have_xml || !body.is_empty() || xml.is_some() {
                outcomes[index] = EditOutcome::Applied;
                xml = Some(body);
            }
        } else {
            shared.push(edit.clone());
            positions.push(index);
        }
    }
    let exif_box =
        |kind: &Option<(Family, usize)>| kind.is_some_and(|(family, _)| family == Family::Exif);
    let repeated_exif = kinds.iter().filter(|kind| exif_box(kind)).nth(1).is_some();
    let clears_exif = shared
        .iter()
        .any(|edit| matches!(edit, Edit::ClearExif) || edit.is_clear_all());
    let chunks = kinds
        .iter()
        .enumerate()
        .filter_map(|(index, kind)| kind.map(|(family, _)| (index, family)))
        .chain(color.first().map(|_| (list.len(), Family::Icc)));
    let (changes, mut report) = blocks::rewrite_repeated(
        &shared,
        families,
        options,
        false,
        xmp::Carrier::Embedded,
        chunks,
        |index, family| {
            if family == Family::Icc {
                return blocks::bytes(input, color[0].clone(), &mut budget);
            }
            let item = &list[index];
            let (_, prefix) = kinds[index].expect("selected box kind");
            let (data, _, header) = metadata(input, item, family, prefix, jxl, &mut budget)?;
            if family == Family::Exif {
                exif_headers[index] = header;
            }
            Ok(data)
        },
    )?;
    let icc = changes.iter().find_map(|(family, _, bytes)| {
        (*family == Family::Icc && !bytes.is_empty()).then_some(bytes.as_slice())
    });
    let colr = match color_edit.box_data(icc) {
        Ok(colr) => colr,
        Err(message) => {
            report.warnings.push(message.into());
            None
        }
    };
    if colr.as_ref().is_none_or(|data| !matches!(data[0], 2 | 3)) {
        for (edit, outcome) in shared.iter().zip(&mut report.outcomes) {
            if let Edit::Set(selector, _) | Edit::Remove(selector) = edit
                && crate::icc::writes(selector)
            {
                *outcome = EditOutcome::Absent;
            }
        }
    }
    if colr.is_some() {
        for index in color_edit.positions {
            outcomes[index] = EditOutcome::Applied;
        }
    }
    for (index, outcome) in positions.into_iter().zip(report.outcomes) {
        if outcome == EditOutcome::Applied {
            outcomes[index] = outcome;
        }
    }
    report.outcomes = outcomes;
    // the reference never deletes a JP2 colour profile, so it never warns about one
    report
        .warnings
        .retain(|warning| warning != crate::icc::DELETED_WARNING);
    if !report.changed() {
        boxes::copy(input, output, 0..len)?;
        return Ok(report);
    }
    if jxl && repeated_exif && !clears_exif {
        return Err(Error::UnsafeRewrite(
            "IFD0 pointer references previous IFD0 directory",
        ));
    }
    if list.iter().any(|item| &item.id == b"chck") {
        return Err(Error::UnsafeRewrite("JPEG 2000 digital signature"));
    }
    let mut additions = Vec::new();
    let mut replacements = vec![None; list.len()];
    // ExifTool emits outstanding EXIF, IPTC and XMP boxes in name order.
    let new_exif_header: &[u8] = if jxl { b"\0\0\0\0" } else { &[] };
    for family in [Family::Exif, Family::Iptc, Family::Xmp] {
        for (_, index, data) in changes.iter().filter(|(kind, ..)| *kind == family) {
            if let Some(index) = index {
                if family == Family::Exif && repeated_exif && clears_exif {
                    replacements[*index] = Some(Vec::new());
                    if !data.is_empty() {
                        if !jxl {
                            report.warnings.push(
                                "[minor] Not recreating EXIF in uuid (should be in UUID-EXIF)"
                                    .into(),
                            );
                        }
                        additions.extend(encode(family, data, jxl, false, new_exif_header)?);
                    }
                } else {
                    replacements[*index] = Some(encode(
                        family,
                        data,
                        jxl,
                        &list[*index].id == b"brob",
                        &exif_headers[*index],
                    )?);
                }
            } else {
                additions.extend(encode(family, data, jxl, false, new_exif_header)?);
            }
        }
    }
    if let Some(xml) = xml {
        for (item, replacement) in list.iter().zip(&mut replacements) {
            if &item.id == b"xml " {
                *replacement = Some(Vec::new());
            }
        }
        if !xml.is_empty() {
            let mut first = Vec::new();
            boxes::append(&mut first, b"xml ", xml)?;
            first.extend(additions);
            additions = first;
        }
    }
    for (index, replacement) in replacements.iter_mut().enumerate() {
        if remove_jumb && is_jumb[index] || remove_gain && is_gain[index] {
            *replacement = Some(Vec::new());
        }
    }
    if let Some(data) = colr {
        if headers.is_empty() {
            return Err(Error::InvalidContainer("missing JP2 header box"));
        }
        for (index, children) in headers {
            let mut new_header = Vec::new();
            let mut wrote_color = false;
            for child in children {
                if &child.id == b"colr" {
                    continue;
                }
                new_header.extend(blocks::bytes(input, child.span, &mut budget)?);
                if &child.id == b"ihdr" {
                    boxes::append(&mut new_header, b"colr", &data)?;
                    wrote_color = true;
                }
            }
            if !wrote_color {
                return Err(Error::InvalidContainer("missing JP2 image header box"));
            }
            let mut rebuilt = Vec::new();
            boxes::append(&mut rebuilt, b"jp2h", &new_header)?;
            replacements[index] = Some(rebuilt);
        }
    }
    let insert = list
        .iter()
        .position(|item| item.to_end)
        .unwrap_or(list.len());
    output.write_all(&signature)?;
    for (index, (item, replacement)) in list.into_iter().zip(replacements).enumerate() {
        if index == insert {
            output.write_all(&std::mem::take(&mut additions))?;
        }
        if let Some(bytes) = replacement {
            output.write_all(&bytes)?;
        } else if jxl
            && matches!(&item.id, b"jxlc" | b"jxlp")
            && item.data.start - item.span.start == 16
        {
            // ExifTool writes the shortest header that fits the codestream box.
            output.write_all(&boxes::header(&item.id, item.data.end - item.data.start)?)?;
            boxes::copy(input, output, item.data)?;
        } else {
            boxes::copy(input, output, item.span)?;
        }
    }
    output.write_all(&additions)?;
    Ok(report)
}
