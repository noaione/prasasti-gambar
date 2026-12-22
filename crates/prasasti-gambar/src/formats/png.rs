//! PNG, APNG, MNG and JNG metadata chunks. IDAT and animation frame data are copied
//! verbatim, without inflating or interpreting image data.

use crc32fast::Hasher;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::ops::Range;

use super::blocks::{self, Family, compress, decompress};
use crate::{
    Diagnostic, Edit, EditOutcome, Error, Group, Metadata, ReadOptions, Tag, TagSelector, Value,
    WriteOptions, WriteReport, exif, icc, photoshop, xmp,
};

const PNG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
const MNG: &[u8; 8] = b"\x8aMNG\r\n\x1a\n";
const JNG: &[u8; 8] = b"\x8bJNG\r\n\x1a\n";
const XMP_KEY: &[u8] = b"XML:com.adobe.xmp";
const IPTC_KEY: &[u8] = b"Raw profile type iptc";
const EXIF_APP1: &[u8] = b"Exif\0\0";
const XMP_APP1: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
const EDIT_FAMILIES: &[Family] = &[Family::Exif, Family::Iptc, Family::Icc, Family::Xmp];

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
    [PNG, MNG, JNG]
        .iter()
        .any(|signature| head.starts_with(*signature))
}

struct Layout {
    signature: [u8; 8],
    end: [u8; 4],
    chunks: Vec<Chunk>,
    len: u64,
}

impl Layout {
    fn file(&self) -> (&str, &str, &str) {
        match &self.signature {
            MNG => ("MNG", "MNG", "video/mng"),
            JNG => ("JNG", "JNG", "image/jng"),
            _ if self.chunks.iter().any(|chunk| &chunk.id == b"acTL") => {
                ("APNG", "PNG", "image/png")
            }
            _ => ("PNG", "PNG", "image/png"),
        }
    }
}

fn image_data(id: &[u8; 4]) -> bool {
    matches!(id, b"IDAT" | b"JDAT" | b"JDAA")
}

fn move_barrier(id: &[u8; 4]) -> bool {
    matches!(
        id,
        b"SAVE"
            | b"SEEK"
            | b"IHDR"
            | b"JHDR"
            | b"IEND"
            | b"MEND"
            | b"DHDR"
            | b"BASI"
            | b"CLON"
            | b"PAST"
            | b"SHOW"
            | b"MAGN"
    )
}

fn be32(data: &[u8]) -> u32 {
    u32::from_be_bytes(data[..4].try_into().expect("four bytes"))
}

fn scan(input: &mut (impl Read + Seek)) -> Result<Layout, Error> {
    let len = input.seek(SeekFrom::End(0))?;
    input.rewind()?;
    let mut signature = [0; 8];
    input.read_exact(&mut signature)?;
    let (first, end) = match &signature {
        PNG => (*b"IHDR", *b"IEND"),
        MNG => (*b"MHDR", *b"MEND"),
        JNG => (*b"JHDR", *b"IEND"),
        _ => return Err(Error::UnsupportedFormat),
    };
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
        if id == end {
            if size != 0 || chunks.first().is_none_or(|chunk| chunk.id != first) {
                return Err(Error::InvalidContainer("invalid PNG header or end chunk"));
            }
            return Ok(Layout {
                signature,
                end,
                chunks,
                len,
            });
        }
    }
    Err(Error::InvalidContainer("missing PNG end chunk"))
}

fn split(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let end = bytes.iter().position(|&byte| byte == 0)?;
    Some((&bytes[..end], &bytes[end + 1..]))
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
        location: None,
        offset: at,
        message: message.into(),
    });
}

const TEXT_KEYS: &[(&str, &str)] = &[
    ("Title", "Title"),
    ("Author", "Author"),
    ("Description", "Description"),
    ("Copyright", "Copyright"),
    ("Creation Time", "CreationTime"),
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
    ("create-date", "CreateDate"),
    ("modify-date", "ModDate"),
    ("TimeStamp", "TimeStamp"),
];

fn normalize_text_name(key: &[u8]) -> String {
    let mut out = String::with_capacity(key.len());
    let mut upper = true;
    for ch in key.iter().copied().map(char::from) {
        if ch.is_ascii_whitespace() {
            upper = true;
        } else if upper {
            out.extend(ch.to_uppercase());
            upper = false;
        } else {
            out.push(ch);
        }
    }
    out
}

fn convert_png_date(raw: &str) -> Option<String> {
    const MONTHS: [(&str, u8); 12] = [
        ("jan", 1),
        ("feb", 2),
        ("mar", 3),
        ("apr", 4),
        ("may", 5),
        ("jun", 6),
        ("jul", 7),
        ("aug", 8),
        ("sep", 9),
        ("oct", 10),
        ("nov", 11),
        ("dec", 12),
    ];
    const ZONES: [(&str, &str); 38] = [
        ("UT", "+00:00"),
        ("GMT", "+00:00"),
        ("UTC", "+00:00"),
        ("EST", "-05:00"),
        ("EDT", "-04:00"),
        ("CST", "-06:00"),
        ("CDT", "-05:00"),
        ("MST", "-07:00"),
        ("MDT", "-06:00"),
        ("PST", "-08:00"),
        ("PDT", "-07:00"),
        ("A", "-01:00"),
        ("B", "-02:00"),
        ("C", "-03:00"),
        ("D", "-04:00"),
        ("E", "-05:00"),
        ("F", "-06:00"),
        ("G", "-07:00"),
        ("H", "-08:00"),
        ("I", "-09:00"),
        ("K", "-10:00"),
        ("L", "-11:00"),
        ("M", "-12:00"),
        ("N", "+01:00"),
        ("O", "+02:00"),
        ("P", "+03:00"),
        ("Q", "+04:00"),
        ("R", "+05:00"),
        ("S", "+06:00"),
        ("T", "+07:00"),
        ("U", "+08:00"),
        ("V", "+09:00"),
        ("W", "+10:00"),
        ("X", "+11:00"),
        ("Y", "+12:00"),
        ("Z", "+00:00"),
        ("GMT+0", "+00:00"),
        ("UTC+0", "+00:00"),
    ];
    static DATE_RE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(
            r"(?i)(\d+)\s*(Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec)\s*(\d+)\s+(\d+):(\d{2})(:\d{2})?\s*(\S*)",
        )
        .expect("valid PNG date regex")
    });
    let caps = DATE_RE.captures(raw)?;
    let day: u32 = caps[1].parse().ok()?;
    let month = MONTHS
        .iter()
        .find(|(name, _)| caps[2].eq_ignore_ascii_case(name))?
        .1;
    let mut year: u32 = caps[3].parse().ok()?;
    if year < 100 {
        year += if year > 70 { 1900 } else { 2000 };
    }
    let hour: u32 = caps[4].parse().ok()?;
    let minute = &caps[5];
    let second = caps.get(6).map_or(":00", |m| m.as_str());
    let tz_raw = caps[7].trim();
    let tz = if tz_raw.is_empty() {
        String::new()
    } else if let Some((_, offset)) = ZONES
        .iter()
        .find(|(name, _)| tz_raw.eq_ignore_ascii_case(name))
    {
        (*offset).to_owned()
    } else if let Some((sign, rest)) = tz_raw
        .strip_prefix('+')
        .map(|r| ("+", r))
        .or_else(|| tz_raw.strip_prefix('-').map(|r| ("-", r)))
    {
        let rest = rest.strip_suffix(':').unwrap_or(rest);
        let digits: String = rest
            .chars()
            .filter(|c| c.is_ascii_digit() || *c == ':')
            .collect();
        let (hh, mm) = if let Some((h, m)) = digits.split_once(':') {
            (h, m)
        } else if digits.len() >= 3 {
            (&digits[..digits.len() - 2], &digits[digits.len() - 2..])
        } else {
            return None;
        };
        if mm.len() != 2 || hh.is_empty() {
            return None;
        }
        format!("{sign}{hh}:{mm}")
    } else {
        return None;
    };
    Some(format!(
        "{year:04}:{month:02}:{day:02} {hour:02}:{minute}{second}{tz}"
    ))
}

pub(crate) fn read(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
) -> Result<Metadata, Error> {
    let layout = scan(input)?;
    let (kind, extension, mime) = layout.file();
    let chunks = &layout.chunks;
    let mut output = blocks::file(kind, extension, mime);
    let mut budget = options.max_metadata_bytes;
    let mut documents = 0;
    let mut image = None;
    let mut late_text = chunks
        .iter()
        .skip_while(|chunk| !image_data(&chunk.id))
        .filter(|chunk| chunk.move_before_data())
        .count();
    for chunk in chunks {
        let at = chunk.data.start;
        if image_data(&chunk.id) {
            image = Some(String::from_utf8_lossy(&chunk.id));
        }
        if let Some(data_chunk) = &image
            && chunk.move_before_data()
            && late_text != 0
        {
            let count = if late_text > 1 {
                format!(" [x{late_text}]")
            } else {
                String::new()
            };
            warning(
                &mut output,
                at,
                format!(
                    "[minor] Text/EXIF chunk(s) found after {kind} {data_chunk} (may be ignored by some readers){count}"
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
            } else {
                let raw_text = if &chunk.id == b"iTXt" {
                    String::from_utf8_lossy(&decoded).into_owned()
                } else {
                    decoded.into_iter().map(char::from).collect()
                };
                let (base, value) = match TEXT_KEYS
                    .iter()
                    .find(|(k, _)| key.eq_ignore_ascii_case(k.as_bytes()))
                {
                    Some((k, name)) => {
                        let converted = if k.eq_ignore_ascii_case("Creation Time") {
                            convert_png_date(&raw_text).unwrap_or(raw_text)
                        } else if k.eq_ignore_ascii_case("create-date")
                            || k.eq_ignore_ascii_case("modify-date")
                        {
                            xmp::convert_date(&raw_text, false).unwrap_or(raw_text)
                        } else {
                            raw_text
                        };
                        ((*name).to_owned(), converted)
                    }
                    None => (normalize_text_name(key), raw_text),
                };
                if !base.is_empty() {
                    let name = if lang.is_empty() {
                        base
                    } else {
                        format!("{base}-{lang}")
                    };
                    add_tag(&mut output, &name, value, None);
                }
            }
            continue;
        }
        match &chunk.id {
            b"seAl" => {
                let data = blocks::bytes(input, chunk.data.clone(), &mut budget)?;
                xmp::extract_seal(&data, &mut output);
            }
            b"caBX" => {
                let data = blocks::bytes(input, chunk.data.clone(), &mut budget)?;
                super::jumbf::extract_block(data, at, &mut documents, &mut output, options);
            }
            b"MHDR" | b"JHDR" | b"TERM" if &layout.signature != PNG => {
                let data = blocks::bytes(input, chunk.data.clone(), &mut budget)?;
                network_header(&chunk.id, &data, &mut output)?;
            }
            b"IHDR" | b"bKGD" | b"acTL" | b"pHYs" | b"gAMA" | b"sRGB" | b"cHRM" | b"cICP"
            | b"sCAL" | b"sTER" | b"vpAg" | b"tIME" => {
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
    let end = chunks.last().expect("end chunk").span().end;
    if end < layout.len {
        let end_chunk = String::from_utf8_lossy(&layout.end);
        warning(
            &mut output,
            end,
            format!("[minor] Trailer data after {kind} {end_chunk} chunk"),
        );
    }
    exif::composites(&mut output);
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
        let messages = photoshop::extract(data, false, output, options);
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

fn network_header(id: &[u8; 4], data: &[u8], output: &mut Metadata) -> Result<(), Error> {
    let start = output.tags.len();
    match (id, data) {
        (b"MHDR", data) if data.len() == 28 => {
            for (name, bytes) in [
                "ImageWidth",
                "ImageHeight",
                "TicksPerSecond",
                "NominalLayerCount",
                "NominalFrameCount",
                "NominalPlayTime",
                "SimplicityProfile",
            ]
            .into_iter()
            .zip(data.as_chunks::<4>().0)
            {
                let value = be32(bytes);
                let display = (name == "SimplicityProfile").then(|| format!("0x{value:08x}"));
                add_tag(output, name, value, display.as_deref());
            }
        }
        (b"TERM", [action, rest @ ..]) if rest.is_empty() || rest.len() == 9 => {
            let actions = [
                "Show Last Frame",
                "Display Nothing",
                "Show First Frame",
                "Repeat Sequence",
            ];
            add_tag(
                output,
                "TerminationAction",
                u32::from(*action),
                actions.get(usize::from(*action)).copied(),
            );
            if let [end, delay @ ..] = rest {
                add_tag(
                    output,
                    "IterationEndAction",
                    u32::from(*end),
                    actions[..3].get(usize::from(*end)).copied(),
                );
                add_tag(output, "Delay", be32(delay), None);
                add_tag(output, "IterationMax", be32(&delay[4..]), None);
            }
        }
        (b"JHDR", data) if data.len() == 16 => {
            add_tag(output, "ImageWidth", be32(data), None);
            add_tag(output, "ImageHeight", be32(&data[4..]), None);
            let [
                color,
                depth,
                compression,
                interlace,
                alpha_depth,
                alpha_compression,
                alpha_filter,
                alpha_interlace,
            ] = data[8..].try_into().expect("eight JHDR fields");
            let color_display = match color {
                8 => Some("Gray"),
                10 => Some("Color"),
                12 => Some("Gray Alpha"),
                14 => Some("Color Alpha"),
                _ => None,
            };
            for (name, value, display) in [
                ("ColorType", color, color_display),
                ("BitDepth", depth, None),
                (
                    "Compression",
                    compression,
                    (compression == 8).then_some("Huffman-coded baseline JPEG"),
                ),
                (
                    "Interlace",
                    interlace,
                    match interlace {
                        0 => Some("Sequential"),
                        8 => Some("Progressive"),
                        _ => None,
                    },
                ),
                ("AlphaBitDepth", alpha_depth, None),
                (
                    "AlphaCompression",
                    alpha_compression,
                    match alpha_compression {
                        0 => Some("MNG Grayscale IDAT"),
                        8 => Some("JNG 8-bit Grayscale JDAA"),
                        _ => None,
                    },
                ),
                (
                    "AlphaFilter",
                    alpha_filter,
                    (alpha_filter == 0).then_some("Adaptive MNG (N/A for JPEG)"),
                ),
                (
                    "AlphaInterlace",
                    alpha_interlace,
                    (alpha_interlace == 0).then_some("Noninterlaced"),
                ),
            ] {
                add_tag(output, name, u32::from(value), display);
            }
        }
        _ => return Err(Error::InvalidContainer("invalid MNG or JNG header")),
    }
    for tag in &mut output.tags[start..] {
        tag.group = Group::Mng;
    }
    Ok(())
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
        (b"tIME", [year_high, year_low, month, day, hour, minute, second]) => {
            let year = u16::from_be_bytes([*year_high, *year_low]);
            add_tag(
                output,
                "ModifyDate",
                format!("{year:04}:{month:02}:{day:02} {hour:02}:{minute:02}:{second:02}"),
                None,
            );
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
                SRGB_INTENTS.get(usize::from(*value)).copied(),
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
        (b"cICP", &[primaries, transfer, matrix, full_range]) => {
            fn lookup(table: &[(u32, &'static str)], value: u8) -> Option<&'static str> {
                table
                    .iter()
                    .find(|(id, _)| *id == u32::from(value))
                    .map(|(_, label)| *label)
            }
            for (name, value, display) in [
                (
                    "ColorPrimaries",
                    primaries,
                    lookup(icc::PRIMARIES, primaries),
                ),
                (
                    "TransferCharacteristics",
                    transfer,
                    lookup(icc::TRANSFER, transfer),
                ),
                ("MatrixCoefficients", matrix, lookup(icc::MATRIX, matrix)),
                ("VideoFullRangeFlag", full_range, None),
            ] {
                add_tag(output, name, u32::from(value), display);
                output.tags.last_mut().expect("PNG tag").location = Some("PNG-cICP".into());
            }
        }
        (b"sCAL", [unit, rest @ ..]) => {
            if let Some((width, height)) = split(rest) {
                let unit_label = match *unit {
                    1 => Some("meters"),
                    2 => Some("radians"),
                    _ => None,
                };
                add_tag(output, "SubjectUnits", u32::from(*unit), unit_label);
                add_tag(
                    output,
                    "SubjectPixelWidth",
                    width.iter().copied().map(char::from).collect::<String>(),
                    None,
                );
                add_tag(
                    output,
                    "SubjectPixelHeight",
                    height.iter().copied().map(char::from).collect::<String>(),
                    None,
                );
            }
        }
        (b"sTER", &[mode]) => {
            let display = match mode {
                0 => Some("Cross-fuse Layout"),
                1 => Some("Diverging-fuse Layout"),
                _ => None,
            };
            add_tag(output, "StereoMode", u32::from(mode), display);
        }
        (b"vpAg", data) if data.len() == 9 => {
            add_tag(output, "VirtualImageWidth", be32(data), None);
            add_tag(output, "VirtualImageHeight", be32(&data[4..]), None);
            add_tag(output, "VirtualPageUnits", u32::from(data[8]), None);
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

fn encode_text(key: &[u8], value: Option<&str>) -> Result<Vec<u8>, Error> {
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
    encode_profile(IPTC_KEY, b"IPTC profile", irb)
}

fn encode_profile(key: &[u8], name: &[u8], block: &[u8]) -> Result<Vec<u8>, Error> {
    let mut raw = vec![b'\n'];
    raw.extend_from_slice(name);
    raw.extend(format!("\n{:8}\n", block.len()).as_bytes());
    for line in block.chunks(36) {
        raw.extend(photoshop::hex(line).as_bytes());
        raw.push(b'\n');
    }
    let mut data = key.to_vec();
    data.extend([0, 0]);
    data.extend(compress(&raw)?);
    encoded(b"zTXt", &data)
}

fn rewrite_profiles(
    input: &mut (impl Read + Seek),
    chunks: &[Chunk],
    keys: &[Vec<u8>],
    edits: &[Edit],
    options: &WriteOptions,
    budget: &mut u64,
    report: &mut WriteReport,
) -> Result<Vec<(usize, Family, Vec<u8>)>, Error> {
    let mut replacements = Vec::new();
    let routes: Vec<_> = edits
        .iter()
        .map(|edit| {
            EDIT_FAMILIES
                .iter()
                .copied()
                .find(|family| family.writes(edit))
        })
        .collect();
    for (index, (chunk, key)) in chunks.iter().zip(keys).enumerate() {
        let Some(raw_kind) = key.strip_prefix(b"Raw profile type ") else {
            continue;
        };
        let candidates: &[Family] = match raw_kind {
            b"exif" => &[Family::Exif],
            b"APP1" => &[Family::Exif, Family::Xmp],
            b"xmp" => &[Family::Xmp],
            b"icc" | b"icm" => &[Family::Icc],
            b"8bim" => &[Family::Iptc],
            _ => continue,
        };
        // an XMP profile also takes the copies of names EXIF or IPTC take
        let shadowed = candidates.contains(&Family::Xmp)
            && edits.iter().filter_map(Edit::selector).any(xmp::shadows);
        if !shadowed
            && !routes
                .iter()
                .flatten()
                .any(|family| candidates.contains(family))
        {
            continue;
        }
        let data = blocks::bytes(input, chunk.data.clone(), budget)?;
        let invalid = || Error::InvalidContainer("invalid PNG raw profile");
        let (_, text) = split(&data).ok_or_else(invalid)?;
        let (text, _) = text_payload(&chunk.id, text, budget)?;
        let name = text
            .split(|&byte| byte == b'\n')
            .nth(1)
            .ok_or_else(invalid)?;
        let block = raw_profile(&text).ok_or_else(invalid)?;
        let irb = (raw_kind == b"8bim").then_some(block.as_slice());
        let (family, prefix, body) = if let Some(irb) = irb {
            // An existing Photoshop profile can acquire its first IPTC resource.
            (
                Family::Iptc,
                &[][..],
                photoshop::iptc_block(irb)?.unwrap_or_default(),
            )
        } else if let Some(data) = block.strip_prefix(EXIF_APP1) {
            (Family::Exif, EXIF_APP1, data)
        } else if let Some(data) = block.strip_prefix(XMP_APP1) {
            (Family::Xmp, XMP_APP1, data)
        } else if let [family] = candidates {
            (*family, &[][..], block.as_slice())
        } else {
            continue;
        };
        if family == Family::Exif
            && edits
                .iter()
                .any(|edit| matches!(edit, Edit::ClearExif) || edit.is_clear_all())
        {
            // The reference removes legacy EXIF only if a write is published.
            replacements.push((index, family, Vec::new()));
            continue;
        }
        if edits.iter().any(|edit| {
            edit.is_clear_all()
                && !match family {
                    Family::Iptc => {
                        edit.keeps_block(crate::KeepBlock::Iptc)
                            || edit.keeps_block(crate::KeepBlock::Photoshop)
                    }
                    Family::Icc => edit.keeps_block(crate::KeepBlock::Icc),
                    Family::Xmp => edit.keeps_block(crate::KeepBlock::Xmp),
                    Family::Irb => edit.keeps_block(crate::KeepBlock::Photoshop),
                    Family::Exif => false,
                }
        }) {
            replacements.push((index, family, Vec::new()));
            continue;
        }
        // every edit reaches only this block, routed as in the standard
        // chunks: the first family that has the name, plus edit-only XMP copies
        let (changes, raw_report) = blocks::rewrite_secondary(
            edits,
            &vec![true; edits.len()],
            EDIT_FAMILIES,
            options,
            false,
            xmp::Carrier::Embedded,
            |kind| Ok((kind == family).then(|| body.to_vec())),
        )?;
        for (index, outcome) in raw_report.outcomes.into_iter().enumerate() {
            if outcome == EditOutcome::Applied {
                report.outcomes[index] = EditOutcome::Applied;
            }
        }
        for warning in raw_report.warnings {
            if !report.warnings.contains(&warning) {
                report.warnings.push(warning);
            }
        }
        for (_, block) in changes {
            let block = if let Some(irb) = irb {
                photoshop::with_iptc(irb, &block)?
            } else {
                block
            };
            let bytes = if block.is_empty() {
                Vec::new()
            } else {
                let block = [prefix, &block].concat();
                encode_profile(key, name, &block)?
            };
            replacements.push((index, family, bytes));
        }
    }
    Ok(replacements)
}

/// The metadata block a chunk of `family` holds, keeping the ICC profile name
/// and the Photoshop resources around IPTC for writing it back.
fn read_block(
    input: &mut (impl Read + Seek),
    chunk: &Chunk,
    family: Family,
    budget: &mut u64,
    icc_name: &mut Vec<u8>,
    iptc_irb: &mut Vec<u8>,
) -> Result<Option<Vec<u8>>, Error> {
    let data = blocks::bytes(input, chunk.data.clone(), budget)?;
    let invalid = || Error::InvalidContainer("invalid PNG metadata chunk");
    match family {
        Family::Exif => {
            let data = data.strip_prefix(b"Exif\0\0").unwrap_or(&data);
            if let Some([0, _, _, _, _, compressed @ ..]) =
                Some(data).filter(|data| data.first() == Some(&0))
            {
                Ok(Some(decompress(compressed, budget)?))
            } else {
                Ok(Some(data.to_vec()))
            }
        }
        Family::Icc => {
            let (name, compressed) = split(&data).ok_or_else(invalid)?;
            *icc_name = name.to_vec();
            let compressed = compressed.strip_prefix(&[0]).ok_or_else(invalid)?;
            Ok(Some(decompress(compressed, budget)?))
        }
        Family::Xmp if &chunk.id == b"tXMP" => Ok(Some(data)),
        Family::Xmp | Family::Iptc => {
            let (_, text) = split(&data).ok_or_else(invalid)?;
            let (text, _) = text_payload(&chunk.id, text, budget)?;
            if family == Family::Xmp {
                return Ok(Some(text));
            }
            let raw = raw_profile(&text).ok_or_else(invalid)?;
            if raw.starts_with(b"8BIM") {
                *iptc_irb = raw;
                Ok(photoshop::iptc_block(iptc_irb)?.map(<[u8]>::to_vec))
            } else {
                Ok(Some(raw))
            }
        }
        Family::Irb => unreachable!(),
    }
}

/// The chunk that holds `data` of `family`, or nothing when the block is gone.
fn encode_block(
    family: Family,
    data: &[u8],
    icc_name: &[u8],
    iptc_irb: &[u8],
) -> Result<Vec<u8>, Error> {
    if data.is_empty() && (family != Family::Iptc || iptc_irb.is_empty()) {
        return Ok(Vec::new());
    }
    match family {
        Family::Icc => {
            let mut body = icc_name.to_vec();
            body.extend([0, 0]);
            body.extend(compress(data)?);
            encoded(b"iCCP", &body)
        }
        Family::Exif => encoded(b"eXIf", data),
        Family::Xmp => {
            let mut body = XMP_KEY.to_vec();
            body.extend([0; 5]);
            body.extend(data);
            encoded(b"iTXt", &body)
        }
        Family::Iptc => {
            let irb = photoshop::with_iptc(iptc_irb, data)?;
            if irb.is_empty() {
                Ok(Vec::new())
            } else {
                encode_iptc(&irb)
            }
        }
        Family::Irb => unreachable!(),
    }
}

const SRGB_INTENTS: [&str; 4] = [
    "Perceptual",
    "Relative Colorimetric",
    "Saturation",
    "Absolute Colorimetric",
];

#[derive(Clone, Copy)]
enum NativeField {
    Gamma,
    Srgb,
    ModifyDate,
    Physical(usize),
    PhysicalAll,
    ProfileName,
}

impl NativeField {
    fn find(selector: &crate::TagSelector) -> Option<Self> {
        if selector.group.is_some_and(|group| group != Group::Png) {
            return None;
        }
        match selector.name.to_ascii_lowercase().as_str() {
            "gamma" => Some(Self::Gamma),
            "srgbrendering" => Some(Self::Srgb),
            "modifydate" => Some(Self::ModifyDate),
            "pixelsperunitx" => Some(Self::Physical(0)),
            "pixelsperunity" => Some(Self::Physical(4)),
            "pixelunits" => Some(Self::Physical(8)),
            "phys" => Some(Self::PhysicalAll),
            "profilename" => Some(Self::ProfileName),
            _ => None,
        }
    }

    fn id(self) -> [u8; 4] {
        match self {
            Self::Gamma => *b"gAMA",
            Self::Srgb => *b"sRGB",
            Self::ModifyDate => *b"tIME",
            Self::ProfileName => *b"iCCP",
            Self::Physical(_) | Self::PhysicalAll => *b"pHYs",
        }
    }
}

fn label_or_number(value: &Value, choices: &[&str]) -> Option<u8> {
    if let Value::Text(text) = value
        && let Some(index) = choices
            .iter()
            .position(|label| text.eq_ignore_ascii_case(label))
    {
        return Some(index as u8);
    }
    let number = usize::try_from(value.as_u64()?).ok()?;
    (number < choices.len()).then_some(number as u8)
}

fn png_date(value: &Value) -> Option<Vec<u8>> {
    let Value::Text(value) = value else {
        return None;
    };
    let (date, time) = value.split_once(' ')?;
    let parts = date
        .split(':')
        .chain(time.split(':'))
        .map(str::parse::<u16>)
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    let [year, month, day, hour, minute, second] = parts[..] else {
        return None;
    };
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let mut bytes = year.to_be_bytes().to_vec();
    bytes.extend([
        month as u8,
        day as u8,
        hour as u8,
        minute as u8,
        second as u8,
    ]);
    Some(bytes)
}

type NativeChunks = std::collections::BTreeMap<[u8; 4], (Option<usize>, Vec<u8>)>;

fn edit_native(
    input: &mut (impl Read + Seek),
    chunks: &[Chunk],
    pending: &mut NativeChunks,
    field: NativeField,
    value: Option<&Value>,
    budget: &mut u64,
) -> Result<Option<bool>, Error> {
    let id = field.id();
    if let Some(value) = value {
        let replaced = match field {
            NativeField::Gamma => value
                .as_f64()
                .map(|value| (1e5 / value).round())
                .filter(|value| (1.0..=f64::from(u32::MAX)).contains(value))
                .map(|value| (value as u32).to_be_bytes().to_vec()),
            NativeField::Srgb => label_or_number(value, &SRGB_INTENTS).map(|value| vec![value]),
            NativeField::ModifyDate => png_date(value),
            NativeField::Physical(8) => {
                label_or_number(value, &["Unknown", "meters"]).map(|value| vec![value])
            }
            NativeField::Physical(_) => value
                .as_u64()
                .and_then(|value| u32::try_from(value).ok())
                .map(|value| value.to_be_bytes().to_vec()),
            NativeField::PhysicalAll | NativeField::ProfileName => None,
        };
        let Some(replaced) = replaced else {
            return Ok(None);
        };
        let previous = chunks.iter().position(|chunk| chunk.id == id);
        if let NativeField::Physical(at) = field {
            let (_, previous_data) = match pending.entry(id) {
                std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::btree_map::Entry::Vacant(entry) => {
                    let data = if let Some(index) = previous {
                        if chunks[index].data.end - chunks[index].data.start != 9 {
                            return Err(Error::InvalidContainer("invalid PNG pHYs chunk"));
                        }
                        blocks::bytes(input, chunks[index].data.clone(), budget)?
                    } else {
                        Vec::new()
                    };
                    entry.insert((previous, data))
                }
            };
            if previous_data.is_empty() {
                previous_data.extend(b"\0\0\x0b\x12\0\0\x0b\x12\x01");
            }
            previous_data[at..at + replaced.len()].copy_from_slice(&replaced);
        } else {
            pending.insert(id, (previous, replaced));
        }
        return Ok(Some(true));
    }
    if matches!(field, NativeField::Physical(_)) {
        return Ok(Some(false));
    }
    let previous = chunks.iter().position(|chunk| chunk.id == id);
    let changed =
        previous.is_some() || pending.get(&id).is_some_and(|(_, bytes)| !bytes.is_empty());
    pending.insert(id, (previous, Vec::new()));
    Ok(Some(changed))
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

pub(crate) fn writes_tag(selector: &TagSelector) -> bool {
    selector.group.is_none_or(|group| group == Group::Png)
        && (NativeField::find(selector).is_some()
            || TEXT_KEYS
                .iter()
                .any(|(_, name)| selector.name.eq_ignore_ascii_case(name)))
}

pub(crate) fn rewrite(
    input: &mut (impl Read + Seek),
    output: &mut impl Write,
    edits: &[Edit],
    options: &WriteOptions,
) -> Result<WriteReport, Error> {
    let layout = scan(input)?;
    // ExifTool identifies APNG as PNG while writing.
    let (_, kind, _) = layout.file();
    let chunks = &layout.chunks;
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
    let mut text: std::collections::BTreeMap<&str, Option<String>> =
        std::collections::BTreeMap::new();
    let mut native = NativeChunks::new();
    let mut requested_icc_name = None;
    let mut shared = Vec::new();
    let mut text_outcomes = vec![EditOutcome::Absent; edits.len()];
    let mut shared_positions = Vec::new();
    let mut secondary = Vec::new();
    let mut remove_jumbf = false;
    let clear_pos = edits.iter().rposition(Edit::is_clear_all);
    let drop_text = clear_pos.is_some_and(|pos| !edits[pos].keeps_block(crate::KeepBlock::PngText));
    let mut dropped_extra = false;
    let has_seal = chunks.iter().any(|chunk| &chunk.id == b"seAl");
    let mut remove_seal = false;
    for (index, edit) in edits.iter().enumerate() {
        if has_seal && (edit.is_clear_all() || edit.removes_seal()) {
            remove_seal = true;
            text_outcomes[index] = EditOutcome::Applied;
        }
        if edit.is_clear_all() {
            if !edit.keeps_block(crate::KeepBlock::Jumbf)
                && chunks.iter().any(|chunk| &chunk.id == b"caBX")
            {
                text_outcomes[index] = EditOutcome::Applied;
                remove_jumbf = true;
            }
            if !edit.keeps_block(crate::KeepBlock::PngText) {
                text.clear();
                native.clear();
                requested_icc_name = None;
                for (chunk_idx, chunk) in chunks.iter().enumerate() {
                    if &chunk.id == b"tIME"
                        || (matches!(&chunk.id, b"tEXt" | b"zTXt" | b"iTXt")
                            && kinds[chunk_idx].is_none())
                    {
                        dropped_extra = true;
                        text_outcomes[index] = EditOutcome::Applied;
                        break;
                    }
                }
            }
            shared.push(edit.clone());
            shared_positions.push(index);
            secondary.push(false);
            continue;
        }
        if super::jumbf::removes_all(edit) {
            if chunks.iter().any(|chunk| &chunk.id == b"caBX") {
                text_outcomes[index] = EditOutcome::Applied;
                remove_jumbf = true;
            }
            continue;
        }
        if let Edit::Set(selector, _) | Edit::Remove(selector) = edit
            && let Some(field) = NativeField::find(selector)
        {
            let value = match edit {
                Edit::Set(_, value) => Some(value),
                _ => None,
            };
            if matches!(field, NativeField::ProfileName) {
                if let Some(value) = value {
                    let Value::Text(name) = value else {
                        return Err(Error::InvalidValue {
                            tag: selector.clone(),
                            reason: "PNG profile name takes a Latin-1 string",
                        });
                    };
                    let bytes: Vec<_> = name
                        .chars()
                        .map(|ch| u8::try_from(u32::from(ch)))
                        .collect::<Result<_, _>>()
                        .ok()
                        .filter(|name: &Vec<_>| {
                            !name.is_empty() && name.len() <= 79 && !name.contains(&0)
                        })
                        .ok_or_else(|| Error::InvalidValue {
                            tag: selector.clone(),
                            reason: "PNG profile name must be 1 to 79 Latin-1 bytes without NUL",
                        })?;
                    requested_icc_name = Some((index, bytes));
                }
            } else {
                let changed = edit_native(input, chunks, &mut native, field, value, &mut budget)?
                    .ok_or_else(|| Error::InvalidValue {
                    tag: selector.clone(),
                    reason: "value cannot be stored in this PNG chunk",
                })?;
                if changed {
                    text_outcomes[index] = EditOutcome::Applied;
                }
            }
            continue;
        }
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
                Edit::Set(_, Value::Text(value)) if !value.contains('\0') => {
                    let stored = if *key == "create-date" || *key == "modify-date" {
                        xmp::format_date(value).unwrap_or_else(|| value.clone())
                    } else {
                        value.clone()
                    };
                    Some(stored)
                }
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
            // without a group, the copies in existing EXIF, IPTC and XMP
            // blocks follow: the first of those that has the name creates
            // it, later ones only edit it, and no block is created
            if selector.group.is_none() {
                shared.push(edit.clone());
                shared_positions.push(index);
                secondary.push(true);
            }
        } else {
            shared.push(edit.clone());
            shared_positions.push(index);
            secondary.push(false);
        }
    }
    // The reference edits each chunk of a repeated family on its own, but
    // fails on repeated EXIF (its second IFD0 "references previous IFD0
    // directory") unless the EXIF edits only clear it.
    let clears_exif = shared
        .iter()
        .any(|edit| matches!(edit, Edit::ClearExif) || edit.is_clear_all())
        && shared.iter().zip(&secondary).all(|(edit, secondary)| {
            *secondary
                || matches!(edit, Edit::ClearExif)
                || edit.is_clear_all()
                || !Family::Exif.writes(edit)
        });
    let found = |family| {
        kinds
            .iter()
            .enumerate()
            .filter(move |(_, kind)| **kind == Some(family))
            .map(|(index, _)| index)
    };
    let mut icc_name = b"icm".to_vec();
    let mut iptc_irb = Vec::new();
    let (changes, mut report) = blocks::rewrite_secondary(
        &shared,
        &secondary,
        EDIT_FAMILIES,
        options,
        false,
        xmp::Carrier::ReadOnly,
        |family| {
            let mut matching = found(family);
            let Some(index) = matching.next() else {
                return Ok(None);
            };
            if family == Family::Exif && matching.next().is_some() && !clears_exif {
                return Err(Error::UnsafeRewrite("editing duplicate PNG EXIF chunks"));
            }
            read_block(
                input,
                &chunks[index],
                family,
                &mut budget,
                &mut icc_name,
                &mut iptc_irb,
            )
        },
    )?;
    // later chunks of a repeated family: each takes every edit, without
    // creating blocks, and keeps its own ICC name and Photoshop resources
    let mut duplicates = Vec::new();
    let most = EDIT_FAMILIES
        .iter()
        .map(|&family| found(family).count())
        .max();
    for nth in 1..most.unwrap_or(0) {
        let mut held = Vec::new();
        let (changes, pass) = blocks::rewrite_secondary(
            &shared,
            &vec![true; shared.len()],
            EDIT_FAMILIES,
            options,
            false,
            xmp::Carrier::ReadOnly,
            |family| {
                let Some(index) = found(family).nth(nth) else {
                    return Ok(None);
                };
                let (mut name, mut irb) = (b"icm".to_vec(), Vec::new());
                let block = read_block(
                    input,
                    &chunks[index],
                    family,
                    &mut budget,
                    &mut name,
                    &mut irb,
                )?;
                held.push((family, index, name, irb));
                Ok(block)
            },
        )?;
        for (family, data) in changes {
            let (_, index, name, irb) = held
                .iter()
                .find(|(kind, ..)| *kind == family)
                .expect("a changed family was read");
            let name = requested_icc_name.as_ref().map_or(name, |(_, name)| name);
            duplicates.push((*index, encode_block(family, &data, name, irb)?));
        }
        for (outcome, applied) in report.outcomes.iter_mut().zip(pass.outcomes) {
            if applied == EditOutcome::Applied {
                *outcome = applied;
            }
        }
        for warning in pass.warnings {
            if !report.warnings.contains(&warning) {
                report.warnings.push(warning);
            }
        }
    }
    // Non-standard EXIF and XMP profiles are updated in place alongside the
    // standard chunks. An existing raw ICC profile is a standard edit target.
    let raw = rewrite_profiles(
        input,
        chunks,
        &keys,
        &shared,
        options,
        &mut budget,
        &mut report,
    )?;
    for (index, applied) in shared_positions.into_iter().zip(report.outcomes) {
        if applied == EditOutcome::Applied {
            text_outcomes[index] = applied;
        }
    }
    report.outcomes = text_outcomes;
    let first_data = chunks
        .iter()
        .position(|chunk| image_data(&chunk.id) || chunk.id == layout.end)
        .expect("end chunk");
    // the reference reports late text chunks even when nothing changes
    let mut moved = vec![false; chunks.len()];
    if image_data(&chunks[first_data].id) {
        let mut data_chunk = String::from_utf8_lossy(&chunks[first_data].id);
        let mut can_move = true;
        for (index, chunk) in chunks.iter().enumerate().skip(first_data + 1) {
            if move_barrier(&chunk.id) {
                can_move = false;
            }
            if image_data(&chunk.id) {
                data_chunk = String::from_utf8_lossy(&chunk.id);
            } else if chunk.move_before_data() {
                moved[index] = can_move;
                let action = if can_move { "fixed" } else { "can't be moved" };
                let warning = format!(
                    "[minor] Text/EXIF chunk(s) found after {kind} {data_chunk} ({action})"
                );
                if !report.warnings.contains(&warning) {
                    report.warnings.push(warning);
                }
            }
        }
    }
    if !report.changed() {
        copy(input, output, 0..layout.len)?;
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
    let first_palette = chunks
        .iter()
        .position(|chunk| &chunk.id == b"PLTE")
        .unwrap_or(first_data)
        .min(first_data);

    let mut added = vec![Vec::new(); chunks.len()];
    let mut replacements = vec![None; chunks.len()];
    if drop_text && dropped_extra {
        for (index, chunk) in chunks.iter().enumerate() {
            if &chunk.id == b"tIME"
                || (matches!(&chunk.id, b"tEXt" | b"zTXt" | b"iTXt") && kinds[index].is_none())
            {
                replacements[index] = Some(Vec::new());
            }
        }
    }
    let raw_icc = raw.iter().any(|(_, family, _)| *family == Family::Icc);
    for (index, _, bytes) in raw {
        replacements[index] = Some(bytes);
    }
    for (index, bytes) in duplicates {
        replacements[index] = Some(bytes);
    }
    let mut time = None;
    let mut physical = None;
    let mut color = Vec::new();
    let edited_srgb = native.contains_key(b"sRGB");
    for (id, (index, data)) in native {
        let bytes = if data.is_empty() {
            Vec::new()
        } else {
            encoded(&id, &data)?
        };
        if let Some(index) = index {
            replacements[index] = Some(bytes);
        } else if !bytes.is_empty() {
            match &id {
                b"pHYs" => physical = Some(bytes),
                b"tIME" => time = Some(bytes),
                _ => color.push(bytes),
            }
        }
    }
    let early = !color.is_empty();
    let mut directories = Vec::new();
    for (key, value) in text {
        let mut found = false;
        for (index, stored) in keys.iter().enumerate() {
            if stored.eq_ignore_ascii_case(key.as_bytes()) {
                found = true;
                replacements[index] = Some(encode_text(stored, value.as_deref())?);
            }
        }
        if !found && let Some(value) = value.as_deref() {
            added[first_data].push(encode_text(key.as_bytes(), Some(value))?);
        }
    }
    if let Some(bytes) = time {
        added[first_data].push(bytes);
    }
    let mut embed_icc = false;
    let mut new_exif = None;
    for family in [Family::Icc, Family::Iptc, Family::Xmp, Family::Exif] {
        let Some((_, data)) = changes.iter().find(|(kind, _)| *kind == family) else {
            continue;
        };
        let old = kinds.iter().position(|kind| *kind == Some(family));
        if family == Family::Icc && raw_icc && old.is_none() {
            continue;
        }
        let name = match &requested_icc_name {
            Some((_, name)) => name,
            None => &icc_name,
        };
        let bytes = encode_block(family, data, name, &iptc_irb)?;
        if !bytes.is_empty() {
            match family {
                Family::Icc => {
                    embed_icc = true;
                    if let Some((index, _)) = &requested_icc_name {
                        report.outcomes[*index] = EditOutcome::Applied;
                    }
                }
                Family::Iptc if old.is_none() => {
                    report
                        .warnings
                        .retain(|warning| !warning.starts_with("[minor] "));
                    report
                        .warnings
                        .push("[minor] Creating non-standard IPTC in PNG".into());
                }
                _ => {}
            }
        }
        if let Some(index) = old {
            replacements[index] = Some(bytes);
        } else {
            match family {
                Family::Icc => color.insert(0, bytes),
                Family::Iptc => directories.push(bytes),
                Family::Xmp => {
                    directories.extend(physical.take());
                    directories.push(bytes);
                }
                Family::Exif => new_exif = Some(bytes),
                Family::Irb => unreachable!(),
            }
        }
    }
    directories.extend(physical);
    if early {
        color.extend(directories);
    } else {
        added[first_data].extend(directories);
    }
    added[first_data].extend(new_exif);
    added[first_palette].splice(..0, color);
    if embed_icc && !edited_srgb {
        for (index, chunk) in chunks.iter().enumerate() {
            if &chunk.id == b"sRGB" {
                replacements[index] = Some(Vec::new());
            }
        }
    }
    let write_chunk = |index: usize, input: &mut _, output: &mut _| -> Result<(), Error> {
        if remove_jumbf && &chunks[index].id == b"caBX"
            || remove_seal && &chunks[index].id == b"seAl"
        {
            Ok(())
        } else if let Some(bytes) = &replacements[index] {
            io::copy(&mut bytes.as_slice(), output)
                .map(|_| ())
                .map_err(Error::from)
        } else {
            copy(input, output, chunks[index].span())
        }
    };
    output.write_all(&layout.signature)?;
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
    copy(
        input,
        output,
        chunks.last().expect("end chunk").span().end..layout.len,
    )?;
    Ok(report)
}
