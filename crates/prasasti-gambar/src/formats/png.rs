//! PNG and APNG metadata chunks. IDAT and animation frame data are copied
//! verbatim, without inflating or interpreting image data.

use crc32fast::Hasher;
use flate2::{Compression, read::ZlibDecoder, write::ZlibEncoder};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::ops::Range;

use super::blocks::{self, Family};
use crate::{
    Diagnostic, Edit, EditOutcome, Error, Group, Metadata, ReadOptions, Tag, Value, WriteOptions,
    WriteReport, exif, iptc, photoshop, xmp,
};

const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
const XMP_KEY: &[u8] = b"XML:com.adobe.xmp";
const IPTC_KEY: &[u8] = b"Raw profile type iptc";

struct Chunk {
    id: [u8; 4],
    data: Range<u64>,
}

impl Chunk {
    fn span(&self) -> Range<u64> {
        self.data.start - 8..self.data.end + 4
    }

    fn text(&self) -> bool {
        matches!(&self.id, b"tEXt" | b"iTXt" | b"zTXt")
    }

    fn move_before_data(&self) -> bool {
        self.text() || matches!(&self.id, b"eXIf" | b"zxIf")
    }
}

pub(crate) fn detect(head: &[u8]) -> bool {
    head.starts_with(SIGNATURE)
}

fn be32(data: &[u8]) -> u32 {
    u32::from_be_bytes(data[..4].try_into().expect("four bytes"))
}

fn scan(input: &mut (impl Read + Seek)) -> Result<(Vec<Chunk>, u64), Error> {
    let len = input.seek(SeekFrom::End(0))?;
    let mut at = 8;
    let mut chunks = Vec::new();
    while len.saturating_sub(at) >= 12 {
        input.seek(SeekFrom::Start(at))?;
        let mut header = [0; 8];
        input.read_exact(&mut header)?;
        let size = u64::from(be32(&header));
        if size > 0x7fff_ffff || size > len - at - 12 {
            return Err(Error::InvalidContainer("invalid PNG chunk size"));
        }
        let id = header[4..].try_into().expect("chunk ID");
        let chunk = Chunk {
            id,
            data: at + 8..at + 8 + size,
        };
        at = chunk.span().end;
        chunks.push(chunk);
        if &id == b"IEND" {
            if size != 0 || chunks.first().is_none_or(|chunk| &chunk.id != b"IHDR") {
                return Err(Error::InvalidContainer("invalid PNG header or end chunk"));
            }
            return Ok((chunks, len));
        }
    }
    Err(Error::InvalidContainer("missing PNG end chunk"))
}

fn split(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let end = bytes.iter().position(|&byte| byte == 0)?;
    Some((&bytes[..end], &bytes[end + 1..]))
}

fn decompress(bytes: &[u8], budget: &mut u64) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    ZlibDecoder::new(bytes)
        .take(budget.saturating_add(1))
        .read_to_end(&mut out)
        .map_err(|_| Error::InvalidContainer("invalid compressed PNG metadata"))?;
    *budget = budget
        .checked_sub(out.len() as u64)
        .ok_or(Error::LimitExceeded("decompressed PNG metadata bytes"))?;
    Ok(out)
}

fn compress(bytes: &[u8]) -> Result<Vec<u8>, Error> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(bytes)?;
    Ok(encoder.finish()?)
}

fn text_payload(id: &[u8; 4], bytes: &[u8], budget: &mut u64) -> Result<(Vec<u8>, String), Error> {
    let malformed = Error::InvalidContainer("invalid PNG text chunk");
    match id {
        b"tEXt" => Ok((bytes.to_vec(), String::new())),
        b"zTXt" => {
            let data = bytes.strip_prefix(&[0]).ok_or(malformed)?;
            Ok((decompress(data, budget)?, String::new()))
        }
        b"iTXt" => {
            let [compressed @ (0 | 1), 0, rest @ ..] = bytes else {
                return Err(malformed);
            };
            let (lang, data) = split(rest).ok_or(malformed)?;
            let (_, data) =
                split(data).ok_or(Error::InvalidContainer("invalid PNG translated keyword"))?;
            let bytes = if *compressed == 0 {
                data.to_vec()
            } else {
                decompress(data, budget)?
            };
            Ok((bytes, String::from_utf8_lossy(lang).into_owned()))
        }
        _ => unreachable!("called for a text chunk"),
    }
}

fn raw_profile(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut lines = bytes.splitn(4, |&b| b == b'\n');
    lines.next()?;
    lines.next()?;
    let length = std::str::from_utf8(lines.next()?)
        .ok()?
        .trim()
        .parse::<usize>()
        .ok()?;
    let ascii = lines.next()?;
    if length > ascii.len() / 2 {
        return None;
    }
    let mut hex = ascii
        .iter()
        .copied()
        .filter(|b| !b.is_ascii_whitespace())
        .map(|b| (b as char).to_digit(16));
    let mut data = Vec::with_capacity(length);
    while let Some(high) = hex.next() {
        data.push(((high? << 4) | hex.next()??) as u8);
    }
    (data.len() == length).then_some(data)
}

fn add_tag(output: &mut Metadata, name: &str, value: impl Into<Value>, display: Option<&str>) {
    let mut tag = Tag::new(Group::Png, name, value.into());
    tag.display = display.map(str::to_owned);
    output.tags.push(tag);
}

fn warning(output: &mut Metadata, at: u64, message: impl Into<String>) {
    output.diagnostics.push(Diagnostic {
        offset: at,
        message: message.into(),
    });
}

const TEXT_KEYS: &[(&str, &str)] = &[
    ("Title", "Title"),
    ("Author", "Author"),
    ("Description", "Description"),
    ("Copyright", "Copyright"),
    ("Software", "Software"),
    ("Disclaimer", "Disclaimer"),
    ("Warning", "PNGWarning"),
    ("Source", "Source"),
    ("Comment", "Comment"),
    ("Collection", "Collection"),
    ("Artist", "Artist"),
    ("Document", "Document"),
    ("Label", "Label"),
    ("Make", "Make"),
    ("Model", "Model"),
    ("URL", "URL"),
    ("parameters", "Parameters"),
    ("aesthetic_score", "AestheticScore"),
];

pub(crate) fn read(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
) -> Result<Metadata, Error> {
    let (chunks, len) = scan(input)?;
    let kind = if chunks.iter().any(|chunk| &chunk.id == b"acTL") {
        "APNG"
    } else {
        "PNG"
    };
    let mut output = blocks::file(kind, "PNG", "image/png");
    let mut budget = options.max_metadata_bytes;
    let mut image = false;
    let mut late_text = chunks
        .iter()
        .skip_while(|chunk| &chunk.id != b"IDAT")
        .filter(|chunk| chunk.move_before_data())
        .count();
    for chunk in &chunks {
        let at = chunk.data.start;
        if &chunk.id == b"IDAT" {
            image = true;
        }
        if image && chunk.move_before_data() && late_text != 0 {
            let count = if late_text > 1 {
                format!(" [x{late_text}]")
            } else {
                String::new()
            };
            warning(
                &mut output,
                at,
                format!(
                    "[minor] Text/EXIF chunk(s) found after {kind} IDAT (may be ignored by some readers){count}"
                ),
            );
            late_text = 0;
        }
        if chunk.text() {
            let data = blocks::bytes(input, chunk.data.clone(), &mut budget)?;
            let Some((key, data)) = split(&data) else {
                continue;
            };
            let (decoded, lang) = text_payload(&chunk.id, data, &mut budget)?;
            if key == XMP_KEY {
                Family::Xmp.extract(&decoded, at, &mut output, options);
            } else if let Some(raw_kind) = key.strip_prefix(b"Raw profile type ")
                && let Some(block) = raw_profile(&decoded)
            {
                extract_profile(raw_kind, &block, at, &mut output, options);
            } else if let Some((_, name)) = TEXT_KEYS
                .iter()
                .find(|(k, _)| key.eq_ignore_ascii_case(k.as_bytes()))
            {
                let value = if &chunk.id == b"iTXt" {
                    String::from_utf8_lossy(&decoded).into_owned()
                } else {
                    decoded.into_iter().map(char::from).collect()
                };
                let name = if lang.is_empty() {
                    (*name).to_owned()
                } else {
                    format!("{name}-{lang}")
                };
                add_tag(&mut output, &name, value, None);
            }
            continue;
        }
        match &chunk.id {
            b"IHDR" | b"bKGD" | b"acTL" | b"pHYs" | b"gAMA" | b"sRGB" | b"cHRM" => {
                let data = blocks::bytes(input, chunk.data.clone(), &mut budget)?;
                header_tags(&chunk.id, &data, &mut output)?;
            }
            b"iCCP" => {
                let data = blocks::bytes(input, chunk.data.clone(), &mut budget)?;
                let (name, body) =
                    split(&data).ok_or(Error::InvalidContainer("invalid PNG ICC chunk"))?;
                let body = body.strip_prefix(&[0]).ok_or(Error::InvalidContainer(
                    "unknown PNG ICC compression method",
                ))?;
                let profile = decompress(body, &mut budget)?;
                if !name.is_empty() {
                    add_tag(
                        &mut output,
                        "ProfileName",
                        name.iter().copied().map(char::from).collect::<String>(),
                        None,
                    );
                }
                Family::Icc.extract(&profile, at, &mut output, options);
            }
            b"eXIf" | b"zxIf" | b"tXMP" => {
                let data = blocks::bytes(input, chunk.data.clone(), &mut budget)?;
                if &chunk.id == b"tXMP" {
                    Family::Xmp.extract(&data, at, &mut output, options);
                } else if let Some(data) = data.strip_prefix(b"Exif\0\0") {
                    warning(&mut output, at, "Improper \"Exif00\" header in EXIF chunk");
                    Family::Exif.extract(data, at + 6, &mut output, options);
                } else if data.first() == Some(&0) && data.len() >= 5 {
                    let data = decompress(&data[5..], &mut budget)?;
                    Family::Exif.extract(&data, at, &mut output, options);
                } else {
                    Family::Exif.extract(&data, at, &mut output, options);
                }
            }
            _ => {}
        }
    }
    let end = chunks.last().expect("IEND").span().end;
    if end < len {
        warning(
            &mut output,
            end,
            format!("[minor] Trailer data after {kind} IEND chunk"),
        );
    }
    exif::composites(&mut output);
    iptc::composites(&mut output);
    Ok(output)
}

fn extract_profile(
    kind: &[u8],
    data: &[u8],
    at: u64,
    output: &mut Metadata,
    options: &ReadOptions,
) {
    if let Some(data) = data.strip_prefix(b"Exif\0\0") {
        Family::Exif.extract(data, at + 6, output, options);
    } else if let Some(data) = data.strip_prefix(b"http://ns.adobe.com/xap/1.0/\0") {
        Family::Xmp.extract(data, at + 29, output, options);
    } else if data.starts_with(b"8BIM") {
        let messages = photoshop::extract(data, false, output);
        for message in messages {
            warning(output, at, message);
        }
    } else {
        match kind {
            b"icc" | b"icm" => Family::Icc.extract(data, at, output, options),
            b"iptc" => Family::Iptc.extract(data, at, output, options),
            b"xmp" => Family::Xmp.extract(data, at, output, options),
            b"exif" => Family::Exif.extract(data, at, output, options),
            _ => {}
        }
    }
}

fn header_tags(id: &[u8; 4], data: &[u8], output: &mut Metadata) -> Result<(), Error> {
    match (id, data) {
        (b"IHDR", [dims @ .., depth, color, compression, filter, interlace]) if dims.len() == 8 => {
            add_tag(output, "ImageWidth", be32(dims), None);
            add_tag(output, "ImageHeight", be32(&dims[4..]), None);
            add_tag(output, "BitDepth", u32::from(*depth), None);
            let colors = [
                "Grayscale",
                "",
                "RGB",
                "Palette",
                "Grayscale with Alpha",
                "",
                "RGB with Alpha",
            ];
            add_tag(
                output,
                "ColorType",
                u32::from(*color),
                colors
                    .get(usize::from(*color))
                    .copied()
                    .filter(|s| !s.is_empty()),
            );
            add_tag(
                output,
                "Compression",
                u32::from(*compression),
                (*compression == 0).then_some("Deflate/Inflate"),
            );
            add_tag(
                output,
                "Filter",
                u32::from(*filter),
                (*filter == 0).then_some("Adaptive"),
            );
            add_tag(
                output,
                "Interlace",
                u32::from(*interlace),
                ["Noninterlaced", "Adam7 Interlace"]
                    .get(usize::from(*interlace))
                    .copied(),
            );
        }
        (b"bKGD", [index]) => add_tag(output, "BackgroundColor", u32::from(*index), None),
        (b"bKGD", data) => {
            let value = data
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_be_bytes([pair[0], pair[1]]).to_string())
                .collect::<Vec<_>>()
                .join(" ");
            add_tag(output, "BackgroundColor", value, None);
        }
        (b"acTL", data) if data.len() == 8 => {
            let plays = be32(&data[4..]);
            add_tag(output, "AnimationFrames", be32(data), None);
            add_tag(
                output,
                "AnimationPlays",
                plays,
                (plays == 0).then_some("inf"),
            );
        }
        (b"pHYs", [dimensions @ .., unit]) if dimensions.len() == 8 => {
            for (name, value, display) in [
                ("PixelsPerUnitX", be32(dimensions), None),
                ("PixelsPerUnitY", be32(&dimensions[4..]), None),
                (
                    "PixelUnits",
                    u32::from(*unit),
                    ["Unknown", "meters"].get(usize::from(*unit)).copied(),
                ),
            ] {
                add_tag(output, name, value, display);
                output.tags.last_mut().expect("PNG tag").location = Some("PNG-pHYs".into());
            }
        }
        (b"gAMA", data) if data.len() == 4 && be32(data) != 0 => {
            let gamma = (1e9 / f64::from(be32(data))).round() / 1e4;
            add_tag(output, "Gamma", Value::Float(gamma), None);
        }
        (b"sRGB", [value]) => {
            add_tag(
                output,
                "SRGBRendering",
                u32::from(*value),
                [
                    "Perceptual",
                    "Relative Colorimetric",
                    "Saturation",
                    "Absolute Colorimetric",
                ]
                .get(usize::from(*value))
                .copied(),
            );
        }
        (b"cHRM", data) if data.len() == 32 => {
            for (name, value) in [
                "WhitePointX",
                "WhitePointY",
                "RedX",
                "RedY",
                "GreenX",
                "GreenY",
                "BlueX",
                "BlueY",
            ]
            .into_iter()
            .zip(data.as_chunks::<4>().0)
            {
                add_tag(
                    output,
                    name,
                    Value::Float(f64::from(be32(value)) / 1e5),
                    None,
                );
            }
        }
        (b"IHDR", _) => return Err(Error::InvalidContainer("invalid PNG image header")),
        _ => {}
    }
    Ok(())
}

fn encoded(id: &[u8; 4], data: &[u8]) -> Result<Vec<u8>, Error> {
    let size = u32::try_from(data.len())
        .ok()
        .filter(|n| *n <= 0x7fff_ffff)
        .ok_or(Error::LimitExceeded("PNG chunk bytes"))?;
    let mut out = Vec::new();
    out.extend(size.to_be_bytes());
    out.extend(id);
    out.extend(data);
    let mut checksum = Hasher::new();
    checksum.update(&out[4..]);
    out.extend(checksum.finalize().to_be_bytes());
    Ok(out)
}

fn metadata_chunk(chunk: &Chunk, key: &[u8]) -> Option<Family> {
    match &chunk.id {
        b"eXIf" | b"zxIf" => Some(Family::Exif),
        b"iCCP" => Some(Family::Icc),
        b"tXMP" => Some(Family::Xmp),
        _ if key == XMP_KEY => Some(Family::Xmp),
        _ if key == IPTC_KEY => Some(Family::Iptc),
        _ => None,
    }
}

fn encode_text(key: &[u8], value: Option<&String>) -> Result<Vec<u8>, Error> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let mut data = key.to_vec();
    if value.is_ascii() {
        data.push(0);
        data.extend(value.as_bytes());
        encoded(b"tEXt", &data)
    } else {
        data.extend([0; 5]);
        data.extend(value.as_bytes());
        encoded(b"iTXt", &data)
    }
}

fn encode_iptc(irb: &[u8]) -> Result<Vec<u8>, Error> {
    let mut raw = format!("\nIPTC profile\n{:8}\n", irb.len()).into_bytes();
    for line in irb.chunks(36) {
        raw.extend(photoshop::hex(line).as_bytes());
        raw.push(b'\n');
    }
    let mut data = IPTC_KEY.to_vec();
    data.extend([0, 0]);
    data.extend(compress(&raw)?);
    encoded(b"zTXt", &data)
}

fn copy(
    input: &mut (impl Read + Seek),
    output: &mut impl Write,
    range: Range<u64>,
) -> Result<(), Error> {
    input.seek(SeekFrom::Start(range.start))?;
    let size = range.end - range.start;
    if io::copy(&mut input.take(size), output)? != size {
        return Err(Error::InvalidContainer("truncated PNG input"));
    }
    Ok(())
}

pub(crate) fn rewrite(
    input: &mut (impl Read + Seek),
    output: &mut impl Write,
    edits: &[Edit],
    options: &WriteOptions,
) -> Result<WriteReport, Error> {
    let (chunks, len) = scan(input)?;
    let mut budget = ReadOptions::default().max_metadata_bytes;
    let keys = chunks
        .iter()
        .map(|chunk| {
            let mut prefix_budget = 80;
            if chunk.text() {
                let prefix = blocks::bytes(
                    input,
                    chunk.data.start..chunk.data.end.min(chunk.data.start + 80),
                    &mut prefix_budget,
                )?;
                Ok(split(&prefix)
                    .map(|(key, _)| key.to_vec())
                    .unwrap_or_default())
            } else {
                Ok(Vec::new())
            }
        })
        .collect::<Result<Vec<_>, Error>>()?;
    let kinds: Vec<_> = chunks
        .iter()
        .zip(&keys)
        .map(|(chunk, key)| metadata_chunk(chunk, key))
        .collect();
    let mut text = std::collections::BTreeMap::new();
    let mut shared = Vec::new();
    let mut text_outcomes = vec![EditOutcome::Absent; edits.len()];
    let mut shared_positions = Vec::new();
    for (index, edit) in edits.iter().enumerate() {
        if let Edit::Set(selector, _) | Edit::Remove(selector) = edit
            && selector.group.is_none_or(|group| group == Group::Png)
            && let Some((key, _)) = TEXT_KEYS
                .iter()
                .find(|(_, name)| selector.name.eq_ignore_ascii_case(name))
        {
            let exists = keys
                .iter()
                .any(|stored| stored.eq_ignore_ascii_case(key.as_bytes()));
            let value = match edit {
                Edit::Set(_, Value::Text(value)) if !value.contains('\0') => Some(value),
                Edit::Set(..) => {
                    return Err(Error::InvalidValue {
                        tag: selector.clone(),
                        reason: "PNG text takes a string without NUL",
                    });
                }
                _ => None,
            };
            if value.is_some() || exists {
                text_outcomes[index] = EditOutcome::Applied;
            }
            text.insert(*key, value);
        } else {
            shared.push(edit.clone());
            shared_positions.push(index);
        }
    }
    let mut icc_name = b"icm".to_vec();
    let mut iptc_irb = Vec::new();
    let (changes, mut report) = blocks::rewrite(
        &shared,
        &[Family::Exif, Family::Iptc, Family::Icc, Family::Xmp],
        options,
        false,
        xmp::Carrier::ReadOnly,
        |family| {
            let mut matching = chunks
                .iter()
                .zip(&kinds)
                .filter(|(_, kind)| **kind == Some(family));
            let Some((chunk, _)) = matching.next() else {
                return Ok(None);
            };
            if matching.next().is_some() {
                return Err(Error::UnsafeRewrite("duplicate PNG metadata chunks"));
            }
            let data = blocks::bytes(input, chunk.data.clone(), &mut budget)?;
            let invalid = || Error::InvalidContainer("invalid PNG metadata chunk");
            match family {
                Family::Exif => {
                    let data = data.strip_prefix(b"Exif\0\0").unwrap_or(&data);
                    if let Some([0, _, _, _, _, compressed @ ..]) =
                        Some(data).filter(|data| data.first() == Some(&0))
                    {
                        Ok(Some(decompress(compressed, &mut budget)?))
                    } else {
                        Ok(Some(data.to_vec()))
                    }
                }
                Family::Icc => {
                    let (name, compressed) = split(&data).ok_or_else(invalid)?;
                    icc_name = name.to_vec();
                    let compressed = compressed.strip_prefix(&[0]).ok_or_else(invalid)?;
                    Ok(Some(decompress(compressed, &mut budget)?))
                }
                Family::Xmp if &chunk.id == b"tXMP" => Ok(Some(data)),
                Family::Xmp | Family::Iptc => {
                    let (_, text) = split(&data).ok_or_else(invalid)?;
                    let (text, _) = text_payload(&chunk.id, text, &mut budget)?;
                    if family == Family::Xmp {
                        return Ok(Some(text));
                    }
                    let raw = raw_profile(&text).ok_or_else(invalid)?;
                    if raw.starts_with(b"8BIM") {
                        iptc_irb = raw;
                        Ok(photoshop::iptc_block(&iptc_irb)?.map(<[u8]>::to_vec))
                    } else {
                        Ok(Some(raw))
                    }
                }
                Family::Irb => unreachable!(),
            }
        },
    )?;
    for (index, applied) in shared_positions.into_iter().zip(report.outcomes) {
        text_outcomes[index] = applied;
    }
    report.outcomes = text_outcomes;
    if !report.changed() {
        copy(input, output, 0..len)?;
        return Ok(report);
    }
    if chunks
        .iter()
        .any(|chunk| matches!(&chunk.id, b"iDOT" | b"dSIG"))
    {
        return Err(Error::UnsafeRewrite(
            "PNG image offsets or digital signature",
        ));
    }
    let first_data = chunks
        .iter()
        .position(|chunk| matches!(&chunk.id, b"IDAT" | b"IEND"))
        .expect("IEND");
    let first_palette = chunks
        .iter()
        .position(|chunk| &chunk.id == b"PLTE")
        .unwrap_or(first_data)
        .min(first_data);
    let mut moved = vec![false; chunks.len()];
    let mut first_image = false;
    for (index, chunk) in chunks.iter().enumerate() {
        first_image |= &chunk.id == b"IDAT";
        if first_image && chunk.move_before_data() {
            moved[index] = true;
        }
    }
    if moved.contains(&true) {
        let kind = if chunks.iter().any(|chunk| &chunk.id == b"acTL") {
            "APNG"
        } else {
            "PNG"
        };
        report.warnings.push(format!(
            "[minor] Text/EXIF chunk(s) found after {kind} IDAT (fixed)"
        ));
    }

    let mut added = vec![Vec::new(); chunks.len()];
    let mut replacements = vec![None; chunks.len()];
    for (key, value) in text {
        let mut found = false;
        for (index, stored) in keys.iter().enumerate() {
            if stored.eq_ignore_ascii_case(key.as_bytes()) {
                found = true;
                replacements[index] = Some(encode_text(stored, value)?);
            }
        }
        if !found && value.is_some() {
            added[first_data].push(encode_text(key.as_bytes(), value)?);
        }
    }
    let mut embed_icc = false;
    for family in [Family::Icc, Family::Iptc, Family::Xmp, Family::Exif] {
        let Some((_, data)) = changes.iter().find(|(kind, _)| *kind == family) else {
            continue;
        };
        let old = kinds.iter().position(|kind| *kind == Some(family));
        let mut bytes = Vec::new();
        if !data.is_empty() || (family == Family::Iptc && !iptc_irb.is_empty()) {
            bytes = match family {
                Family::Icc => {
                    embed_icc = true;
                    let mut body = icc_name.clone();
                    body.extend([0, 0]);
                    body.extend(compress(data)?);
                    encoded(b"iCCP", &body)?
                }
                Family::Exif => encoded(b"eXIf", data)?,
                Family::Xmp => {
                    let mut body = XMP_KEY.to_vec();
                    body.extend([0; 5]);
                    body.extend(data);
                    encoded(b"iTXt", &body)?
                }
                Family::Iptc => {
                    if old.is_none() {
                        report
                            .warnings
                            .retain(|warning| !warning.starts_with("[minor] "));
                        report
                            .warnings
                            .push("[minor] Creating non-standard IPTC in PNG".into());
                    }
                    let irb = photoshop::with_iptc(&iptc_irb, data)?;
                    if irb.is_empty() {
                        Vec::new()
                    } else {
                        encode_iptc(&irb)?
                    }
                }
                Family::Irb => unreachable!(),
            };
        }
        if let Some(index) = old {
            replacements[index] = Some(bytes);
        } else {
            let at = if family == Family::Icc {
                first_palette
            } else {
                first_data
            };
            if family == Family::Icc {
                added[at].insert(0, bytes);
            } else {
                added[at].push(bytes);
            }
        }
    }
    if embed_icc {
        for (index, chunk) in chunks.iter().enumerate() {
            if &chunk.id == b"sRGB" {
                replacements[index] = Some(Vec::new());
            }
        }
    }
    let write_chunk = |index: usize, input: &mut _, output: &mut _| -> Result<(), Error> {
        if let Some(bytes) = &replacements[index] {
            io::copy(&mut bytes.as_slice(), output)
                .map(|_| ())
                .map_err(Error::from)
        } else {
            copy(input, output, chunks[index].span())
        }
    };
    output.write_all(SIGNATURE)?;
    for index in 0..chunks.len() {
        if index == first_data {
            for (moved_index, _) in moved.iter().enumerate().filter(|(_, moved)| **moved) {
                write_chunk(moved_index, input, output)?;
            }
        }
        for bytes in &added[index] {
            output.write_all(bytes)?;
        }
        if !moved[index] {
            write_chunk(index, input, output)?;
        }
    }
    copy(input, output, chunks.last().expect("IEND").span().end..len)?;
    Ok(report)
}
