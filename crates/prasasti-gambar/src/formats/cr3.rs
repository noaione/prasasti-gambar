//! Canon CR3: an ISO BMFF file whose `moov` box holds Canon's `uuid` box
//! with the EXIF and maker notes as TIFF blocks (`CMT1` to `CMT4`), and an
//! XMP `uuid` box at the top level. The tracks hold the full-size JPEG and
//! Canon's timed metadata (`CTMD`); a third `uuid` box holds the preview.

use std::io::{Read, Seek, SeekFrom};

use super::heif::{self, tracks};
use super::{blocks, boxes};
use crate::makernotes::{self, Parent};
use crate::{
    ByteOrder, Diagnostic, Error, Group, Metadata, ReadOptions, Tag, Value, exif, number, xmp,
};

const CANON: [u8; 16] = [
    0x85, 0xc0, 0xb6, 0x87, 0x82, 0x0f, 0x11, 0xe0, 0x81, 0x11, 0xf4, 0xce, 0x46, 0x2b, 0x6a, 0x48,
];
const XMP: [u8; 16] = [
    0xbe, 0x7a, 0xcf, 0xcb, 0x97, 0xa9, 0x42, 0xe8, 0x9c, 0x71, 0x99, 0x94, 0x91, 0xe3, 0xaf, 0xac,
];

const PREVIEW: [u8; 16] = [
    0xea, 0xf4, 0x2b, 0x5e, 0x1c, 0x98, 0x4b, 0x88, 0xb9, 0xfb, 0xb7, 0xdc, 0x40, 0x6e, 0x4d, 0x16,
];

pub(super) fn detect(head: &[u8]) -> bool {
    head.get(4..12) == Some(b"ftypcrx ")
}

pub(super) fn read(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
) -> Result<Metadata, Error> {
    let mut budget = options.max_metadata_bytes;
    let end = input.seek(SeekFrom::End(0))?;
    let mut output = blocks::file("CR3", "CR3", "image/x-canon-cr3");
    let top = boxes::scan(input, 0..end)?;
    for found in &top {
        match &found.id {
            b"ftyp" => {
                let data = blocks::bytes(input, found.data.clone(), &mut budget)?;
                let mut brand = Tag::new(
                    Group::QuickTime,
                    "MajorBrand",
                    String::from_utf8_lossy(data.get(..4).unwrap_or_default())
                        .into_owned()
                        .into(),
                );
                brand.display = Some("Canon Raw (.CRX)".into());
                output.tags.push(brand);
                heif::brands(&mut output, &data);
            }
            b"moov" => {
                for child in boxes::scan(input, found.data.clone())? {
                    if &child.id == b"uuid" && uuid(input, &child, &mut budget)? == CANON {
                        let span = child.data.start + 16..child.data.end;
                        canon(input, span, &mut budget, &mut output, options)?;
                    }
                }
                movie(input, found, &mut budget, &mut output, options)?;
            }
            b"mdat" => {
                for (name, value) in [
                    ("MediaDataSize", found.data.end - found.data.start),
                    ("MediaDataOffset", found.data.start),
                ] {
                    let value = Value::Unsigned(value);
                    output.tags.push(Tag::new(Group::QuickTime, name, value));
                }
            }
            b"uuid" if uuid(input, found, &mut budget)? == PREVIEW => {
                preview(input, found, &mut budget, &mut output)?;
            }
            b"uuid" if uuid(input, found, &mut budget)? == XMP => {
                let data =
                    blocks::bytes(input, found.data.start + 16..found.data.end, &mut budget)?;
                let warnings = xmp::extract(&data, &mut output);
                output
                    .diagnostics
                    .extend(warnings.into_iter().map(|message| Diagnostic {
                        location: None,
                        offset: found.span.start,
                        message,
                    }));
            }
            _ => {}
        }
    }
    Ok(output)
}

fn uuid(
    input: &mut (impl Read + Seek),
    found: &boxes::BoxHeader,
    budget: &mut u64,
) -> Result<[u8; 16], Error> {
    let start = found.data.start;
    let bytes = blocks::bytes(input, start..(start + 16).min(found.data.end), budget)?;
    Ok(bytes.try_into().unwrap_or_default())
}

/// The boxes of Canon's `uuid` box (`Canon::uuid`).
fn canon(
    input: &mut (impl Read + Seek),
    span: std::ops::Range<u64>,
    budget: &mut u64,
    output: &mut Metadata,
    options: &ReadOptions,
) -> Result<(), Error> {
    for child in boxes::scan(input, span)? {
        let root = match &child.id {
            b"CMT1" => Group::Ifd0,
            b"CMT2" => Group::ExifIfd,
            b"CMT4" => Group::Gps,
            b"CMT3" | b"CNCV" | b"THMB" => Group::MakerNotes,
            _ => continue,
        };
        let data = blocks::bytes(input, child.data.clone(), budget)?;
        let mut canon_tag = |name: &str, value: Value| {
            let mut tag = Tag::new(Group::MakerNotes, name, value);
            tag.location = Some("Canon".into());
            output.tags.push(tag);
        };
        match &child.id {
            b"CNCV" => canon_tag(
                "CompressorVersion",
                String::from_utf8_lossy(&data).into_owned().into(),
            ),
            // a 16-byte header before the JPEG
            b"THMB" => canon_tag(
                "ThumbnailImage",
                Value::Bytes(data.get(16..).unwrap_or_default().to_vec()),
            ),
            b"CMT3" => maker_note(&data, output, options),
            _ => {
                // the reference gives these TIFF blocks no base
                if let Err(error) = exif::extract_as(&data, root, 0, output, options) {
                    output.diagnostics.push(Diagnostic {
                        location: None,
                        offset: child.span.start,
                        message: error.to_string(),
                    });
                }
            }
        }
    }
    Ok(())
}

/// CMT3: a TIFF header in front of Canon's maker-note IFD, whose offsets
/// count from the header (`ProcessCMT3`).
fn maker_note(data: &[u8], output: &mut Metadata, options: &ReadOptions) {
    let order = match data.get(..2) {
        Some(b"II") => ByteOrder::Little,
        Some(b"MM") => ByteOrder::Big,
        _ => return,
    };
    let text = |name: &str| {
        output
            .tags
            .iter()
            .find(|tag| tag.group == Group::Ifd0 && tag.name() == name)
            .map(|tag| tag.value().to_string())
            .unwrap_or_default()
    };
    let parent = Parent {
        make: text("Make"),
        model: text("Model"),
        block: Some(crate::makernotes::TiffBytes::Whole(data)),
        tiff_type: "",
        software: String::new(),
        exif_order: order,
    };
    let Some(note) = data.get(8..) else {
        return;
    };
    makernotes::extract(note, 8, 0, order, &parent, output, options);
}

fn movie<R: Read + Seek>(
    input: &mut R,
    moov: &boxes::BoxHeader,
    budget: &mut u64,
    output: &mut Metadata,
    options: &ReadOptions,
) -> Result<(), Error> {
    let first = output.tags.len();
    let mut read_samples =
        |input: &mut R,
         track: &boxes::BoxHeader,
         output: &mut Metadata,
         location: &str,
         budget: &mut u64| { samples(input, track, output, location, budget, options) };
    tracks::read(input, moov, output, budget, Some(&mut read_samples))?;
    // the reference takes a CR3's movie times as UTC and says so
    for tag in &mut output.tags[first..] {
        if tag.group == Group::QuickTime
            && tag.name().ends_with("Date")
            && let Value::Text(date) = &mut tag.raw
            && !date.starts_with('0')
        {
            date.push_str("+00:00");
        }
    }
    Ok(())
}

/// Where a track's samples are and how long they last.
#[derive(Default)]
struct SampleTable {
    description: Vec<u8>,
    /// Ticks per second.
    scale: u32,
    /// Runs of samples of one duration.
    times: Vec<(u32, u32)>,
    offset: Option<u64>,
    size: u64,
    video: bool,
}

fn sample_table(
    input: &mut (impl Read + Seek),
    parent: &boxes::BoxHeader,
    table: &mut SampleTable,
    budget: &mut u64,
) -> Result<(), Error> {
    for item in boxes::scan(input, parent.data.clone())? {
        if matches!(&item.id, b"mdia" | b"minf" | b"stbl") {
            sample_table(input, &item, table, budget)?;
            continue;
        }
        if !matches!(
            &item.id,
            b"mdhd" | b"hdlr" | b"stsd" | b"stts" | b"stsz" | b"co64" | b"stco"
        ) {
            continue;
        }
        let data = blocks::bytes(input, item.data, budget)?;
        let word = |at: usize| data.get(at..at + 4).map(boxes::u32be);
        match &item.id {
            // the scale follows two times of 4 or 8 bytes each
            b"mdhd" => {
                table.scale = word(if data.first() == Some(&1) { 20 } else { 12 }).unwrap_or(0)
            }
            b"hdlr" => table.video = data.get(8..12) == Some(b"vide"),
            // the first sample description
            b"stsd" => {
                let size = word(8).unwrap_or(0) as usize;
                table.description = data.get(8..8 + size).unwrap_or_default().to_vec();
            }
            b"stts" => {
                table.times = data
                    .get(8..)
                    .unwrap_or_default()
                    .as_chunks::<8>()
                    .0
                    .iter()
                    .take(word(4).unwrap_or(0) as usize)
                    .map(|run| (boxes::u32be(run), boxes::u32be(&run[4..])))
                    .collect();
            }
            // one size for every sample, or a list of them
            b"stsz" => {
                table.size = word(4)
                    .filter(|&size| size != 0)
                    .or(word(12))
                    .unwrap_or(0)
                    .into();
            }
            b"co64" => {
                table.offset = data
                    .get(8..16)
                    .and_then(|bytes| bytes.try_into().ok())
                    .map(u64::from_be_bytes);
            }
            _ => table.offset = word(8).map(u64::from),
        }
    }
    Ok(())
}

/// The description of a track's samples and its first sample: the reference
/// reads the full-size JPEG and the timed metadata.
fn samples(
    input: &mut (impl Read + Seek),
    track: &boxes::BoxHeader,
    output: &mut Metadata,
    location: &str,
    budget: &mut u64,
    options: &ReadOptions,
) -> Result<(), Error> {
    let mut table = SampleTable::default();
    sample_table(input, track, &mut table, budget)?;
    let entry = &table.description;
    let Some(format) = entry.get(4..8) else {
        return Ok(());
    };
    let format = String::from_utf8_lossy(format).into_owned();
    let mut jpeg = false;
    if table.video {
        jpeg = video_description(entry, output, location);
        let (count, ticks) = table
            .times
            .iter()
            .fold((0u64, 0u64), |(count, ticks), run| {
                let ticks = ticks.saturating_add(u64::from(run.0) * u64::from(run.1));
                (count + u64::from(run.0), ticks)
            });
        if ticks > 0 {
            let rate = count as f64 * f64::from(table.scale) / ticks as f64;
            let shown = number::perl((rate * 1000.0 + 0.5).floor() / 1000.0);
            heif::quicktime(output, Some(location), "VideoFrameRate", rate, Some(&shown));
        }
    } else {
        heif::quicktime(output, Some(location), "MetaFormat", format.as_str(), None);
    }
    let timed = format == "CTMD";
    let (Some(offset), Some(&(_, ticks))) = (table.offset, table.times.first()) else {
        return Ok(());
    };
    if !(jpeg || timed) {
        return Ok(());
    }
    for (name, ticks) in [("SampleTime", 0), ("SampleDuration", ticks)] {
        let seconds = f64::from(ticks) / f64::from(table.scale.max(1));
        let shown = blocks::duration(seconds);
        heif::quicktime(output, Some(location), name, seconds, Some(&shown));
    }
    let Some(end) = offset.checked_add(table.size) else {
        return Ok(());
    };
    // a sample over the budget is left out, as other previews are
    if table.size > *budget || end > input.seek(SeekFrom::End(0))? {
        return Ok(());
    }
    let data = blocks::bytes(input, offset..end, budget)?;
    if timed {
        ctmd(&data, output, location, options);
    } else {
        let value = Value::Bytes(data);
        heif::quicktime(output, Some(location), "JpgFromRaw", value, None);
    }
    Ok(())
}

/// A video sample description, with Canon's `CMP1` and `CDI1` boxes; whether
/// it says the samples are JPEG.
fn video_description(entry: &[u8], output: &mut Metadata, location: &str) -> bool {
    if entry.len() < 90 {
        return false;
    }
    let half = |at: usize| u16::from_be_bytes([entry[at], entry[at + 1]]);
    let fixed = |at: usize| f64::from(boxes::u32be(&entry[at..])) / 65536.0;
    let mut add = |name: &str, value: Value| {
        heif::quicktime(output, Some(location), name, value, None);
    };
    add(
        "CompressorID",
        String::from_utf8_lossy(&entry[4..8]).into_owned().into(),
    );
    add("SourceImageWidth", Value::Unsigned(half(32).into()));
    add("SourceImageHeight", Value::Unsigned(half(34).into()));
    add("XResolution", fixed(36).into());
    add("YResolution", fixed(40).into());
    add("BitDepth", Value::Unsigned(half(82).into()));
    // boxes follow the fixed fields, after four bytes of Canon's own
    let mut at = 90;
    let mut jpeg = false;
    while let Some(header) = entry.get(at..at + 8) {
        let size = boxes::u32be(header) as usize;
        let Some(data) = size
            .checked_sub(8)
            .and_then(|_| entry.get(at + 8..at + size))
        else {
            break;
        };
        match &header[4..] {
            b"JPEG" => jpeg = true,
            b"CMP1" => compression(data, output, location),
            b"CDI1" => dimensions(data, output, location),
            _ => {}
        }
        at += size;
    }
    jpeg
}

fn canon_tag(
    output: &mut Metadata,
    location: &str,
    name: &str,
    value: Value,
    shown: Option<String>,
) {
    let mut tag = Tag::new(Group::MakerNotes, name, value);
    tag.location = Some(location.into());
    tag.priority = 0;
    tag.display = shown;
    output.tags.push(tag);
}

/// Canon's `CMP1` box (`Canon::CMP1`).
fn compression(data: &[u8], output: &mut Metadata, location: &str) {
    let Some(data) = data.get(..27) else { return };
    let half = u16::from_be_bytes([data[4], data[5]]);
    let mut add = |name: &str, value: u32, shown: Option<String>| {
        let value = Value::Unsigned(value.into());
        canon_tag(output, location, name, value, shown);
    };
    add("CMP1Version", half.into(), Some(format!("{half:04x}")));
    for (name, at) in [
        ("ImageWidth", 8),
        ("ImageHeight", 12),
        ("TileWidth", 16),
        ("TileHeight", 20),
    ] {
        add(name, boxes::u32be(&data[at..]), None);
    }
    add("StoredBitDepth", data[24].into(), None);
    add("NumPlanes", (data[25] >> 4).into(), None);
    let layout = ["RGGB", "GRBG", "GBRG", "BGGR"];
    let code = data[25] & 0x0f;
    let shown = layout
        .get(usize::from(code))
        .map_or_else(|| format!("Unknown ({code})"), |name| (*name).to_owned());
    add("CFALayout", code.into(), Some(shown));
    let code = data[26] >> 4;
    let shown = match code {
        0 => "Raw/craw".into(),
        3 => "Raw from roll burst".into(),
        other => format!("Unknown ({other})"),
    };
    add("EncodingType", code.into(), Some(shown));
    add("WaveletLevels", (data[26] & 0x0f).into(), None);
}

/// The `IAD1` box inside Canon's `CDI1`, after four bytes.
fn dimensions(data: &[u8], output: &mut Metadata, location: &str) {
    if let Some(box_) = data.get(4..)
        && box_.get(4..8) == Some(b"IAD1")
        && let Some(size) = box_.get(12..16)
    {
        let width = u16::from_be_bytes([size[0], size[1]]);
        let height = u16::from_be_bytes([size[2], size[3]]);
        canon_tag(
            output,
            location,
            "ImageDimensions",
            format!("{width} {height}").into(),
            Some(format!("{width}x{height}")),
        );
    }
}

/// Canon timed metadata (`ProcessCTMD`): little-endian records of a size, a
/// type and six more header bytes.
fn ctmd(data: &[u8], output: &mut Metadata, location: &str, options: &ReadOptions) {
    let warn = |output: &mut Metadata, message: &str| {
        output.diagnostics.push(Diagnostic {
            location: None,
            offset: 0,
            message: message.into(),
        });
    };
    let mut rest = data;
    let mut tiff = false;
    while rest.len() > 6 {
        let size = u32::from_le_bytes([rest[0], rest[1], rest[2], rest[3]]) as usize;
        if size < 12 {
            return warn(output, "Short CTMD record");
        }
        let Some((record, next)) = rest.split_at_checked(size) else {
            return warn(output, "Truncated CTMD record");
        };
        let kind = u16::from_le_bytes([record[4], record[5]]);
        let body = &record[12..];
        let rational = |at: usize| {
            body.get(at..at + 4).map(|pair| {
                let over = u16::from_le_bytes([pair[2], pair[3]]);
                f64::from(u16::from_le_bytes([pair[0], pair[1]])) / f64::from(over)
            })
        };
        match kind {
            1 => {
                if let Some([_, _, low, high, month, day, hour, minute, second, part]) =
                    body.first_chunk()
                {
                    let year = u16::from_le_bytes([*low, *high]);
                    let time = format!(
                        "{year:04}:{month:02}:{day:02} {hour:02}:{minute:02}:{second:02}.{part:02}"
                    );
                    canon_tag(output, location, "TimeStamp", time.into(), None);
                }
            }
            4 => {
                if let Some(focal) = rational(0) {
                    let shown = format!("{focal:.1} mm");
                    canon_tag(output, location, "FocalLength", focal.into(), Some(shown));
                }
            }
            5 => {
                if let Some(number) = rational(0) {
                    let shown = format!("{number:.1}");
                    canon_tag(output, location, "FNumber", number.into(), Some(shown));
                }
                if let Some(seconds) = rational(4) {
                    let shown = crate::xmp::print_exposure_time(seconds);
                    canon_tag(
                        output,
                        location,
                        "ExposureTime",
                        seconds.into(),
                        Some(shown),
                    );
                }
                if let Some(iso) = body.get(8..12) {
                    // the high bit is a flag
                    let iso = u32::from_le_bytes([iso[0], iso[1], iso[2], iso[3]]) & 0x7fff_ffff;
                    canon_tag(output, location, "ISO", Value::Unsigned(iso.into()), None);
                }
            }
            // TIFF blocks, each after its length and the tag it stands for
            7..=9 => {
                let mut blocks = body;
                while let Some(head) = blocks.first_chunk::<8>() {
                    let length = u32::from_le_bytes([head[0], head[1], head[2], head[3]]) as usize;
                    let tag = u32::from_le_bytes([head[4], head[5], head[6], head[7]]);
                    let Some((block, next)) = (length >= 8 && matches!(tag, 0x8769 | 0x927c))
                        .then(|| blocks.split_at_checked(length))
                        .flatten()
                    else {
                        break;
                    };
                    blocks = next;
                    let block = &block[8..];
                    if !tiff && let Some(order @ (b"II" | b"MM")) = block.first_chunk::<2>() {
                        tiff = true;
                        let code = String::from_utf8_lossy(order).into_owned();
                        let shown = if order == b"II" {
                            "Little-endian (Intel, II)"
                        } else {
                            "Big-endian (Motorola, MM)"
                        };
                        let mut tag = Tag::new(Group::File, "ExifByteOrder", code.into());
                        tag.location = Some(location.into());
                        tag.priority = 0;
                        tag.display = Some(shown.into());
                        output.tags.push(tag);
                    }
                    // the reference lists nothing from the ExifIFD block
                    if tag == 0x927c {
                        let first = output.tags.len();
                        maker_note(block, output, options);
                        for tag in &mut output.tags[first..] {
                            tag.location = Some(location.into());
                            tag.priority = 0;
                        }
                    }
                }
            }
            14 if body.len() == 328 => lens_correction(body, output, location),
            _ => {}
        }
        rest = next;
    }
}

/// The curves of `Canon::LensCorrectionInfo`, 164 words whose first is the
/// number of points.
fn lens_correction(data: &[u8], output: &mut Metadata, location: &str) {
    let words: Vec<u16> = data
        .as_chunks::<2>()
        .0
        .iter()
        .map(|word| u16::from_le_bytes(*word))
        .collect();
    let points = usize::from(words[0]);
    let value = Value::Unsigned(points as u64);
    canon_tag(output, location, "LensCorrectionPoints", value, None);
    for (name, at, count) in [
        ("PeripheralIlluminationCurve", 3, points),
        ("LensCorrectionPositions", 27, points.saturating_sub(1)),
        ("LensCorrectionCurve1", 49, points),
        ("LensCorrectionCurve2", 72, points),
        ("LensCorrectionCurve3", 118, points),
    ] {
        if let Some(curve) = words.get(at..at + count) {
            let curve: Vec<_> = curve.iter().map(u16::to_string).collect();
            canon_tag(output, location, name, curve.join(" ").into(), None);
        }
    }
}

/// The preview `uuid` box: its JPEG follows the identifier, eight bytes and
/// the header of a `PRVW` box.
fn preview(
    input: &mut (impl Read + Seek),
    found: &boxes::BoxHeader,
    budget: &mut u64,
    output: &mut Metadata,
) -> Result<(), Error> {
    if found.data.end.saturating_sub(found.data.start) > *budget {
        return Ok(());
    }
    let data = blocks::bytes(input, found.data.clone(), budget)?;
    if let Some(image) = data.get(0x30..) {
        let value = Value::Bytes(image.to_vec());
        output
            .tags
            .push(Tag::new(Group::QuickTime, "PreviewImage", value));
    }
    Ok(())
}
