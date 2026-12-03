//! FlashPix and other Windows compound binary files (DOC, PPT, XLS and so on):
//! the sector tables, the directory and the document property sets.

use std::collections::HashMap;
use std::io::{Read, Seek};

use super::blocks::{self, Family};
use crate::{ByteOrder, Diagnostic, Error, Group, Metadata, ReadOptions, Tag, Value};

const SIGNATURE: &[u8] = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1";
const END_OF_CHAIN: u32 = 0xffff_fffe;
const FREE: u32 = 0xffff_ffff;
const VT_VECTOR: u32 = 0x1000;

/// Extensions that keep their own file type, with their MIME types.
const TYPES: &[(&str, &str)] = &[
    ("DOC", "application/msword"),
    (
        "DOCX",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    ),
    ("DOCM", "application/vnd.ms-word.document.macroEnabled.12"),
    ("DOT", "application/msword"),
    (
        "DOTX",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.template",
    ),
    (
        "DOTM",
        "application/vnd.ms-word.template.macroEnabledTemplate",
    ),
    ("POT", "application/vnd.ms-powerpoint"),
    (
        "POTX",
        "application/vnd.openxmlformats-officedocument.presentationml.template",
    ),
    (
        "POTM",
        "application/vnd.ms-powerpoint.template.macroEnabled.12",
    ),
    ("PPS", "application/vnd.ms-powerpoint"),
    (
        "PPSX",
        "application/vnd.openxmlformats-officedocument.presentationml.slideshow",
    ),
    (
        "PPSM",
        "application/vnd.ms-powerpoint.slideshow.macroEnabled.12",
    ),
    ("PPT", "application/vnd.ms-powerpoint"),
    (
        "PPTX",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation",
    ),
    (
        "PPTM",
        "application/vnd.ms-powerpoint.presentation.macroEnabled.12",
    ),
    ("THMX", "application/vnd.ms-officetheme"),
    ("XLA", "application/vnd.ms-excel"),
    ("XLAM", "application/vnd.ms-excel.addin.macroEnabled.12"),
    ("XLS", "application/vnd.ms-excel"),
    (
        "XLSX",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    ),
    ("XLSM", "application/vnd.ms-excel.sheet.macroEnabled.12"),
    (
        "XLSB",
        "application/vnd.ms-excel.sheet.binary.macroEnabled.12",
    ),
    ("XLT", "application/vnd.ms-excel"),
    (
        "XLTX",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.template",
    ),
    ("XLTM", "application/vnd.ms-excel.template.macroEnabled.12"),
    ("FLA", "application/vnd.adobe.fla"),
    ("VSD", "application/x-visio"),
];
const OTHER_TYPES: &[(&str, &str)] = &[("FPX", "image/vnd.fpx"), ("MAX", "application/x-3ds")];

const SUMMARY: &[(u32, &str)] = &[
    (0x02, "Title"),
    (0x03, "Subject"),
    (0x04, "Author"),
    (0x05, "Keywords"),
    (0x06, "Comments"),
    (0x07, "Template"),
    (0x08, "LastModifiedBy"),
    (0x09, "RevisionNumber"),
    (0x0a, "TotalEditTime"),
    (0x0b, "LastPrinted"),
    (0x0c, "CreateDate"),
    (0x0d, "ModifyDate"),
    (0x0e, "Pages"),
    (0x0f, "Words"),
    (0x10, "Characters"),
    (0x11, "ThumbnailClip"),
    (0x12, "Software"),
    (0x13, "Security"),
    (0x22, "CreatedBy"),
    (0x23, "DocumentID"),
];

const DOCUMENT: &[(u32, &str)] = &[
    (0x02, "Category"),
    (0x03, "PresentationTarget"),
    (0x04, "Bytes"),
    (0x05, "Lines"),
    (0x06, "Paragraphs"),
    (0x07, "Slides"),
    (0x08, "Notes"),
    (0x09, "HiddenSlides"),
    (0x0a, "MMClips"),
    (0x0b, "ScaleCrop"),
    (0x0c, "HeadingPairs"),
    (0x0d, "TitleOfParts"),
    (0x0e, "Manager"),
    (0x0f, "Company"),
    (0x10, "LinksUpToDate"),
    (0x11, "CharCountWithSpaces"),
    (0x13, "SharedDoc"),
    (0x16, "HyperlinksChanged"),
    (0x17, "AppVersion"),
    (0x1a, "ContentType"),
    (0x1b, "ContentStatus"),
    (0x1c, "Language"),
    (0x1d, "DocVersion"),
];

pub(super) fn detect(head: &[u8]) -> bool {
    head.starts_with(SIGNATURE)
}

fn push(output: &mut Metadata, name: &str, value: Value, display: Option<String>) {
    let mut tag = Tag::new(Group::FlashPix, name, value);
    tag.display = display;
    output.tags.push(tag);
}

fn warn(output: &mut Metadata, offset: u64, message: impl Into<String>) {
    let message = message.into();
    if !output
        .diagnostics
        .iter()
        .any(|item| item.message == message)
    {
        output.diagnostics.push(Diagnostic { offset, message });
    }
}

/// The sector reader over the file and its FAT.
struct Sectors<'a, R> {
    input: &'a mut R,
    order: ByteOrder,
    size: u64,
    header: u64,
    fat: Vec<u8>,
    budget: u64,
}

impl<R: Read + Seek> Sectors<'_, R> {
    fn sector(&mut self, sector: u32) -> Result<Vec<u8>, Error> {
        let start = u64::from(sector) * self.size + self.header;
        blocks::bytes(self.input, start..start + self.size, &mut self.budget)
    }

    /// Follows a FAT chain, or `None` when it loops or leaves the file.
    fn chain(&mut self, mut sector: u32) -> Result<Option<Vec<u8>>, Error> {
        let mut data = Vec::new();
        let mut seen = std::collections::HashSet::new();
        while sector < END_OF_CHAIN {
            if !seen.insert(sector) {
                return Ok(None);
            }
            match self.sector(sector) {
                Ok(bytes) => data.extend(bytes),
                Err(Error::Io(error)) if error.kind() == std::io::ErrorKind::UnexpectedEof => {
                    return Ok(None);
                }
                Err(error) => return Err(error),
            }
            let at = sector as usize * 4;
            let Some(next) = self.fat.get(at..at + 4) else {
                return Ok(None);
            };
            sector = self.order.u32(next);
        }
        Ok(Some(data))
    }
}

/// Follows a mini-FAT chain inside the mini stream.
fn mini_chain(
    stream: &[u8],
    mini_fat: &[u8],
    order: ByteOrder,
    size: usize,
    mut sector: u32,
) -> Option<Vec<u8>> {
    let mut data = Vec::new();
    let mut seen = std::collections::HashSet::new();
    while sector < END_OF_CHAIN {
        if !seen.insert(sector) {
            return None;
        }
        let start = sector as usize * size;
        data.extend_from_slice(stream.get(start..start + size)?);
        let at = sector as usize * 4;
        sector = order.u32(mini_fat.get(at..at + 4)?);
    }
    Some(data)
}

pub(super) fn read(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
    extension: Option<&str>,
) -> Result<Metadata, Error> {
    let mut budget = options.max_metadata_bytes;
    let header = blocks::bytes(input, 0..512, &mut budget)?;
    let extension = extension.map(str::to_ascii_uppercase);
    let kind = extension
        .as_deref()
        .filter(|ext| TYPES.iter().any(|(name, _)| name == ext))
        .unwrap_or("FPX")
        .to_owned();
    let mut output = Metadata::default();
    let order = if header[0x1c..0x1e] == [0xff, 0xfe] {
        ByteOrder::Big
    } else {
        ByteOrder::Little
    };
    let word = |at: usize| u32::from(order.u16(&header[at..]));
    let long = |at: usize| order.u32(&header[at..]);
    let (Some(size), Some(mini_size)) = (
        1u64.checked_shl(word(0x1e)).filter(|&size| size >= 64),
        1usize.checked_shl(word(0x20)).filter(|&size| size >= 4),
    ) else {
        return Err(Error::UnsupportedFormat);
    };
    let (fat_count, dir_start, cutoff, mini_start) =
        (long(0x2c), long(0x30), long(0x38), long(0x3c));
    let (mut dif_start, dif_count) = (long(0x44), long(0x48));
    let mut sectors = Sectors {
        input,
        order,
        size,
        header: size.max(512),
        fat: Vec::new(),
        budget,
    };

    // the FAT sector list starts in the header and continues in DIF sectors
    let mut list = header[0x4c..].to_vec();
    let (mut found, mut difs) = (0, 0);
    let mut seen = std::collections::HashSet::new();
    loop {
        for entry in list.as_chunks::<4>().0 {
            let sector = order.u32(entry);
            if sector == FREE {
                continue;
            }
            match sectors.sector(sector) {
                Ok(bytes) => sectors.fat.extend(bytes),
                Err(Error::Io(_)) => {
                    warn(
                        &mut output,
                        0,
                        format!("Error reading FAT from sector {sector}"),
                    );
                    return Ok(finish(output, kind));
                }
                Err(error) => return Err(error),
            }
            found += 1;
        }
        if dif_start >= END_OF_CHAIN {
            break;
        }
        difs += 1;
        if difs > dif_count {
            warn(&mut output, 0, "Unterminated DIF FAT");
            break;
        }
        if !seen.insert(dif_start) {
            warn(&mut output, 0, "Cyclical reference in DIF FAT");
            break;
        }
        let Ok(sector) = sectors.sector(dif_start) else {
            warn(
                &mut output,
                0,
                format!("Error reading DIF sector {dif_start}"),
            );
            return Ok(finish(output, kind));
        };
        let end = sector.len() - 4;
        dif_start = order.u32(&sector[end..]);
        list = sector[..end].to_vec();
    }
    if found != fat_count {
        warn(
            &mut output,
            0,
            format!("Bad number of FAT sectors (expected {fat_count} but found {found})"),
        );
    }
    let (Some(mini_fat), Some(directory)) = (sectors.chain(mini_start)?, sectors.chain(dir_start)?)
    else {
        warn(&mut output, 0, "Error reading mini-FAT or directory stream");
        return Ok(finish(output, kind));
    };

    let mut mini_stream: Option<Vec<u8>> = None;
    let mut state = State::default();
    for entry in directory.as_chunks::<128>().0 {
        let kind_byte = entry[0x42];
        if kind_byte == 0 {
            continue;
        }
        if kind_byte > 5 {
            warn(
                &mut output,
                0,
                format!("Invalid directory entry type {kind_byte}"),
            );
            break;
        }
        let length = usize::from(order.u16(&entry[0x40..])).min(32);
        let units: Vec<u16> = entry[..length * 2]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect();
        let name = String::from_utf16_lossy(&units);
        let name = name.split('\0').next().unwrap_or_default().to_owned();
        if name == "0" {
            warn(
                &mut output,
                0,
                "[minor] Use the ExtractEmbedded option to extract embedded information",
            );
        }
        let start = order.u32(&entry[0x74..]);
        let stream_size = order.u32(&entry[0x78..]);
        if mini_stream.is_none() {
            let Some(stream) = sectors.chain(start)? else {
                warn(&mut output, 0, "Error loading Mini-FAT stream");
                break;
            };
            mini_stream = Some(stream);
        }
        // shortcut: FlashPix image property sets, Word tables, FLA contents and
        // embedded-document numbering are not read, port them with fixtures
        let stream = match name.as_str() {
            "\u{5}SummaryInformation"
            | "\u{5}DocumentSummaryInformation"
            | "\u{1}CompObj"
            | "ICC Profile 0001"
            | "Current User"
            | "Preview" => name.as_str(),
            _ => continue,
        };
        if kind_byte != 2 {
            continue;
        }
        let data = if stream_size == 0 {
            Some(Vec::new())
        } else if stream_size >= cutoff {
            sectors.chain(start)?
        } else {
            let mini = mini_stream.as_deref().unwrap_or_default();
            mini_chain(mini, &mini_fat, order, mini_size, start)
        };
        let Some(mut data) = data else {
            warn(
                &mut output,
                0,
                format!("Error reading {} stream", stream_name(stream)),
            );
            continue;
        };
        if data.is_empty() {
            continue;
        }
        match stream {
            "\u{5}SummaryInformation" => properties(&data, false, &mut output, &mut state),
            "\u{5}DocumentSummaryInformation" => properties(&data, true, &mut output, &mut state),
            _ if (stream_size as usize) > data.len() => warn(&mut output, 0, "Truncated object"),
            "\u{1}CompObj" => {
                if let Some(length) = data.get(0x1c..0x20).map(|bytes| order.u32(bytes)) {
                    push(&mut output, "CompObjUserTypeLen", length.into(), None);
                    if let Some(text) = data.get(0x20..0x20 + length as usize) {
                        let text = string(text);
                        state.user_type = Some(text.clone());
                        push(&mut output, "CompObjUserType", text.into(), None);
                    }
                }
            }
            "ICC Profile 0001" if data.len() > 0x1c => {
                data.truncate(stream_size as usize);
                Family::Icc.extract(&data[0x1c..], 0, &mut output, options);
            }
            "Current User" => {
                data.truncate(stream_size as usize);
                if data.len() >= 12 {
                    let size = ByteOrder::Little.u32(&data[4..]) as usize;
                    let at = ByteOrder::Little.u32(&data[8..]) as usize;
                    if let Some(len) = size.checked_sub(at + 4)
                        && data.len() >= size + 8
                    {
                        let user = &data[8 + at..8 + at + len];
                        push(&mut output, "CurrentUser", string(user).into(), None);
                    }
                }
            }
            "Preview" => {
                data.truncate(stream_size as usize);
                if data.len() > 47 && data[47..].starts_with(b"\xff\xd8\xff") {
                    push(
                        &mut output,
                        "PreviewImage",
                        Value::Bytes(data[47..].to_vec()),
                        None,
                    );
                }
            }
            _ => {}
        }
    }
    let kind = if kind == "FPX" {
        // the reference names the file after the application that wrote it
        let writer = state.user_type.or(state.software).unwrap_or_default();
        [("Excel", "XLS"), ("PowerPoint", "PPT"), ("Word", "DOC")]
            .into_iter()
            .find(|(pattern, _)| writer.contains(pattern))
            .map(|(_, name)| name.to_owned())
            .or_else(|| writer.starts_with("3ds Max").then(|| "MAX".to_owned()))
            .unwrap_or(kind)
    } else {
        kind
    };
    Ok(finish(output, kind))
}

fn stream_name(stream: &str) -> &str {
    match stream {
        "\u{5}SummaryInformation" => "SummaryInfo",
        "\u{5}DocumentSummaryInformation" => "DocumentInfo",
        "\u{1}CompObj" => "CompObj",
        "ICC Profile 0001" => "ICC_Profile",
        "Current User" => "CurrentUser",
        _ => "PreviewImage",
    }
}

fn finish(mut output: Metadata, kind: String) -> Metadata {
    let mime = TYPES
        .iter()
        .chain(OTHER_TYPES)
        .find_map(|(name, mime)| (*name == kind).then_some(*mime))
        .unwrap_or("image/vnd.fpx");
    let mut file = blocks::file(&kind, &kind, mime);
    file.tags.append(&mut output.tags);
    file.diagnostics = output.diagnostics;
    file
}

#[derive(Default)]
struct State {
    software: Option<String>,
    user_type: Option<String>,
}

fn string(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    bytes[..end].iter().map(|&b| char::from(b)).collect()
}

// shortcut: single-byte code pages other than UTF-8 and UTF-16 decode as
// Latin-1, which matches ASCII text only; port the reference's charset maps
// when non-ASCII documents need comparing
fn decode(bytes: &[u8], code_page: Option<u32>) -> String {
    let text = match code_page {
        Some(65001) => String::from_utf8_lossy(bytes).into_owned(),
        Some(1200) => utf16(bytes, ByteOrder::Little),
        _ => bytes.iter().map(|&b| char::from(b)).collect(),
    };
    text.split('\0').next().unwrap_or_default().to_owned()
}

fn utf16(bytes: &[u8], order: ByteOrder) -> String {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| order.u16(pair))
        .collect();
    String::from_utf16_lossy(&units)
}

/// The reference's `ConvertUnixTime` with whole seconds.
fn unix_time(seconds: f64) -> String {
    if seconds == 0.0 {
        return "0000:00:00 00:00:00".into();
    }
    let mut whole = seconds.floor();
    let fraction = seconds - whole;
    // `%.0f` rounds half to even
    if fraction > 0.5 {
        whole += 1.0;
    }
    let days = (whole / 86400.0).floor() as i64;
    let rest = whole as i64 - days * 86400;
    let (year, month, day) = civil(days);
    format!(
        "{year:4}:{month:02}:{day:02} {:02}:{:02}:{:02}",
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

/// Days since 1970-01-01 to a proleptic Gregorian date.
fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}

fn time_span(seconds: f64) -> String {
    if seconds == 0.0 {
        return "0".into();
    }
    if seconds < 60.0 {
        format!("{} seconds", crate::number::perl(seconds))
    } else if seconds < 3600.0 {
        format!("{:.1} minutes", seconds / 60.0)
    } else if seconds < 86400.0 {
        format!("{:.1} hours", seconds / 3600.0)
    } else {
        format!("{:.1} days", seconds / 86400.0)
    }
}

/// Decodes one fixed-width item.
type Reader = fn(ByteOrder, &[u8]) -> Value;

/// Reads one property value of `kind` at `*at`, as the reference's `ReadFPXValue`.
fn value(
    data: &[u8],
    at: &mut usize,
    kind: u32,
    mut no_pad: bool,
    code_page: Option<u32>,
    order: ByteOrder,
    output: &mut Metadata,
) -> Vec<Value> {
    let end = data.len();
    let format = kind & 0x0fff;
    let mut values = Vec::new();
    let fixed: Option<(usize, Reader)> = match format {
        2 | 11 => Some((2, |o, b| Value::Signed(i64::from(o.u16(b) as i16)))),
        3 | 10 => Some((4, |o, b| Value::Signed(i64::from(o.u32(b) as i32)))),
        4 => Some((4, |o, b| Value::Float(f64::from(f32::from_bits(o.u32(b)))))),
        5 => Some((8, |o, b| Value::Float(f64::from_bits(o.u64(b))))),
        16 => Some((1, |_, b| Value::Signed(i64::from(b[0] as i8)))),
        17 => Some((1, |_, b| Value::Unsigned(u64::from(b[0])))),
        18 => Some((2, |o, b| Value::Unsigned(u64::from(o.u16(b))))),
        19 => Some((4, |o, b| Value::Unsigned(u64::from(o.u32(b))))),
        20 => Some((8, |o, b| Value::Signed(o.u64(b) as i64))),
        21 => Some((8, |o, b| Value::Unsigned(o.u64(b)))),
        _ => None,
    };
    let variable = match format {
        7 | 64 => Some(8),
        8 | 12 | 30 | 31 | 65 | 71 => Some(4),
        72 => Some(16),
        _ => None,
    };
    if fixed.is_none() && variable.is_none() {
        if kind == 0 {
            values.push(Value::Text(String::new()));
        }
        return values;
    }
    let mut count = 1;
    let flags = kind & 0xf000;
    if flags == VT_VECTOR {
        no_pad = true;
        if *at + 4 > end {
            warn(output, *at as u64, "Incorrect FPX VT_VECTOR size");
            return values;
        }
        count = order.u32(&data[*at..]) as usize;
        if count == 0 {
            values.push(Value::Text(String::new()));
        }
        *at += 4;
    } else if flags != 0 {
        warn(output, *at as u64, "Unknown FPX property");
        return values;
    }
    if let Some((width, read)) = fixed {
        // the reference advances by count squared times the width, so do the same
        let size = width.saturating_mul(count);
        if *at + size > end {
            warn(
                output,
                *at as u64,
                format!("Incorrect FPX {} size", fixed_name(format)),
            );
            return values;
        }
        values.extend(
            data[*at..*at + size]
                .chunks_exact(width)
                .map(|bytes| read(order, bytes)),
        );
        *at += (count.saturating_mul(size) + 3) & !3;
        return values;
    }
    let size = variable.unwrap_or(4);
    let mut previous: Option<usize> = None;
    for _ in 0..count {
        if *at + size > end {
            warn(
                output,
                *at as u64,
                format!("Truncated FPX {} value", variable_name(format)),
            );
            break;
        }
        // vector items are sometimes padded to 4 bytes and sometimes not
        if no_pad && let Some(len) = previous.filter(|len| len & 3 != 0) {
            let pad = 4 - (len & 3);
            if *at + pad + size <= end && data[*at..*at + pad].iter().all(|&b| b == 0) {
                *at += pad;
            }
        }
        previous = None;
        let item = match format {
            12 => {
                let sub = order.u32(&data[*at..]);
                *at += size;
                let items = value(data, at, sub, no_pad, code_page, order, output);
                let Some(item) = join(items) else { break };
                values.push(item);
                continue;
            }
            64 => {
                let seconds = 1e-7 * order.u64(&data[*at..]) as f64;
                // spans shorter than a year stay seconds, as the reference does
                if seconds > 365.0 * 86400.0 {
                    Value::Text(file_time(data, *at, order))
                } else {
                    Value::Float(seconds)
                }
            }
            7 => {
                let days = f64::from_bits(order.u64(&data[*at..]));
                let seconds = if days == 0.0 {
                    0.0
                } else {
                    (days - 25569.0) * 86400.0
                };
                Value::Text(unix_time(seconds))
            }
            8 | 30 | 31 => {
                let mut len = order.u32(&data[*at..]) as usize;
                if format == 31 {
                    len *= 2;
                }
                if *at + len + 4 > end {
                    warn(
                        output,
                        *at as u64,
                        format!("Truncated {} value", variable_name(format)),
                    );
                    break;
                }
                let bytes = &data[*at + 4..*at + 4 + len];
                let text = if format == 31 {
                    let text = utf16(bytes, order);
                    text.split('\0').next().unwrap_or_default().to_owned()
                } else {
                    decode(bytes, code_page)
                };
                previous = Some(len);
                *at += if no_pad { len } else { (len + 3) & !3 };
                Value::Text(text)
            }
            65 | 71 => {
                let len = order.u32(&data[*at..]) as usize;
                if *at + len + 4 > end {
                    warn(
                        output,
                        *at as u64,
                        format!("Truncated {} value", variable_name(format)),
                    );
                    break;
                }
                let bytes = data[*at + 4..*at + 4 + len].to_vec();
                *at += (len + 3) & !3;
                Value::Bytes(bytes)
            }
            _ => Value::Text(guid(&data[*at..*at + 16], order)),
        };
        *at += size;
        values.push(item);
    }
    values
}

fn file_time(data: &[u8], at: usize, order: ByteOrder) -> String {
    let day = 86400.0;
    let mut seconds = 1e-7 * order.u64(&data[at..]) as f64;
    let zero = 134_774.0 * day;
    seconds -= zero;
    let century = 100.0 * 365.0 * day;
    if !(0.0..=century).contains(&seconds) {
        // some software writes the wrong byte order within each word
        let high = ByteOrder::Big.u32(&data[at..]) as f64;
        let low = ByteOrder::Big.u32(&data[at + 4..]) as f64;
        let swapped = (high + low * 4_294_967_296.0) * 1e-7 - zero;
        if swapped > 0.0 && swapped < century {
            seconds = swapped;
        } else if seconds < 0.0 && seconds + zero > 0.0 {
            seconds += zero;
        }
    }
    unix_time(seconds)
}

/// The reference's `GetGUID`, which reads the first three fields little-endian.
fn guid(bytes: &[u8], _: ByteOrder) -> String {
    let order = ByteOrder::Little;
    format!(
        "{:08X}-{:04X}-{:04X}-{}-{}",
        order.u32(bytes),
        order.u16(&bytes[4..]),
        order.u16(&bytes[6..]),
        hex(&bytes[8..10]),
        hex(&bytes[10..16])
    )
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}

fn fixed_name(format: u32) -> &'static str {
    match format {
        2 | 11 => "int16s",
        3 | 10 => "int32s",
        4 => "float",
        5 => "double",
        16 => "int8s",
        17 => "int8u",
        18 => "int16u",
        19 => "int32u",
        20 => "int64s",
        _ => "int64u",
    }
}

fn variable_name(format: u32) -> &'static str {
    match format {
        7 => "VT_DATE",
        8 => "VT_BSTR",
        12 => "VT_VARIANT",
        30 => "VT_LPSTR",
        31 => "VT_LPWSTR",
        64 => "VT_FILETIME",
        65 => "VT_BLOB",
        71 => "VT_CF",
        _ => "VT_CLSID",
    }
}

/// A nested value in scalar context: several items join with the list separator.
fn join(items: Vec<Value>) -> Option<Value> {
    match items.len() {
        0 => None,
        1 => items.into_iter().next(),
        _ => Some(Value::Text(
            items
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", "),
        )),
    }
}

/// Parses a property set stream, as the reference's `ProcessProperties`.
/// `multi` also reads the second, user-defined section.
fn properties(data: &[u8], multi: bool, output: &mut Metadata, state: &mut State) {
    if data.len() < 48 {
        warn(output, 0, "Truncated FPX properties");
        return;
    }
    // the byte order mark decides, whatever the file header said
    let order = match data[..2] {
        [0xfe, 0xff] => ByteOrder::Little,
        [0xff, 0xfe] => ByteOrder::Big,
        _ => {
            warn(output, 0, "Bad FPX property byte order mark");
            return;
        }
    };
    let mut pos = order.u32(&data[44..]) as usize;
    if pos < 48 {
        warn(output, 0, "Bad FPX property section offset");
        return;
    }
    let end = data.len();
    let table = if multi { DOCUMENT } else { SUMMARY };
    for _ in 0..2 {
        if pos + 8 > end {
            break;
        }
        let size = order.u32(&data[pos..]) as usize;
        if size == 0 {
            break;
        }
        let entries = order.u32(&data[pos + 4..]) as usize;
        if entries
            .checked_mul(8)
            .and_then(|bytes| bytes.checked_add(pos + 8))
            .is_none_or(|stop| stop > end)
        {
            warn(output, pos as u64, "Truncated property list");
            break;
        }
        let mut dictionary: HashMap<u32, String> = HashMap::new();
        let mut code_page = None;
        let mut index = 0;
        while index < entries {
            let entry = pos + 8 + 8 * index;
            let id = order.u32(&data[entry..]);
            let offset = order.u32(&data[entry + 4..]) as usize;
            let Some(start) = (pos + 4).checked_add(offset).filter(|&start| start < end) else {
                break;
            };
            let kind = order.u32(&data[pos + offset..]);
            index += 1;
            let mut at = start;
            if id == 0 {
                for _ in 0..kind {
                    if at + 8 > end {
                        break;
                    }
                    let key = order.u32(&data[at..]);
                    let len = order.u32(&data[at + 4..]) as usize;
                    at += 8 + len;
                    if at > end {
                        break;
                    }
                    let name = string(&data[at - len..at]);
                    if !name.is_empty() {
                        dictionary.insert(key, name);
                    }
                }
                continue;
            }
            let custom = dictionary.get(&id).cloned();
            let values = value(data, &mut at, kind, false, code_page, order, output);
            if values.is_empty() {
                warn(output, start as u64, "Error reading property value");
                continue;
            }
            if custom.is_none() && (id == 1 || id == 0x8000_0000) {
                let value = values[0].clone();
                if id == 1 {
                    let page = match value {
                        Value::Signed(page) if page < 0 => page + 0x10000,
                        ref other => other.as_f64().unwrap_or_default() as i64,
                    };
                    code_page = u32::try_from(page).ok();
                    let label = CODE_PAGES
                        .iter()
                        .find_map(|(id, name)| (i64::from(*id) == page).then_some(*name))
                        .map_or_else(|| format!("Unknown ({page})"), str::to_owned);
                    push(output, "CodePage", Value::Signed(page), Some(label));
                } else {
                    push(output, "LocaleIndicator", value, None);
                }
                continue;
            }
            let name = match &custom {
                Some(name) if name == "_PID_LINKBASE" || name == "_PID_HLINKS" => name.clone(),
                Some(name) => tag_name(name),
                None => match table.iter().find(|(key, _)| *key == id) {
                    Some((_, name)) => (*name).to_owned(),
                    None => continue,
                },
            };
            if name.is_empty() {
                continue;
            }
            emit(output, state, &name, values, custom.is_some(), order);
        }
        if index < entries {
            warn(output, pos as u64, "Truncated property data");
        }
        if !multi {
            break;
        }
        pos += size;
    }
}

/// A dictionary name made into a tag name: words capitalized, odd characters dropped.
fn tag_name(name: &str) -> String {
    let mut out = String::new();
    let mut upper = true;
    for ch in name.chars() {
        if ch == ' ' {
            upper = true;
            continue;
        }
        let ch = if upper { ch.to_ascii_uppercase() } else { ch };
        upper = false;
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch);
        }
    }
    out
}

fn yes_no(value: &Value) -> Option<String> {
    Some(match value.as_f64()? as i64 {
        0 => "No".into(),
        1 => "Yes".into(),
        other => format!("Unknown ({other})"),
    })
}

fn emit(
    output: &mut Metadata,
    state: &mut State,
    name: &str,
    values: Vec<Value>,
    custom: bool,
    order: ByteOrder,
) {
    let first = values[0].clone();
    if values.len() > 1 {
        let printed = values
            .iter()
            .map(|item| Value::Text(item.to_string()))
            .collect();
        if name == "TitleOfParts"
            && let Value::Text(text) = &first
            && text.starts_with("3ds Max")
        {
            state.software = Some("3ds Max".into());
        }
        let mut tag = Tag::new(Group::FlashPix, name, Value::List(values));
        tag.list = true;
        tag.printed = Some(Value::List(printed));
        output.tags.push(tag);
        return;
    }
    let (name, value, display) = match (name, custom) {
        ("_PID_LINKBASE", _) => {
            let Value::Bytes(bytes) = &first else { return };
            let text = utf16(bytes, ByteOrder::Little);
            (
                "HyperlinkBase",
                Value::Text(text.split('\0').next().unwrap_or_default().into()),
                None,
            )
        }
        ("_PID_HLINKS", _) => {
            let Value::Bytes(bytes) = &first else { return };
            let links = hyperlinks(bytes, order, output);
            let printed = links.clone();
            let mut tag = Tag::new(Group::FlashPix, "Hyperlinks", Value::List(links));
            tag.list = true;
            tag.printed = Some(Value::List(printed));
            output.tags.push(tag);
            return;
        }
        (_, true) => (name, first, None),
        ("TotalEditTime", _) => {
            let display = first.as_f64().map(time_span);
            (name, first, display)
        }
        ("Software", _) => {
            state.software = Some(first.to_string());
            (name, first, None)
        }
        ("TitleOfParts", _) => {
            if first.to_string().starts_with("3ds Max") {
                state.software = Some("3ds Max".into());
            }
            (name, first, None)
        }
        ("Security", _) => {
            let display = first.as_f64().map(|bits| security(bits as u64));
            (name, first, display)
        }
        ("ScaleCrop" | "LinksUpToDate" | "SharedDoc" | "HyperlinksChanged", _) => {
            let display = yes_no(&first);
            (name, first, display)
        }
        ("AppVersion", _) => {
            let raw = first.as_f64().unwrap_or_default() as i64;
            let text = format!("{}.{:04}", raw >> 16, raw & 0xffff);
            (name, Value::Text(text), None)
        }
        _ => (name, first, None),
    };
    push(output, name, value, display);
}

fn security(bits: u64) -> String {
    if bits == 0 {
        return "None".into();
    }
    let names = [
        "Password protected",
        "Read-only recommended",
        "Read-only enforced",
        "Locked for annotations",
    ];
    (0..64)
        .filter(|bit| bits & (1 << bit) != 0)
        .map(|bit| {
            names
                .get(bit)
                .map_or_else(|| format!("[{bit}]"), |name| (*name).to_owned())
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The reference's `ProcessHyperlinks`: six variants per link, address and subaddress last.
fn hyperlinks(bytes: &[u8], order: ByteOrder, output: &mut Metadata) -> Vec<Value> {
    if bytes.len() < 4 {
        return Vec::new();
    }
    let count = order.u32(bytes);
    let mut at = 4;
    let mut items = Vec::new();
    for _ in 0..count {
        let found = value(bytes, &mut at, 12, false, None, order, output);
        let Some(item) = join(found) else {
            break;
        };
        items.push(item);
    }
    items
        .chunks(6)
        .filter_map(|link: &[Value]| {
            let mut address = link.get(4)?.to_string();
            if let Some(sub) = link
                .get(5)
                .map(ToString::to_string)
                .filter(|s| !s.is_empty())
            {
                address = format!("{address}#{sub}");
            }
            Some(Value::Text(address))
        })
        .collect()
}

const CODE_PAGES: &[(u32, &str)] = &[
    (37, "IBM EBCDIC US-Canada"),
    (437, "DOS United States"),
    (500, "IBM EBCDIC International"),
    (708, "Arabic (ASMO 708)"),
    (709, "Arabic (ASMO-449+, BCON V4)"),
    (710, "Arabic - Transparent Arabic"),
    (720, "DOS Arabic (Transparent ASMO)"),
    (737, "DOS Greek (formerly 437G)"),
    (775, "DOS Baltic"),
    (850, "DOS Latin 1 (Western European)"),
    (852, "DOS Latin 2 (Central European)"),
    (855, "DOS Cyrillic (primarily Russian)"),
    (857, "DOS Turkish"),
    (858, "DOS Multilingual Latin 1 with Euro"),
    (860, "DOS Portuguese"),
    (861, "DOS Icelandic"),
    (862, "DOS Hebrew"),
    (863, "DOS French Canadian"),
    (864, "DOS Arabic"),
    (865, "DOS Nordic"),
    (866, "DOS Russian (Cyrillic)"),
    (869, "DOS Modern Greek"),
    (870, "IBM EBCDIC Multilingual/ROECE (Latin 2)"),
    (874, "Windows Thai (same as 28605, ISO 8859-15)"),
    (875, "IBM EBCDIC Greek Modern"),
    (932, "Windows Japanese (Shift-JIS)"),
    (936, "Windows Simplified Chinese (PRC, Singapore)"),
    (949, "Windows Korean (Unified Hangul Code)"),
    (950, "Windows Traditional Chinese (Taiwan)"),
    (1026, "IBM EBCDIC Turkish (Latin 5)"),
    (1047, "IBM EBCDIC Latin 1/Open System"),
    (1140, "IBM EBCDIC US-Canada with Euro"),
    (1141, "IBM EBCDIC Germany with Euro"),
    (1142, "IBM EBCDIC Denmark-Norway with Euro"),
    (1143, "IBM EBCDIC Finland-Sweden with Euro"),
    (1144, "IBM EBCDIC Italy with Euro"),
    (1145, "IBM EBCDIC Latin America-Spain with Euro"),
    (1146, "IBM EBCDIC United Kingdom with Euro"),
    (1147, "IBM EBCDIC France with Euro"),
    (1148, "IBM EBCDIC International with Euro"),
    (1149, "IBM EBCDIC Icelandic with Euro"),
    (1200, "Unicode UTF-16, little endian"),
    (1201, "Unicode UTF-16, big endian"),
    (1250, "Windows Latin 2 (Central European)"),
    (1251, "Windows Cyrillic"),
    (1252, "Windows Latin 1 (Western European)"),
    (1253, "Windows Greek"),
    (1254, "Windows Turkish"),
    (1255, "Windows Hebrew"),
    (1256, "Windows Arabic"),
    (1257, "Windows Baltic"),
    (1258, "Windows Vietnamese"),
    (1361, "Korean (Johab)"),
    (10000, "Mac Roman (Western European)"),
    (10001, "Mac Japanese"),
    (10002, "Mac Traditional Chinese"),
    (10003, "Mac Korean"),
    (10004, "Mac Arabic"),
    (10005, "Mac Hebrew"),
    (10006, "Mac Greek"),
    (10007, "Mac Cyrillic"),
    (10008, "Mac Simplified Chinese"),
    (10010, "Mac Romanian"),
    (10017, "Mac Ukrainian"),
    (10021, "Mac Thai"),
    (10029, "Mac Latin 2 (Central European)"),
    (10079, "Mac Icelandic"),
    (10081, "Mac Turkish"),
    (10082, "Mac Croatian"),
    (12000, "Unicode UTF-32, little endian"),
    (12001, "Unicode UTF-32, big endian"),
    (20000, "CNS Taiwan"),
    (20001, "TCA Taiwan"),
    (20002, "Eten Taiwan"),
    (20003, "IBM5550 Taiwan"),
    (20004, "TeleText Taiwan"),
    (20005, "Wang Taiwan"),
    (20105, "IA5 (IRV International Alphabet No. 5, 7-bit)"),
    (20106, "IA5 German (7-bit)"),
    (20107, "IA5 Swedish (7-bit)"),
    (20108, "IA5 Norwegian (7-bit)"),
    (20127, "US-ASCII (7-bit)"),
    (20261, "T.61"),
    (20269, "ISO 6937 Non-Spacing Accent"),
    (20273, "IBM EBCDIC Germany"),
    (20277, "IBM EBCDIC Denmark-Norway"),
    (20278, "IBM EBCDIC Finland-Sweden"),
    (20280, "IBM EBCDIC Italy"),
    (20284, "IBM EBCDIC Latin America-Spain"),
    (20285, "IBM EBCDIC United Kingdom"),
    (20290, "IBM EBCDIC Japanese Katakana Extended"),
    (20297, "IBM EBCDIC France"),
    (20420, "IBM EBCDIC Arabic"),
    (20423, "IBM EBCDIC Greek"),
    (20424, "IBM EBCDIC Hebrew"),
    (20833, "IBM EBCDIC Korean Extended"),
    (20838, "IBM EBCDIC Thai"),
    (20866, "Russian/Cyrillic (KOI8-R)"),
    (20871, "IBM EBCDIC Icelandic"),
    (20880, "IBM EBCDIC Cyrillic Russian"),
    (20905, "IBM EBCDIC Turkish"),
    (20924, "IBM EBCDIC Latin 1/Open System with Euro"),
    (20932, "Japanese (JIS 0208-1990 and 0121-1990)"),
    (20936, "Simplified Chinese (GB2312)"),
    (20949, "Korean Wansung"),
    (21025, "IBM EBCDIC Cyrillic Serbian-Bulgarian"),
    (21027, "Extended Alpha Lowercase (deprecated)"),
    (21866, "Ukrainian/Cyrillic (KOI8-U)"),
    (28591, "ISO 8859-1 Latin 1 (Western European)"),
    (28592, "ISO 8859-2 (Central European)"),
    (28593, "ISO 8859-3 Latin 3"),
    (28594, "ISO 8859-4 Baltic"),
    (28595, "ISO 8859-5 Cyrillic"),
    (28596, "ISO 8859-6 Arabic"),
    (28597, "ISO 8859-7 Greek"),
    (28598, "ISO 8859-8 Hebrew (Visual)"),
    (28599, "ISO 8859-9 Turkish"),
    (28603, "ISO 8859-13 Estonian"),
    (28605, "ISO 8859-15 Latin 9"),
    (29001, "Europa 3"),
    (38598, "ISO 8859-8 Hebrew (Logical)"),
    (50220, "ISO 2022 Japanese with no halfwidth Katakana (JIS)"),
    (
        50221,
        "ISO 2022 Japanese with halfwidth Katakana (JIS-Allow 1 byte Kana)",
    ),
    (
        50222,
        "ISO 2022 Japanese JIS X 0201-1989 (JIS-Allow 1 byte Kana - SO/SI)",
    ),
    (50225, "ISO 2022 Korean"),
    (50227, "ISO 2022 Simplified Chinese"),
    (50229, "ISO 2022 Traditional Chinese"),
    (50930, "EBCDIC Japanese (Katakana) Extended"),
    (50931, "EBCDIC US-Canada and Japanese"),
    (50933, "EBCDIC Korean Extended and Korean"),
    (
        50935,
        "EBCDIC Simplified Chinese Extended and Simplified Chinese",
    ),
    (50936, "EBCDIC Simplified Chinese"),
    (50937, "EBCDIC US-Canada and Traditional Chinese"),
    (50939, "EBCDIC Japanese (Latin) Extended and Japanese"),
    (51932, "EUC Japanese"),
    (51936, "EUC Simplified Chinese"),
    (51949, "EUC Korean"),
    (51950, "EUC Traditional Chinese"),
    (52936, "HZ-GB2312 Simplified Chinese"),
    (
        54936,
        "Windows XP and later: GB18030 Simplified Chinese (4 byte)",
    ),
    (57002, "ISCII Devanagari"),
    (57003, "ISCII Bengali"),
    (57004, "ISCII Tamil"),
    (57005, "ISCII Telugu"),
    (57006, "ISCII Assamese"),
    (57007, "ISCII Oriya"),
    (57008, "ISCII Kannada"),
    (57009, "ISCII Malayalam"),
    (57010, "ISCII Gujarati"),
    (57011, "ISCII Punjabi"),
    (65000, "Unicode (UTF-7)"),
    (65001, "Unicode (UTF-8)"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_times_and_dictionary_names() {
        // 2007-02-09 16:23:23 UTC, as the reference prints the fixture's CreateDate
        assert_eq!(unix_time(1_171_038_203.4), "2007:02:09 16:23:23");
        assert_eq!(unix_time(1_171_038_203.6), "2007:02:09 16:23:24");
        assert_eq!(unix_time(-86400.0), "1969:12:31 00:00:00");
        assert_eq!(time_span(266.0), "4.4 minutes");
        assert_eq!(tag_name("custom text!"), "CustomText");
    }
}
