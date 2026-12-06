//! FLIR maker notes and FLIR FFF/AFF thermal records, which FLIR files,
//! SEQ sequences and the FLIR APP1 segments of JPEG files hold.

mod tables;

use std::sync::LazyLock;

use regex::bytes::Regex;

pub(super) use tables::read;

use super::detect::Table;
use super::{Layout, Tags};
use crate::{ByteOrder, Group, Metadata, Value};

/// The reference's ProcessFLIR over FFF or AFF data, under family 0
/// `family` (FLIR for files, APP1 in JPEG). `None` when the data is not
/// FLIR records.
pub(crate) fn fff(data: &[u8], family: &str, unknown: bool, output: &mut Metadata) -> Option<()> {
    let header = data.get(..0x40)?;
    let aff = match &header[..4] {
        b"FFF\0" => false,
        b"AFF\0" => true,
        _ => return None,
    };
    let start = output.tags.len();
    let kind = if aff { "AFF" } else { "FFF" };
    let version = |order: ByteOrder| (100..200).contains(&order.u32(&header[0x14..]));
    let Some(order) = [ByteOrder::Big, ByteOrder::Little]
        .into_iter()
        .find(|&order| version(order))
    else {
        warn(output, &format!("Unsupported FLIR {kind} version"));
        return Some(());
    };
    let (at, count) = (order.u32(&header[0x18..]), order.u32(&header[0x1c..]));
    let directory = usize::try_from(at)
        .ok()
        .zip(
            usize::try_from(count)
                .ok()
                .and_then(|n| n.checked_mul(0x20)),
        )
        .and_then(|(at, len)| data.get(at..at.checked_add(len)?));
    let Some(directory) = directory else {
        warn(output, "Truncated FLIR FFF directory");
        return Some(());
    };
    binary(Table::FLIRHeader, header, order, None, unknown, output);
    for entry in directory.as_chunks::<0x20>().0 {
        let kind = order.u16(entry);
        if kind == 0 {
            continue;
        }
        let (at, len) = (order.u32(&entry[0x0c..]), order.u32(&entry[0x10..]));
        let record = usize::try_from(at)
            .ok()
            .zip(usize::try_from(len).ok())
            .and_then(|(at, len)| data.get(at..at.checked_add(len)?));
        let Some(record) = record else {
            warn(output, "Invalid FLIR record");
            break;
        };
        if aff {
            match kind {
                1 => binary(Table::FLIRAFF1, record, order, Some(0), unknown, output),
                5 => binary(Table::FLIRAFF5, record, order, Some(0x24), unknown, output),
                _ => {}
            }
            continue;
        }
        let little = ByteOrder::Little;
        match kind {
            1 => image(record, order, IMAGES[0], output),
            5 => image(record, order, IMAGES[1], output),
            6 => image(record, order, IMAGES[2], output),
            0x0e => binary(
                Table::FLIREmbeddedImage,
                record,
                order,
                Some(0),
                unknown,
                output,
            ),
            0x20 => binary(
                Table::FLIRCameraInfo,
                record,
                order,
                Some(0),
                unknown,
                output,
            ),
            0x21 => measurements(record, order, output),
            0x22 => binary(Table::FLIRPaletteInfo, record, order, None, unknown, output),
            0x23 => text(record, false, output),
            0x24 => audio(record, output),
            0x28 => image(record, order, IMAGES[3], output),
            0x2a => binary(Table::FLIRPiP, record, little, None, unknown, output),
            0x2b => binary(Table::FLIRGPSInfo, record, little, None, unknown, output),
            0x2c => binary(Table::FLIRMeterLink, record, little, None, unknown, output),
            0x2e => text(record, true, output),
            _ => {}
        }
    }
    for tag in &mut output.tags[start..] {
        if tag.group() == Group::Flir {
            tag.family = Some(family.into());
        }
    }
    Some(())
}

/// FLIR FFF data split over JPEG APP1 segments, joined by chunk number as
/// the reference does.
#[derive(Default)]
pub(crate) struct Chunks {
    parts: Vec<Option<Vec<u8>>>,
    total: Option<usize>,
    /// `None` once the counts disagree or the data has been read.
    count: Option<usize>,
}

impl Chunks {
    /// Adds an APP1 segment that starts with `FLIR\0`; the joined data once
    /// every chunk has come.
    pub(crate) fn add(&mut self, segment: &[u8], output: &mut Metadata) -> Option<Vec<u8>> {
        let (number, total) = (usize::from(segment[6]), usize::from(segment[7]) + 1);
        match self.total {
            Some(known) if known != total => self.count = None,
            Some(_) => {}
            None => {
                self.total = Some(total);
                self.count = Some(0);
            }
        }
        let Some(count) = self.count.as_mut() else {
            warn(output, "Invalid or extraneous FLIR chunk(s)");
            return None;
        };
        if self.parts.len() <= number {
            self.parts.resize(number + 1, None);
        }
        match &mut self.parts[number] {
            Some(part) => {
                warn(output, "Duplicate FLIR chunk number(s)");
                part.extend_from_slice(&segment[8..]);
            }
            empty => *empty = Some(segment[8..].to_vec()),
        }
        *count += 1;
        if *count < total {
            return None;
        }
        self.count = None;
        Some(self.parts.drain(..).flatten().flatten().collect())
    }
}

fn toggled(order: ByteOrder) -> ByteOrder {
    match order {
        ByteOrder::Big => ByteOrder::Little,
        ByteOrder::Little => ByteOrder::Big,
    }
}

fn warn(output: &mut Metadata, message: &str) {
    output.diagnostics.push(crate::Diagnostic {
        location: None,
        offset: 0,
        message: message.into(),
    });
}

fn tags<'a>(output: &'a mut Metadata, unknown: bool) -> Tags<'a> {
    let mut out = Tags::new(output, "FLIR", "", unknown);
    out.family = Group::Flir;
    out
}

/// Reads `data` with a generated table. The reference's tables toggle the
/// byte order when the word at `toggle` reads 0x0100 or more.
fn binary(
    table: Table,
    data: &[u8],
    order: ByteOrder,
    toggle: Option<usize>,
    unknown: bool,
    output: &mut Metadata,
) {
    let order = match toggle.and_then(|at| data.get(at..at + 2)) {
        Some(word) if order.u16(word) >= 0x100 => toggled(order),
        _ => order,
    };
    let layout = Layout {
        start: 0,
        base: 0,
        order,
        file: 0,
        entry_based: false,
        block: None,
        tiff_type: "",
        software: "",
    };
    read(table, data, 0, &layout, "", &mut tags(output, unknown));
}

/// An image record: the tag prefix, the words that hold the width and
/// height, and the byte offset of the image.
type ImageRecord = (&'static str, usize, usize, usize);

const IMAGES: [ImageRecord; 4] = [
    ("RawThermalImage", 1, 2, 0x20),
    ("GainDeadMapImage", 1, 2, 0x20),
    ("CoarseMapImage", 1, 2, 0x20),
    ("PaintImage", 5, 6, 0x28),
];

/// The RawData, GainDeadData, CoarseData and PaintData tables, with the
/// reference's GetImageType.
fn image(data: &[u8], order: ByteOrder, record: ImageRecord, output: &mut Metadata) {
    let (name, width, height, at) = record;
    // the byte order word comes just before the width
    let toggle = (width - 1) * 2;
    let order = match data.get(toggle..toggle + 2) {
        Some(word) if order.u16(word) >= 0x100 => toggled(order),
        _ => order,
    };
    let word = |index: usize| data.get(index * 2..index * 2 + 2).map(|w| order.u16(w));
    let (width, height) = (word(width), word(height));
    let mut out = tags(output, false);
    if let Some(width) = width {
        out.add(&format!("{name}Width"), i64::from(width));
    }
    if let Some(height) = height {
        out.add(&format!("{name}Height"), i64::from(height));
    }
    let Some(image) = data.get(at..).filter(|_| data.len() > at) else {
        return;
    };
    let (width, height) = (width.unwrap_or(0), height.unwrap_or(0));
    let mut image = image.to_vec();
    let kind = if image.starts_with(b"\x89PNG\r\n\x1a\n") {
        "PNG"
    } else if image.starts_with(b"\xff\xd8\xff") {
        "JPG"
    } else if image.len() != usize::from(width) * usize::from(height) * 2 {
        out.warn(&format!("Unrecognized FLIR {name} data format"));
        "DAT"
    } else if order == ByteOrder::Little {
        let mut tiff = super::convert::make_tiff_header(width.into(), height.into(), 1, 16, 72);
        tiff.append(&mut image);
        image = tiff;
        "TIFF"
    } else {
        out.warn(&format!("Don't yet support big-endian TIFF {name}"));
        "DAT"
    };
    out.add(&format!("{name}Type"), kind);
    out.add(name, Value::Bytes(image));
}

/// The reference's ProcessFLIRText, for TextInfo and ParamInfo records.
fn text(data: &[u8], params: bool, output: &mut Metadata) {
    static GENERATED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"# (Generated) at (.*?)[\n\r]").expect("valid"));
    static ENTRY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#".(\d+).(label|value|param) (unicode|text) "(.*)""#).expect("valid")
    });
    let Some(text) = data.get(12..) else {
        return;
    };
    let text = &text[..text.iter().position(|&b| b == 0).unwrap_or(text.len())];
    let mut out = tags(output, false);
    if params && let Some(found) = GENERATED.captures(text) {
        let value = String::from_utf8_lossy(&found[2]).replace('-', ":");
        out.add("DateTimeGenerated", value);
    }
    for found in ENTRY.captures_iter(text) {
        let kind = String::from_utf8_lossy(&found[2]);
        let name = format!(
            "{}{}{}",
            kind[..1].to_uppercase(),
            &kind[1..],
            String::from_utf8_lossy(&found[1])
        );
        let raw = &found[4];
        let value = if &found[3] == b"unicode" && raw.contains(&b'\\') {
            unescape(raw)
        } else {
            String::from_utf8_lossy(raw).into_owned()
        };
        out.add(&name, value);
    }
}

/// The reference's UnescapeFLIR over a value: `\XXXX` is a code point and
/// a backslash before any other character keeps that character.
fn unescape(raw: &[u8]) -> String {
    let mut bytes = Vec::with_capacity(raw.len());
    let mut rest = raw;
    while let Some((&first, tail)) = rest.split_first() {
        if first != b'\\' || tail.is_empty() {
            bytes.push(first);
            rest = tail;
            continue;
        }
        let code = tail
            .get(..4)
            .filter(|hex| hex.iter().all(u8::is_ascii_hexdigit))
            .and_then(|hex| u32::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok());
        if let Some(code) = code {
            let mut buffer = [0; 4];
            let char = char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER);
            bytes.extend_from_slice(char.encode_utf8(&mut buffer).as_bytes());
            rest = &tail[4..];
        } else {
            // one character, which may be several UTF-8 bytes
            let len = std::str::from_utf8(&tail[..tail.len().min(4)])
                .map_or_else(|error| error.valid_up_to(), |text| text.len())
                .min(utf8_len(tail[0]))
                .max(1);
            bytes.extend_from_slice(&tail[..len]);
            rest = &tail[len..];
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn utf8_len(first: u8) -> usize {
    match first {
        0xf0.. => 4,
        0xe0.. => 3,
        0xc0.. => 2,
        _ => 1,
    }
}

const MEASUREMENT_TYPES: &[(i64, &str)] = &[
    (1, "Spot"),
    (2, "Area"),
    (3, "Ellipse"),
    (4, "Line"),
    (5, "Endpoint"),
    (6, "Alarm"),
    (7, "Unused"),
    (8, "Difference"),
];

/// The reference's ProcessMeasInfo: one record per measurement tool.
fn measurements(data: &[u8], order: ByteOrder, output: &mut Metadata) {
    let end = data.len();
    if end < 12 {
        return;
    }
    let order = if order.u16(data) >= 0x100 {
        toggled(order)
    } else {
        order
    };
    let word = |at: usize| order.u16(&data[at..]);
    let mut out = tags(output, false);
    let mut at = 12;
    for index in 1.. {
        if at + 2 > end {
            break;
        }
        let len = usize::from(word(at));
        if len < 0x28 || at + len > end {
            break;
        }
        let prefix = format!("Meas{index}");
        let coordinates = usize::from(word(at + 4));
        let kind = i64::from(word(at + 0x0a));
        let printed = super::label(
            MEASUREMENT_TYPES
                .iter()
                .find(|(key, _)| *key == kind)
                .map(|(_, name)| *name),
            kind,
        );
        out.add(&format!("{prefix}Type"), kind).set_print(printed);
        if at + 0x24 + coordinates > end {
            break;
        }
        let params = (0..coordinates / 2)
            .map(|n| word(at + 0x24 + n * 2).to_string())
            .collect::<Vec<_>>()
            .join(" ");
        out.add(&format!("{prefix}Params"), params);
        let mut label = String::new();
        let mut offset = 0x24 + coordinates;
        while offset + 1 < len {
            let char = word(at + offset);
            if !(0x20..=0x7f).contains(&char) {
                break;
            }
            label.push(char::from(char as u8));
            offset += 2;
        }
        out.add(&format!("{prefix}Label"), label);
        at += len;
    }
}

/// EmbeddedAudioFile: a RIFF file after a header of up to 16 bytes.
fn audio(data: &[u8], output: &mut Metadata) {
    let found = data
        .windows(4)
        .take(17)
        .position(|window| window == b"RIFF");
    let mut out = tags(output, false);
    match found {
        Some(at) => {
            out.add("EmbeddedAudioFile", Value::Bytes(data[at..].to_vec()));
        }
        None => out.warn("Unknown EmbeddedAudioFile format"),
    }
}

// conversions the generated tables call

/// PaletteFileName and PaletteName: 3 to 31 printable characters.
fn palette_name(value: &str) -> bool {
    (3..=31).contains(&value.len()) && value.bytes().all(|b| (0x20..=0x7e).contains(&b))
}

/// DateTimeOriginal: seconds, milliseconds and the zone in minutes west.
fn flir_time(value: &[u8], order: ByteOrder) -> Option<String> {
    let value = value.get(..10)?;
    let seconds = order.u32(value);
    let millis = order.u32(&value[4..]) & 0xffff;
    let zone = order.u16(&value[8..]) as i16;
    let local = f64::from(seconds) - f64::from(zone) * 60.0;
    Some(format!(
        "{}.{millis:03}{}",
        crate::number::unix_time(local),
        crate::exif::zone_string(-f64::from(zone))
    ))
}

/// EmbeddedImageType, always found (an `opt-text` port replaces the value).
fn embedded_image_type(value: &[u8]) -> Option<String> {
    Some(
        if value.starts_with(b"\x89PNG") {
            "PNG"
        } else if value.starts_with(b"\xff\xd8\xff") {
            "JPG"
        } else {
            "DAT"
        }
        .into(),
    )
}

/// `join ".", split //, $val`.
fn dotted_chars(value: &[u8]) -> String {
    let value = String::from_utf8_lossy(value);
    value
        .chars()
        .map(String::from)
        .collect::<Vec<_>>()
        .join(".")
}

/// The reference's ToDMS with a reference direction.
fn gps_dms(value: f64, positive: char, negative: char) -> String {
    let direction = if value < 0.0 { negative } else { positive };
    format!("{} {direction}", crate::exif::dms(value))
}

/// A MeterLink reading: Kelvin to Celsius unless it is a difference, and
/// kg/kg to g/kg.
fn meter_reading(value: f64, units: f64, description: f64) -> f64 {
    if units == 13.0 && description != 11.0 {
        value - 273.15
    } else if units == 36.0 {
        value * 1000.0
    } else {
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_like_the_reference() {
        assert!(palette_name("Iron") && !palette_name("ab") && !palette_name("a\x01bc"));
        // 10:00 UTC (12:00 local), 250 ms, two hours east (-120 minutes west)
        let mut time = (1_364_990_400u32 - 7200).to_le_bytes().to_vec();
        time.extend(250u32.to_le_bytes());
        time.extend((-120i16).to_le_bytes());
        assert_eq!(
            flir_time(&time, ByteOrder::Little).unwrap(),
            "2013:04:03 12:00:00.250+02:00"
        );
        assert_eq!(gps_dms(-1.5, 'N', 'S'), "1 deg 30' 0.00\" S");
        assert_eq!(dotted_chars(b"0220"), "0.2.2.0");
        assert_eq!(unescape(br"a\00e9\\b\x"), "a\u{e9}\\bx");
    }

    #[test]
    fn joins_chunks_by_number() {
        let mut chunks = Chunks::default();
        let mut output = Metadata::default();
        assert!(
            chunks
                .add(b"FLIR\0\x01\x01\x01second", &mut output)
                .is_none()
        );
        let joined = chunks.add(b"FLIR\0\x01\x00\x01first ", &mut output);
        assert_eq!(joined.as_deref(), Some(&b"first second"[..]));
        assert!(output.diagnostics.is_empty());
        // a chunk after the data was read is extraneous
        chunks.add(b"FLIR\0\x01\x00\x01again", &mut output);
        assert_eq!(
            output.diagnostics[0].message,
            "Invalid or extraneous FLIR chunk(s)"
        );
    }
}
