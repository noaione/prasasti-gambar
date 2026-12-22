//! Photoshop PSD and PSB documents: a header, colour mode data, the image
//! resources (the IRB carrying EXIF, IPTC, XMP and ICC), layers and the
//! image data, optionally followed by trailers.

use std::io::{self, Read, Seek, SeekFrom, Write};

use super::{
    blocks::{self, Family},
    jpeg::{mie, soft, trailer},
};
use crate::{
    Edit, EditOutcome, Error, Group, Metadata, ReadOptions, Tag, Value, WriteOptions, WriteReport,
    exif, icc, iptc, photoshop, xmp,
};

pub(crate) fn detect(head: &[u8]) -> bool {
    head.starts_with(b"8BPS\0\x01") || head.starts_with(b"8BPS\0\x02")
}

const MIME: &str = "application/vnd.adobe.photoshop";

/// A template is a PSD file the reference names by its extension.
pub(crate) fn template_alias(output: &mut Metadata, extension: &str) {
    if extension.eq_ignore_ascii_case("psdt")
        && output.tags.first().is_some_and(|tag| {
            tag.group == Group::File
                && tag.name() == "FileType"
                && tag.value() == &Value::from("PSD")
        })
    {
        output.tags[0] = Tag::new(Group::File, "FileType", "PSDT".into());
        output.tags[1] = Tag::new(Group::File, "FileTypeExtension", "PSDT".into());
        output.tags[1].display = Some("psdt".into());
    }
}
const EXIF_RESOURCE: u16 = 0x0422;
const ICC_RESOURCE: u16 = 0x040f;

struct Layout {
    header: [u8; 30],
    psb: bool,
    /// The colour mode data, copied verbatim.
    color: std::ops::Range<u64>,
    irb: Vec<u8>,
    /// The layer and mask section that follows the resources.
    rest: u64,
    len: u64,
}

fn be32(bytes: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(bytes[at..at + 4].try_into().expect("4 bytes"))
}

fn be16(bytes: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([bytes[at], bytes[at + 1]])
}

fn layout(input: &mut (impl Read + Seek), budget: &mut u64) -> Result<Layout, Error> {
    let len = input.seek(SeekFrom::End(0))?;
    input.rewind()?;
    let mut header = [0; 30];
    input.read_exact(&mut header)?;
    if !detect(&header) {
        return Err(Error::UnsupportedFormat);
    }
    let color_end = 30 + u64::from(be32(&header, 26));
    let truncated = || Error::InvalidContainer("truncated Photoshop document");
    if color_end + 4 > len {
        return Err(truncated());
    }
    input.seek(SeekFrom::Start(color_end))?;
    let mut size = [0; 4];
    input.read_exact(&mut size)?;
    let irb_end = color_end + 4 + u64::from(u32::from_be_bytes(size));
    if irb_end > len {
        return Err(truncated());
    }
    let irb = blocks::bytes(input, color_end + 4..irb_end, budget)?;
    Ok(Layout {
        psb: header[5] == 2,
        header,
        color: 30..color_end,
        irb,
        rest: irb_end,
        len,
    })
}

fn tag(output: &mut Metadata, name: &str, value: Value, display: Option<String>) {
    let mut tag = Tag::new(Group::Photoshop, name, value);
    tag.display = display;
    output.tags.push(tag);
}

pub(crate) fn read(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
) -> Result<Metadata, Error> {
    let mut budget = options.max_metadata_bytes;
    let layout = layout(input, &mut budget)?;
    let kind = if layout.psb { "PSB" } else { "PSD" };
    let mut output = blocks::file(kind, kind, MIME);
    let header = &layout.header;
    tag(
        &mut output,
        "NumChannels",
        Value::Unsigned(be16(header, 12).into()),
        None,
    );
    tag(&mut output, "ImageHeight", be32(header, 14).into(), None);
    tag(&mut output, "ImageWidth", be32(header, 18).into(), None);
    tag(
        &mut output,
        "BitDepth",
        Value::Unsigned(be16(header, 22).into()),
        None,
    );
    let mode = be16(header, 24);
    let label = match mode {
        0 => Some("Bitmap"),
        1 => Some("Grayscale"),
        2 => Some("Indexed"),
        3 => Some("RGB"),
        4 => Some("CMYK"),
        7 => Some("Multichannel"),
        8 => Some("Duotone"),
        9 => Some("Lab"),
        _ => None,
    };
    tag(
        &mut output,
        "ColorMode",
        Value::Unsigned(mode.into()),
        Some(label.map_or_else(|| format!("Unknown ({mode})"), str::to_owned)),
    );
    let messages = photoshop::extract(&layout.irb, true, &mut output, options);
    push_warnings(&mut output, layout.rest, messages);
    input.seek(SeekFrom::Start(layout.rest))?;
    let mut trailer_from = None;
    if let Some(end) = layers(input, &layout, &mut output, options)? {
        input.seek(SeekFrom::Start(end))?;
        let mut word = [0; 2];
        if input.read_exact(&mut word).is_ok() {
            let compression = u16::from_be_bytes(word);
            let label = match compression {
                0 => "Uncompressed".to_owned(),
                1 => "RLE".to_owned(),
                2 => "ZIP without prediction".to_owned(),
                3 => "ZIP with prediction".to_owned(),
                other => format!("Unknown ({other})"),
            };
            tag(
                &mut output,
                "Compression",
                Value::Unsigned(compression.into()),
                Some(label),
            );
            trailer_from = Some(end + 2);
        }
    }
    let trailers = trailer::scan(input, trailer_from.unwrap_or(layout.len), layout.len, false)?;
    let mut iptc_count = 0;
    let messages = trailer::extract(
        input,
        &trailers,
        &mut output,
        &mut iptc_count,
        &mut budget,
        options,
    )?;
    push_warnings(&mut output, 0, messages);
    exif::composites(&mut output);
    Ok(output)
}

fn push_warnings(output: &mut Metadata, offset: u64, messages: Vec<String>) {
    output
        .diagnostics
        .extend(messages.into_iter().map(|message| crate::Diagnostic {
            location: None,
            offset,
            message,
        }));
}

/// A list tag with one item per layer or note, printed item by item.
struct LayerList {
    name: &'static str,
    raw: Vec<Value>,
    printed: Vec<Value>,
}

impl LayerList {
    fn new(name: &'static str) -> Self {
        Self {
            name,
            raw: Vec::new(),
            printed: Vec::new(),
        }
    }

    fn push(&mut self, raw: Value, printed: Option<String>) {
        self.printed
            .push(printed.map_or_else(|| raw.clone(), Value::Text));
        self.raw.push(raw);
    }

    fn emit(self, output: &mut Metadata) {
        if self.raw.is_empty() {
            return;
        }
        let mut tag = Tag::new(Group::Photoshop, self.name, Value::List(self.raw));
        tag.display = Some(
            self.printed
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", "),
        );
        tag.printed = Some(Value::List(self.printed));
        tag.list = true;
        output.tags.push(tag);
    }
}

const BLEND_MODES: &[(&[u8; 4], &str)] = &[
    (b"pass", "Pass Through"),
    (b"norm", "Normal"),
    (b"diss", "Dissolve"),
    (b"dark", "Darken"),
    (b"mul ", "Multiply"),
    (b"idiv", "Color Burn"),
    (b"lbrn", "Linear Burn"),
    (b"dkCl", "Darker Color"),
    (b"lite", "Lighten"),
    (b"scrn", "Screen"),
    (b"div ", "Color Dodge"),
    (b"lddg", "Linear Dodge"),
    (b"lgCl", "Lighter Color"),
    (b"over", "Overlay"),
    (b"sLit", "Soft Light"),
    (b"hLit", "Hard Light"),
    (b"vLit", "Vivid Light"),
    (b"lLit", "Linear Light"),
    (b"pLit", "Pin Light"),
    (b"hMix", "Hard Mix"),
    (b"diff", "Difference"),
    (b"smud", "Exclusion"),
    (b"fsub", "Subtract"),
    (b"fdiv", "Divide"),
    (b"hue ", "Hue"),
    (b"sat ", "Saturation"),
    (b"colr", "Color"),
    (b"lum ", "Luminosity"),
];

const COLORS: [&str; 8] = [
    "None", "Red", "Orange", "Yellow", "Green", "Blue", "Violet", "Gray",
];
const SECTIONS: [&str; 4] = ["Layer", "Folder (open)", "Folder (closed)", "Divider"];

/// The additional layer information the reference decodes, in the order
/// its tag table sorts them.
const EXTRA: [&[u8; 4]; 5] = [b"lclr", b"lsct", b"luni", b"lyid", b"shmd"];

fn latin(bytes: &[u8]) -> String {
    // shortcut: decodes Latin-1, the reference's default Windows Latin
    // differs in 0x80-0x9f; upgrade when a layer name uses those
    bytes.iter().copied().map(char::from).collect()
}

/// Whether a tagged block has an 8-byte size: its `8B64` signature says so,
/// and some keys always do in a PSB file.
fn wide_block(psb: bool, signature: &[u8], key: &[u8; 4]) -> bool {
    signature == b"8B64"
        || psb
            && matches!(
                key,
                b"LMsk"
                    | b"Lr16"
                    | b"Lr32"
                    | b"Layr"
                    | b"Mt16"
                    | b"Mt32"
                    | b"Mtrn"
                    | b"Alph"
                    | b"FMsk"
                    | b"lnk2"
                    | b"FEid"
                    | b"FXid"
                    | b"PxSD"
            )
}

/// Looks for the `Anno` block of Photoshop's notes among the global tagged
/// blocks, which follow the global layer mask at `at`.
fn notes(
    input: &mut (impl Read + Seek),
    at: u64,
    end: u64,
    psb: bool,
    output: &mut Metadata,
) -> Result<(), Error> {
    input.seek(SeekFrom::Start(at))?;
    let mut mask = [0; 4];
    if input.read_exact(&mut mask).is_err() {
        return Ok(());
    }
    let mut pos = at + 4 + u64::from(u32::from_be_bytes(mask));
    while pos.saturating_add(12) <= end {
        input.seek(SeekFrom::Start(pos))?;
        let mut head = [0; 8];
        if input.read_exact(&mut head).is_err() {
            push_warnings(output, pos, vec!["Error reading resource".into()]);
            break;
        }
        let little = matches!(&head[..4], b"MIB8" | b"46B8");
        if little {
            head[..4].reverse();
            head[4..].reverse();
        }
        if !matches!(&head[..4], b"8BIM" | b"8B64") {
            push_warnings(output, pos, vec!["Bad resource type".into()]);
            break;
        }
        let key: [u8; 4] = head[4..].try_into().expect("4 bytes");
        let width = if wide_block(psb, &head[..4], &key) {
            8
        } else {
            4
        };
        let mut word = [0; 8];
        if input.read_exact(&mut word[..width]).is_err() {
            push_warnings(output, pos, vec!["Truncated PSB resource".into()]);
            break;
        }
        if little {
            word[..width].reverse();
        }
        let size = word[..width]
            .iter()
            .fold(0u64, |size, byte| size << 8 | u64::from(*byte));
        pos += 8 + width as u64;
        if &key == b"Anno" {
            if size < 0x100_0000 {
                let mut data = Vec::new();
                input.by_ref().take(size).read_to_end(&mut data)?;
                // shortcut: the notes of a little-endian file are skipped
                if data.len() as u64 == size {
                    annotations(&data, output);
                }
            }
            break;
        }
        pos = pos.saturating_add(size.saturating_add(3) & !3);
    }
    Ok(())
}

/// The reference's `ProcessAnnotations`.
fn annotations(data: &[u8], output: &mut Metadata) {
    if data.len() < 8 || be16(data, 0) != 2 || be16(data, 2) != 1 {
        return;
    }
    let count = be32(data, 4);
    tag(output, "NoteCount", Value::Unsigned(count.into()), None);
    let mut lists = [
        "NoteTypes",
        "NoteAuthors",
        "NoteDates",
        "NoteRectangles",
        "NoteTexts",
    ]
    .map(LayerList::new);
    let mut rest = &data[8..];
    for _ in 0..count {
        if rest.len() < 54 {
            break;
        }
        let size = be32(rest, 0) as usize;
        if size < 54 || size > rest.len() {
            break;
        }
        let (note, next) = rest.split_at(size);
        rest = next;
        let kind = match &note[4..8] {
            b"txtA" => "Text".to_owned(),
            b"sndA" => "Sound".to_owned(),
            other => latin(other),
        };
        // the author, the name and the date, each padded to an even length
        let mut at = 54;
        let strings = [(); 3].map(|()| {
            let len = usize::from(note.get(at).copied().unwrap_or_default());
            let text = note.get(at + 1..at + 1 + len).unwrap_or_default();
            at += len + 1 + usize::from(len % 2 == 0);
            text
        });
        let rectangle = [12, 16, 20, 24]
            .map(|at| be32(note, at).cast_signed().to_string())
            .join(" ");
        let mut text = String::new();
        if at + 12 <= note.len() && &note[at + 4..at + 8] == b"txtC" {
            let len = (be32(note, at + 8) as usize).min(note.len() - at - 12);
            let bytes = &note[at + 12..at + 12 + len];
            text = match bytes.strip_prefix(b"\xfe\xff") {
                Some(wide) => char::decode_utf16(
                    wide.as_chunks::<2>()
                        .0
                        .iter()
                        .map(|pair| u16::from_be_bytes(*pair)),
                )
                .map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect(),
                None => latin(bytes),
            }
            .replace('\r', "\n");
        }
        let values = [
            kind,
            latin(strings[0]),
            note_date(&latin(strings[2])),
            rectangle,
            text,
        ];
        for (list, value) in lists.iter_mut().zip(values) {
            list.push(Value::Text(value), None);
        }
    }
    for list in lists {
        list.emit(output);
    }
}

/// A note's PDF-format date, `D:YYYYMMDDHHmmSS+HH'mm'`, as EXIF writes it.
fn note_date(text: &str) -> String {
    let Some((digits, zone)) = text
        .strip_prefix("D:")
        .and_then(|rest| rest.split_at_checked(14))
        .filter(|(digits, _)| digits.bytes().all(|byte| byte.is_ascii_digit()))
    else {
        return text.to_owned();
    };
    let mut date = format!(
        "{}:{}:{} {}:{}:{}",
        &digits[..4],
        &digits[4..6],
        &digits[6..8],
        &digits[8..10],
        &digits[10..12],
        &digits[12..],
    );
    if zone.starts_with('Z') {
        date.push('Z');
    } else if let [sign @ (b'+' | b'-'), a, b, b'\'', c, d, b'\'', ..] = zone.as_bytes()
        && [a, b, c, d].iter().all(|digit| digit.is_ascii_digit())
    {
        date.extend([*sign, *a, *b, b':', *c, *d].map(char::from));
    }
    date
}

/// The layer and mask section: the layer tags, then the offset of the
/// image data, as the reference's `ProcessLayersAndMask`.
fn layers(
    input: &mut (impl Read + Seek),
    layout: &Layout,
    output: &mut Metadata,
    options: &ReadOptions,
) -> Result<Option<u64>, Error> {
    let size = if layout.psb { 8 } else { 4 };
    let start = layout.rest;
    let word = |bytes: &[u8]| {
        if layout.psb {
            u64::from_be_bytes(bytes[..8].try_into().expect("8 bytes"))
        } else {
            u64::from(be32(bytes, 0))
        }
    };
    let mut head = vec![0; size * 2 + 2];
    if input.read_exact(&mut head).is_err() {
        return Ok(None);
    }
    let total = word(&head);
    if total == 0 {
        return Ok(Some(start + size as u64));
    }
    let end = start + size as u64 + total;
    let mut info_len = word(&head[size..]);
    // the global layer mask and tagged blocks follow the layer info
    let global = (start + size as u64 * 2).saturating_add(info_len);
    let count = i16::from_be_bytes([head[size * 2], head[size * 2 + 1]]);
    // the count sits in the 16-bit layer block when the main block is empty
    let mut at = start + size as u64 * 2;
    if info_len == 0 && count == 0 {
        let mut probe = [0; 10];
        if input.read_exact(&mut probe).is_err() {
            return Ok(None);
        }
        if &probe[2..10] == b"8BIMLr16" {
            let mut next = vec![0; size + 2];
            input.read_exact(&mut next)?;
            info_len = word(&next);
            at = input.stream_position()? - 2;
        } else if &probe[2..10] == b"8BIMMt16" {
            let mut skip = vec![0; size];
            input.read_exact(&mut skip)?;
            let mut sig = [0; 8];
            input.read_exact(&mut sig)?;
            if &sig == b"8BIMLr16" {
                let mut next = vec![0; size + 2];
                input.read_exact(&mut next)?;
                info_len = word(&next);
                at = input.stream_position()? - 2;
            }
        }
    }
    input.seek(SeekFrom::Start(at))?;
    let mut data = Vec::new();
    input
        .by_ref()
        .take(info_len.saturating_add(2).min(end.saturating_sub(at)))
        .read_to_end(&mut data)?;
    layer_records(&data, layout.psb, output, options);
    notes(input, global, end, layout.psb, output)?;
    Ok(Some(end))
}

/// `ProcessLayers` over the layer records, starting with the layer count.
fn layer_records(data: &[u8], psb: bool, output: &mut Metadata, options: &ReadOptions) {
    let Some(count) = data.get(..2) else {
        return;
    };
    let count = i16::from_be_bytes([count[0], count[1]]).unsigned_abs();
    tag(output, "LayerCount", Value::Unsigned(count.into()), None);
    let size = if psb { 8 } else { 4 };
    let mut rectangles = LayerList::new("LayerRectangles");
    let mut blends = LayerList::new("LayerBlendModes");
    let mut opacities = LayerList::new("LayerOpacities");
    let mut visible = LayerList::new("LayerVisible");
    let mut names = LayerList::new("LayerNames");
    let mut extra: Vec<(usize, LayerList)> = Vec::new();
    let mut pos = 2;
    let len = data.len();
    'layers: for layer in 0..usize::from(count) {
        if pos + 18 > len {
            break;
        }
        let record = &data[pos..pos + 18];
        let rect: Vec<String> = (0..4).map(|i| be32(record, i * 4).to_string()).collect();
        rectangles.push(Value::Text(rect.join(" ")), None);
        let channels = usize::from(be16(record, 16));
        pos += 18 + (2 + size) * channels;
        if pos + 20 > len {
            break;
        }
        let record = &data[pos..pos + 20];
        if &record[..4] != b"8BIM" && &record[..4] != b"MIB8" {
            break;
        }
        let mode: [u8; 4] = record[4..8].try_into().expect("4 bytes");
        let label = BLEND_MODES
            .iter()
            .find_map(|(key, label)| (**key == mode).then_some(*label));
        let mode = latin(&mode);
        blends.push(
            Value::Text(mode.clone()),
            Some(label.map_or_else(|| format!("Unknown ({mode})"), str::to_owned)),
        );
        let opacity = 100.0 * f64::from(record[8]) / 255.0;
        opacities.push(
            Value::Float(opacity),
            Some(format!("{}%", opacity.trunc() as i64)),
        );
        let hidden = record[10] & 2;
        visible.push(
            Value::Unsigned(hidden.into()),
            Some(if hidden == 0 { "Yes" } else { "No" }.into()),
        );
        let next = pos + 16 + be32(record, 12) as usize;
        pos += 20 + be32(record, 16) as usize;
        if pos + 4 > len {
            break;
        }
        pos += 4 + be32(data, pos) as usize;
        if pos + 1 > len {
            break;
        }
        let name_len = usize::from(data[pos]);
        if pos + 1 + name_len > len {
            break;
        }
        names.push(Value::Text(latin(&data[pos + 1..pos + 1 + name_len])), None);
        pos += (name_len + 4) & !3;
        while pos + 12 <= next {
            let block = &data[pos..pos + 12];
            if &block[..4] != b"8BIM" && &block[..4] != b"8B64" {
                break;
            }
            let key: [u8; 4] = block[4..8].try_into().expect("4 bytes");
            let wide = wide_block(psb, &block[..4], &key);
            let mut n = if wide {
                if pos + 16 > next {
                    break;
                }
                let n = u64::from_be_bytes(data[pos + 8..pos + 16].try_into().expect("8"));
                pos += 4;
                n as usize
            } else {
                be32(block, 8) as usize
            };
            pos += 12;
            if pos + n > next {
                break 'layers;
            }
            if let Some(slot) = EXTRA.iter().position(|known| **known == key) {
                let list = match extra.iter().position(|(index, _)| *index == slot) {
                    Some(found) => &mut extra[found].1,
                    None => {
                        extra.push((slot, LayerList::new(EXTRA_NAMES[slot])));
                        &mut extra.last_mut().expect("pushed").1
                    }
                };
                while list.raw.len() < layer {
                    pad(list);
                }
                extra_value(list, &key, &data[pos..pos + n]);
            }
            n += (4 - (n & 3)) & 3;
            pos += n;
        }
        pos = next;
    }
    for (_, list) in &mut extra {
        while list.raw.len() < usize::from(count) {
            pad(list);
        }
    }
    for list in [rectangles, blends, opacities, visible, names] {
        list.emit(output);
    }
    for (slot, list) in extra {
        // LayerIDs is an unknown tag in the reference
        if EXTRA[slot] != b"lyid" || options.unknown_tags {
            list.emit(output);
        }
    }
}

const EXTRA_NAMES: [&str; 5] = [
    "LayerColors",
    "LayerSections",
    "LayerUnicodeNames",
    "LayerIDs",
    "LayerModifyDates",
];

fn pad(list: &mut LayerList) {
    if list.name == "LayerSections" {
        list.push(Value::Unsigned(0), Some(SECTIONS[0].into()));
    } else {
        list.push(Value::Text(String::new()), None);
    }
}

fn extra_value(list: &mut LayerList, key: &[u8; 4], data: &[u8]) {
    match key {
        b"lclr" if data.len() >= 2 => {
            let value = be16(data, 0);
            let label = COLORS
                .get(usize::from(value))
                .map_or_else(|| format!("Unknown ({value})"), |label| (*label).to_owned());
            list.push(Value::Unsigned(value.into()), Some(label));
        }
        b"lsct" if data.len() >= 4 => {
            let value = be32(data, 0);
            let label = SECTIONS
                .get(value as usize)
                .map_or_else(|| format!("Unknown ({value})"), |label| (*label).to_owned());
            list.push(Value::Unsigned(value.into()), Some(label));
        }
        b"lyid" if data.len() >= 4 => list.push(be32(data, 0).into(), None),
        b"luni" => {
            let text = if data.len() < 4 {
                String::new()
            } else {
                let units = (be32(data, 0) as usize).saturating_mul(2);
                let bytes = &data[4..data.len().min(4usize.saturating_add(units))];
                let units: Vec<u16> = bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|pair| u16::from_be_bytes(*pair))
                    .collect();
                String::from_utf16_lossy(&units)
            };
            list.push(Value::Text(text), None);
        }
        b"shmd" => {
            let time = data
                .windows(21)
                .find(|window| {
                    &window[..9] == b"layerTime" && matches!(&window[9..13], b"doub" | b"buod")
                })
                .map(|window| f64::from_be_bytes(window[13..21].try_into().expect("8 bytes")));
            match time {
                Some(time) => {
                    let date = format!("{}+00:00", crate::number::unix_time(time));
                    list.push(Value::Text(date), None);
                }
                None => list.push(Value::Text(String::new()), None),
            }
        }
        // a short value is stored as the reference's empty item
        _ => pad(list),
    }
}

fn copy(
    input: &mut (impl Read + Seek),
    output: &mut impl Write,
    start: u64,
    size: u64,
) -> Result<(), Error> {
    input.seek(SeekFrom::Start(start))?;
    if io::copy(&mut input.take(size), output)? != size {
        return Err(Error::InvalidContainer("truncated Photoshop document"));
    }
    Ok(())
}

fn is_clear_trailer(edit: &Edit) -> bool {
    matches!(edit, Edit::Remove(selector)
        if selector.group == Some(Group::Trailer) && selector.name.eq_ignore_ascii_case("All"))
}

/// The edits that stay in the trailers or the Photoshop digest, away from
/// the metadata families.
fn trailer_only(edit: &Edit) -> bool {
    is_clear_trailer(edit)
        || edit.selector().is_some_and(|selector| {
            selector.group == Some(Group::Mie)
                || (selector.group.is_some() && soft::takes(edit))
                || photoshop::writes_resource(selector)
                || (selector.group.is_none()
                    && !exif::writes(selector)
                    && !iptc::writes(selector)
                    && !icc::writes(selector)
                    && !xmp::writes(selector)
                    && (mie::writes(selector) || soft::writes(selector)))
        })
}

/// Edits a Photoshop IRB like the reference: the `families` stored in
/// resources, then the writable Photoshop tags. Returns the new resources
/// (unchanged ones copied) and the outcome of each edit.
pub(in crate::formats) fn edit_irb(
    irb: &[u8],
    edits: &[Edit],
    secondary: &[bool],
    families: &[Family],
    options: &WriteOptions,
) -> Result<(Vec<u8>, WriteReport), Error> {
    let (resources, warning) = photoshop::resources(irb);
    if warning.is_some() {
        return Err(Error::UnsafeRewrite("bad Photoshop IRB resource"));
    }
    let resource = |id: u16| {
        resources
            .iter()
            .find(|item| item.kind == b"8BIM" && item.id == id)
            .map(|item| item.data.to_vec())
    };
    let family_id = |family: Family| match family {
        Family::Iptc => photoshop::IPTC_RESOURCE,
        Family::Icc => ICC_RESOURCE,
        Family::Exif => EXIF_RESOURCE,
        Family::Xmp => photoshop::XMP_RESOURCE,
        Family::Irb => unreachable!("not a PSD family"),
    };

    // the metadata families, routed as the reference's default write groups;
    // the writable Photoshop tags are applied to the resources afterwards
    let routed: Vec<usize> = (0..edits.len())
        .filter(|&index| {
            !edits[index]
                .selector()
                .is_some_and(photoshop::writes_resource)
        })
        .collect();
    let main_edits: Vec<Edit> = routed.iter().map(|&index| edits[index].clone()).collect();
    let main_secondary: Vec<bool> = routed
        .iter()
        .map(|&index| secondary.get(index).copied().unwrap_or(false))
        .collect();
    let (changes, main_report) = blocks::rewrite_secondary(
        &main_edits,
        &main_secondary,
        families,
        options,
        false,
        xmp::Carrier::Embedded,
        |family| Ok(resource(family_id(family))),
    )?;
    let mut report = WriteReport {
        outcomes: vec![EditOutcome::Absent; edits.len()],
        warnings: main_report.warnings,
    };
    for (index, outcome) in routed.iter().zip(main_report.outcomes) {
        report.outcomes[*index] = outcome;
    }
    let mut replaced: Vec<(u16, Vec<u8>)> = changes
        .into_iter()
        .map(|(family, bytes)| (family_id(family), bytes))
        .collect();
    // the reference also writes the EXIF again when IPTC or XMP is edited
    let edits_iptc_or_xmp = main_edits.iter().any(|edit| {
        !edit.is_clear_all()
            && edit
                .selector()
                .is_some_and(|selector| iptc::writes(selector) || xmp::writes(selector))
    });
    if edits_iptc_or_xmp
        && report.outcomes.contains(&EditOutcome::Applied)
        && !replaced.iter().any(|(id, _)| *id == EXIF_RESOURCE)
        && let Some(existing) = resource(EXIF_RESOURCE)
        && let Ok(bytes) = exif::reserialize(&existing)
    {
        replaced.push((EXIF_RESOURCE, bytes));
    }
    let mut out = Vec::with_capacity(irb.len());
    let mut added: Vec<(u16, Vec<u8>)> = Vec::new();
    for item in &resources {
        let data = if item.kind == b"8BIM"
            && let Some(at) = replaced.iter().position(|(id, _)| *id == item.id)
        {
            let (_, bytes) = replaced.remove(at);
            if bytes.is_empty() {
                continue;
            }
            bytes
        } else {
            item.data.to_vec()
        };
        photoshop::push_resource(&mut out, item.kind, item.id, item.name, &data)?;
    }
    added.extend(replaced.into_iter().filter(|(_, bytes)| !bytes.is_empty()));
    added.sort_by_key(|(id, _)| *id);
    for (id, data) in &added {
        photoshop::push_resource(&mut out, b"8BIM", *id, &[0, 0], data)?;
    }
    let before_iptc = resource(photoshop::IPTC_RESOURCE);
    let resource_edits: Vec<usize> = (0..edits.len())
        .filter(|&index| {
            edits[index].selector().is_some_and(|selector| {
                photoshop::writes_resource(selector) || photoshop::shadows_resource(selector)
            }) && !matches!(edits[index], Edit::AddItems(..) | Edit::RemoveItems(..))
        })
        .collect();
    if !resource_edits.is_empty() {
        let pairs: Vec<_> = resource_edits
            .iter()
            .map(|&index| match &edits[index] {
                Edit::Set(selector, value) => (selector, Some(value)),
                Edit::Remove(selector) => (selector, None),
                _ => unreachable!("filtered above"),
            })
            .collect();
        let after = photoshop::first_iptc_block(&out)?.map(<[u8]>::to_vec);
        let (edited, applied) =
            photoshop::apply_resources(&out, &pairs, before_iptc.as_deref(), after.as_deref())?;
        if let Some(edited) = edited {
            out = edited;
        }
        for (index, applied) in resource_edits.iter().zip(applied) {
            if applied {
                report.outcomes[*index] = EditOutcome::Applied;
            }
        }
    }
    Ok((out, report))
}

pub(crate) fn rewrite(
    input: &mut (impl Read + Seek),
    output: &mut impl Write,
    edits: &[Edit],
    options: &WriteOptions,
) -> Result<WriteReport, Error> {
    let mut budget = ReadOptions::default().max_metadata_bytes;
    let layout = layout(input, &mut budget)?;
    let main: Vec<usize> = (0..edits.len())
        .filter(|&index| {
            !trailer_only(&edits[index])
                || edits[index]
                    .selector()
                    .is_some_and(photoshop::writes_resource)
        })
        .collect();
    let main_edits: Vec<Edit> = main.iter().map(|&index| edits[index].clone()).collect();
    let (irb, main_report) = edit_irb(
        &layout.irb,
        &main_edits,
        &[],
        &[Family::Exif, Family::Iptc, Family::Icc, Family::Xmp],
        options,
    )?;
    let (resources, _) = photoshop::resources(&layout.irb);
    let resource = |id: u16| {
        resources
            .iter()
            .find(|item| item.kind == b"8BIM" && item.id == id)
            .map(|item| item.data.to_vec())
    };
    let mut report = WriteReport {
        outcomes: vec![EditOutcome::Absent; edits.len()],
        warnings: main_report.warnings,
    };
    for (index, outcome) in main.iter().zip(main_report.outcomes) {
        report.outcomes[*index] = outcome;
    }

    // trailers after the image data, edited as JPEG and TIFF trailers are
    let clear_all = edits
        .iter()
        .position(|edit| edit.is_clear_all() && !edit.keeps_block(crate::KeepBlock::Trailer));
    let clear_trailer = clear_all.is_some() || edits.iter().any(is_clear_trailer);
    input.seek(SeekFrom::Start(layout.rest))?;
    let mut scratch = Metadata::default();
    let image = layers(input, &layout, &mut scratch, &ReadOptions::default())?
        .map(|end| end + 2)
        .filter(|end| *end <= layout.len);
    let found = match image {
        Some(end) => trailer::for_writing(trailer::scan(input, end, layout.len, false)?),
        None => (Vec::new(), false),
    };
    let (trailers, blocked_oneplus) = found;
    let first = trailers.last().map_or(layout.len, |found| found.start);
    if clear_trailer && !trailers.is_empty() {
        if let Some(pos) = clear_all {
            report.outcomes[pos] = EditOutcome::Applied;
        }
        for (index, edit) in edits.iter().enumerate() {
            if is_clear_trailer(edit) {
                report.outcomes[index] = EditOutcome::Applied;
            }
        }
    }
    let takes_mie: Vec<usize> = (0..edits.len())
        .filter(|&index| mie::takes(&edits[index]))
        .collect();
    let secondary = |edit: &Edit, extra: bool| {
        edit.selector().is_some_and(|selector| {
            selector.group.is_none()
                && (exif::writes(selector)
                    || iptc::writes(selector)
                    || photoshop::writes_resource(selector)
                    || icc::writes(selector)
                    || xmp::writes(selector)
                    || (extra && mie::writes(selector)))
        })
    };
    let mie_edits: Vec<&Edit> = takes_mie.iter().map(|&index| &edits[index]).collect();
    let mie_secondary: Vec<bool> = mie_edits
        .iter()
        .map(|edit| secondary(edit, false))
        .collect();
    let mie_plan = mie::plan(&mie_edits, &mie_secondary)?;
    let takes_soft: Vec<usize> = (0..edits.len())
        .filter(|&index| soft::takes(&edits[index]))
        .collect();
    let soft_edits: Vec<&Edit> = takes_soft.iter().map(|&index| &edits[index]).collect();
    let soft_secondary: Vec<bool> = soft_edits
        .iter()
        .map(|edit| secondary(edit, true))
        .collect();
    let soft_plan = soft::plan(&soft_edits, &soft_secondary)?;
    let iptc_indices: Vec<usize> = (0..edits.len())
        .filter(|&index| {
            edits[index]
                .selector()
                .is_some_and(|selector| iptc::writes(selector) && !exif::writes(selector))
        })
        .collect();
    let iptc_edits: Vec<&Edit> = iptc_indices.iter().map(|&index| &edits[index]).collect();
    let exif_edits: Vec<Edit> = edits
        .iter()
        .filter(|edit| edit.selector().is_some_and(exif::writes))
        .cloned()
        .collect();
    let xmp_edits: Vec<&Edit> = edits
        .iter()
        .filter(|edit| {
            edit.selector().is_some_and(|selector| {
                xmp::writes(selector) && !exif::writes(selector) && !iptc::writes(selector)
            })
        })
        .collect();
    let xmp_edit_only = vec![false; xmp_edits.len()];
    let toolkit = xmp::toolkit(options);
    let icc_pairs: Vec<_> = edits
        .iter()
        .filter_map(|edit| match edit {
            Edit::Set(selector, value) if icc::writes(selector) => Some((selector, Some(value))),
            Edit::Remove(selector) if icc::writes(selector) => Some((selector, None)),
            _ => None,
        })
        .collect();
    let (icc_meta, _) = icc::apply(resource(ICC_RESOURCE).is_some(), icc_pairs)?;
    let trailer_edits = trailer::TrailerEdits {
        iptc: &iptc_edits,
        offset_minutes: options.iptc_time_offset_minutes,
        meta: Some(mie::MetaEdits {
            icc: icc_meta,
            exif: &exif_edits,
            options,
            density: None,
            xmp: &xmp_edits,
            xmp_edit_only: &xmp_edit_only,
            toolkit: &toolkit,
            trailing: Some("PSD"),
        }),
        mie: &mie_plan,
        soft: &soft_plan,
    };
    let irb_len = u32::try_from(irb.len()).map_err(|_| Error::LimitExceeded("IRB size"))?;
    let mut offset =
        layout.rest - layout.irb.len() as u64 + irb.len() as u64 + (first - layout.rest);
    let mut replacements = Vec::new();
    let mut trailer_applied = vec![false; iptc_edits.len()];
    if !clear_trailer {
        for found in trailers.iter().rev() {
            let change = if found.needs_rewrite(&trailer_edits) {
                let data = blocks::bytes(input, found.start..found.end, &mut budget)?;
                Some(found.rebuild(
                    &data,
                    offset,
                    &trailer_edits,
                    &mut trailer_applied,
                    &mut report.warnings,
                )?)
            } else {
                None
            };
            offset += change
                .as_ref()
                .map_or(found.end - found.start, |bytes| bytes.len() as u64);
            replacements.push((found.start..found.end, change));
        }
    }
    for (index, applied) in iptc_indices.iter().zip(trailer_applied) {
        if applied {
            report.outcomes[*index] = EditOutcome::Applied;
        }
    }
    for (index, applied) in takes_mie
        .iter()
        .zip(mie_plan.applied())
        .chain(takes_soft.iter().zip(soft_plan.applied()))
    {
        if applied {
            report.outcomes[*index] = EditOutcome::Applied;
        }
    }
    if !report.changed() {
        copy(input, output, 0, layout.len)?;
        return Ok(report);
    }
    if blocked_oneplus {
        return Err(Error::UnsafeRewrite("Error rewriting OnePlus trailer"));
    }
    output.write_all(&layout.header)?;
    copy(
        input,
        output,
        layout.color.start,
        layout.color.end - layout.color.start,
    )?;
    output.write_all(&irb_len.to_be_bytes())?;
    output.write_all(&irb)?;
    copy(input, output, layout.rest, first - layout.rest)?;
    if !clear_trailer {
        for (range, change) in replacements {
            match change {
                Some(bytes) => output.write_all(&bytes)?,
                None => copy(input, output, range.start, range.end - range.start)?,
            }
        }
    }
    Ok(report)
}
