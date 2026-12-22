use super::field::text;
use crate::{ByteOrder, Group, Metadata, Tag, TagId, TagSelector, Value, number};
use std::fmt::Write;

/// Converts a tag in place. Returns a warning the reference gives while
/// converting it.
pub(super) fn convert(tag: &mut Tag, order: ByteOrder) -> Option<String> {
    let TagId::Tiff(id) = tag.id else {
        return None;
    };
    let mut warning = None;
    // SubIFDs hold image tags with IFD0's conversions
    let group = match tag.group {
        Group::SubIfd => Group::Ifd0,
        group => group,
    };
    match (group, id) {
        // the reference shows the palette as binary data
        (Group::Ifd0, 0x0140) => {
            if let Some(stored) = &tag.stored {
                tag.raw = Value::Bytes(stored.clone());
            }
        }
        (Group::Ifd0 | Group::Ifd1, 0xbc01) => {
            if let Some([a, b, c, d, e, f, g, h, i, j, k, l, m, n, o, p]) = tag.stored.as_deref() {
                let guid = format!(
                    "{d:02X}{c:02X}{b:02X}{a:02X}-{f:02X}{e:02X}-{h:02X}{g:02X}-{i:02X}{j:02X}-{k:02X}{l:02X}{m:02X}{n:02X}{o:02X}{p:02X}"
                );
                if guid.starts_with("6FDDC324-4E03-4BFE-B185-3D77768DC9") {
                    tag.converted = Some(Value::Unsigned((*p).into()));
                    tag.display = Some(match p {
                        0x0d => "24-bit RGB".into(),
                        0x0c => "24-bit BGR".into(),
                        0x0e => "32-bit BGR".into(),
                        0x15 => "48-bit RGB".into(),
                        0x12 => "48-bit RGB Fixed Point".into(),
                        0x3b => "48-bit RGB Half".into(),
                        0x18 => "96-bit RGB Fixed Point".into(),
                        0x1b => "128-bit RGB Float".into(),
                        0x0f => "32-bit BGRA".into(),
                        0x16 => "64-bit RGBA".into(),
                        0x1d => "64-bit RGBA Fixed Point".into(),
                        0x3a => "64-bit RGBA Half".into(),
                        0x1e => "128-bit RGBA Fixed Point".into(),
                        0x19 => "128-bit RGBA Float".into(),
                        0x10 => "32-bit PBGRA".into(),
                        0x17 => "64-bit PRGBA".into(),
                        0x1a => "128-bit PRGBA Float".into(),
                        0x1c => "32-bit CMYK".into(),
                        0x2c => "40-bit CMYK Alpha".into(),
                        0x1f => "64-bit CMYK".into(),
                        0x2d => "80-bit CMYK Alpha".into(),
                        0x20 => "24-bit 3 Channels".into(),
                        0x21 => "32-bit 4 Channels".into(),
                        0x22 => "40-bit 5 Channels".into(),
                        0x23 => "48-bit 6 Channels".into(),
                        0x24 => "56-bit 7 Channels".into(),
                        0x25 => "64-bit 8 Channels".into(),
                        0x2e => "32-bit 3 Channels Alpha".into(),
                        0x2f => "40-bit 4 Channels Alpha".into(),
                        0x30 => "48-bit 5 Channels Alpha".into(),
                        0x31 => "56-bit 6 Channels Alpha".into(),
                        0x32 => "64-bit 7 Channels Alpha".into(),
                        0x33 => "72-bit 8 Channels Alpha".into(),
                        0x26 => "48-bit 3 Channels".into(),
                        0x27 => "64-bit 4 Channels".into(),
                        0x28 => "80-bit 5 Channels".into(),
                        0x29 => "96-bit 6 Channels".into(),
                        0x2a => "112-bit 7 Channels".into(),
                        0x2b => "128-bit 8 Channels".into(),
                        0x34 => "64-bit 3 Channels Alpha".into(),
                        0x35 => "80-bit 4 Channels Alpha".into(),
                        0x36 => "96-bit 5 Channels Alpha".into(),
                        0x37 => "112-bit 6 Channels Alpha".into(),
                        0x38 => "128-bit 7 Channels Alpha".into(),
                        0x39 => "144-bit 8 Channels Alpha".into(),
                        0x08 => "8-bit Gray".into(),
                        0x0b => "16-bit Gray".into(),
                        0x13 => "32-bit BGR101010".into(),
                        0x3e => "16-bit Gray Half".into(),
                        0x3f => "32-bit Gray Fixed Point".into(),
                        0x11 => "32-bit Gray Float".into(),
                        0x05 => "Black & White".into(),
                        0x09 => "16-bit BGR555".into(),
                        0x0a => "16-bit BGR565".into(),
                        0x3d => "32-bit RGBE".into(),
                        _ => format!("Unknown (0x{p:x})"),
                    });
                } else {
                    tag.converted = Some(guid.into());
                }
            }
        }
        (Group::Ifd0 | Group::Ifd1, 0xbc02) => {
            tag.display = tag
                .raw
                .as_u64()
                .and_then(|value| {
                    [
                        "Horizontal (normal)",
                        "Mirror vertical",
                        "Mirror horizontal",
                        "Rotate 180",
                        "Rotate 90 CW",
                        "Mirror horizontal and rotate 90 CW",
                        "Mirror horizontal and rotate 270 CW",
                        "Rotate 270 CW",
                    ]
                    .get(value as usize)
                })
                .map(|label| (*label).into());
        }
        (Group::Ifd0 | Group::Ifd1, 0xbc03) => {
            tag.display = tag.raw.as_u64().and_then(|value| {
                ["No", "Yes"]
                    .get(value as usize)
                    .map(|label| (*label).into())
            });
        }
        (Group::Ifd0 | Group::Ifd1, 0xbcc4 | 0xbcc5) => {
            tag.display = tag.raw.as_u64().and_then(|value| {
                [
                    "Full Resolution",
                    "Flexbits Discarded",
                    "HighPass Frequency Data Discarded",
                    "Highpass and LowPass Frequency Data Discarded",
                ]
                .get(value as usize)
                .map(|label| (*label).into())
            });
        }
        (Group::Gps, 0) => {
            if let Value::List(items) = &tag.raw {
                tag.display = Some(
                    items
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join("."),
                );
            }
        }
        (Group::Gps, 2 | 4 | 20 | 22) => {
            if let Some([degrees, minutes, seconds]) = triple(&tag.raw) {
                let value = degrees + minutes / 60.0 + seconds / 3600.0;
                tag.converted = Some(Value::Float(value));
                tag.display = Some(dms(value));
            } else if rational_values(&tag.raw).is_some_and(|value| {
                value
                    .to_string()
                    .split(' ')
                    .any(|item| matches!(item, "inf" | "undef"))
            }) {
                // the reference's ToDegrees gives up on a zero denominator
                tag.converted = Some(Value::Text(String::new()));
                tag.display = Some(String::new());
            }
        }
        (Group::Gps, 7) => {
            let time = match &tag.raw {
                Value::List(values) => <&[Value; 3]>::try_from(values.as_slice()).ok(),
                _ => None,
            };
            let time = time.and_then(|[h, m, s]| {
                let number = |value: &Value| {
                    let value = value.as_f64()?;
                    if value.is_nan() {
                        Some(0.0)
                    } else {
                        value.is_finite().then(|| rational_number(value))
                    }
                };
                Some([number(h)?, number(m)?, number(s)?])
            });
            if let Some([hours, minutes, seconds]) = time {
                let seconds = if seconds.fract() == 0.0 {
                    format!("{seconds:02.0}")
                } else {
                    let rendered = format!("{seconds:09.6}");
                    rendered.trim_end_matches('0').to_string()
                };
                tag.converted = Some(format!("{hours:02.0}:{minutes:02.0}:{seconds}").into());
            }
        }
        (Group::Gps, 27 | 28)
        | (Group::Ifd0 | Group::Ifd1 | Group::SubIfd | Group::ExifIfd, 0x9286) => {
            if let Value::Bytes(bytes) = &tag.raw {
                let (text, valid) = comment(bytes, order);
                if !valid {
                    warning = Some(format!("Invalid EXIF text encoding for {}", tag.name));
                }
                tag.converted = text.map(Value::from);
            }
        }
        // only trailing NULs go, so "\0\x02\x02\0" keeps its leading one
        (Group::InteropIfd, 2) | (Group::ExifIfd, 0x9000 | 0xa000) => {
            if let Value::Bytes(bytes) = &tag.raw {
                tag.converted = Some(fix_utf8(bytes).trim_end_matches('\0').into());
            }
        }
        (Group::ExifIfd, 0x9101) => {
            let bytes: Vec<u8> = match &tag.raw {
                Value::Bytes(bytes) => bytes.clone(),
                Value::List(items) => items
                    .iter()
                    .filter_map(|item| item.as_u64().map(|value| value as u8))
                    .collect(),
                item => item.as_u64().map(|value| value as u8).into_iter().collect(),
            };
            {
                let display = bytes
                    .iter()
                    .map(|byte| match byte {
                        0 => "-".into(),
                        1 => "Y".into(),
                        2 => "Cb".into(),
                        3 => "Cr".into(),
                        4 => "R".into(),
                        5 => "G".into(),
                        6 => "B".into(),
                        _ => format!("Err ({byte})"),
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                tag.converted = Some(Value::List(
                    bytes
                        .iter()
                        .map(|byte| Value::Unsigned((*byte).into()))
                        .collect(),
                ));
                tag.display = Some(display);
            }
        }
        (Group::Ifd0 | Group::ExifIfd, 0x9201 | 0x9202 | 0x9205) => {
            if let Some(raw) = tag.raw.as_f64().map(rational_number) {
                let raw = if raw.is_finite() {
                    raw
                } else if id == 0x9201 {
                    f64::INFINITY
                } else {
                    0.0
                };
                let converted = if id == 0x9201 {
                    let seconds = 2f64.powf(-raw);
                    if seconds.is_finite() { seconds } else { 0.0 }
                } else {
                    2f64.powf(raw / 2.0)
                };
                tag.converted = Some(Value::Float(converted));
                tag.display = Some(if id == 0x9201 {
                    super::print::exposure(converted)
                } else {
                    format!("{converted:.1}")
                });
            }
        }
        (Group::ExifIfd, 0xa300 | 0xa301) => {
            if let Value::Bytes(bytes) = &tag.raw
                && let [value] = bytes[..]
            {
                tag.converted = Some(Value::Unsigned(value.into()));
                tag.display = Some(match (id, value) {
                    (0xa300, 1) => "Film Scanner".into(),
                    (0xa300, 2) => "Reflection Print Scanner".into(),
                    (0xa300, 3) => "Digital Camera".into(),
                    (0xa301, 1) => "Directly photographed".into(),
                    _ => format!("Unknown ({value})"),
                });
            }
        }
        // the reference trims trailing whitespace from Make, Model, Software
        // and Artist
        (_, 0x010f | 0x0110 | 0x0131 | 0x013b) => {
            if let Value::Text(text) = &tag.raw {
                tag.raw = Value::Text(text.trim_end().to_owned());
            }
        }
        // the photographer's notice, then the editor's after a newline
        (_, 0x8298) => {
            if let Value::Bytes(bytes) = &tag.raw {
                tag.raw = Value::Text(copyright(&fix_utf8(bytes)));
            }
        }
        (Group::Ifd0 | Group::Ifd1, 0x0212) => {
            tag.display = ycbcr_subsampling(&tag.raw.to_string()).map(str::to_owned);
        }
        (_, 0xc5e0) => {
            let pattern = match tag.raw.as_u64() {
                Some(1) => ("0 1 1 2", "[Red,Green][Green,Blue]"),
                Some(2) => ("2 1 1 0", "[Blue,Green][Green,Red]"),
                Some(3) => ("1 2 0 1", "[Green,Blue][Red,Green]"),
                Some(4) => ("1 0 2 1", "[Green,Red][Blue,Green]"),
                _ => return None,
            };
            tag.converted = Some(Value::Text(pattern.0.into()));
            tag.display = Some(pattern.1.into());
        }
        (Group::ExifIfd, 0xa302) => {
            if let Some(bytes) = tag.stored.as_deref()
                && let Some(values) = cfa_pattern(bytes, order)
            {
                tag.display = Some(print_cfa_pattern(&values));
                tag.converted = Some(Value::Text(
                    values
                        .iter()
                        .map(u16::to_string)
                        .collect::<Vec<_>>()
                        .join(" "),
                ));
            }
        }
        (Group::Ifd0, 0x9216) => tag.display = Some(tag.raw.to_string().replace(' ', ".")),
        (_, 0xc612 | 0xc613) => tag.display = Some(tag.raw.to_string().replace(' ', ".")),
        // Format string: the reference reads these as text whatever the field type
        (_, 0xc615 | 0xc68b) => {
            if let Some(bytes) = &tag.stored {
                tag.raw = Value::Text(text(bytes));
            }
        }
        (_, 0xc616) => {
            const COLOURS: [&str; 7] =
                ["Red", "Green", "Blue", "Cyan", "Magenta", "Yellow", "White"];
            let colours: Option<Vec<String>> = tag.stored.as_deref().map(|bytes| {
                bytes
                    .iter()
                    .map(|&index| {
                        COLOURS
                            .get(usize::from(index))
                            .map_or_else(|| format!("Unknown({index})"), |name| (*name).into())
                    })
                    .collect()
            });
            tag.display = colours.map(|colours| colours.join(","));
        }
        (_, 0xc65d) => {
            if let Some(bytes) = &tag.stored {
                let hex: String = bytes.iter().map(|byte| format!("{byte:02X}")).collect();
                tag.converted = Some(Value::Text(hex));
            }
        }
        (_, 0xc630) => {
            if let Some(values) = rational_values(&tag.raw) {
                tag.display = Some(lens_info(&values.to_string()));
                tag.converted = Some(values);
            }
        }
        (_, 0xc618) => {
            // ExifTool's binary output is the space-separated decimal table.
            if let Some(bytes) = &tag.stored {
                let mut text = String::new();
                for word in bytes.as_chunks::<2>().0 {
                    if !text.is_empty() {
                        text.push(' ');
                    }
                    write!(text, "{}", order.u16(word)).expect("writing to a string");
                }
                tag.converted = Some(Value::Bytes(text.into_bytes()));
            }
        }
        (Group::Ifd0, 0xa101) if tag.name() == "SamsungRawByteOrder" => {
            if let Some(data) = &tag.stored {
                tag.converted = Some(fix_utf8(data).trim_matches('\0').into());
            }
        }
        _ => {}
    }
    if tag.converted.is_none() {
        tag.converted = rational_values(&tag.raw);
    }
    let table = matches!(
        group,
        Group::Ifd0 | Group::Ifd1 | Group::ExifIfd | Group::InteropIfd | Group::Gps
    );
    if table {
        let flags = super::print::named(group == Group::Gps, id).map_or(0, |(_, flags, _)| flags);
        reference_values(tag, id, flags);
    }
    if table && tag.display.is_none() {
        let value = tag.converted.as_ref().unwrap_or(&tag.raw);
        tag.display = super::print::display(group == Group::Gps, id, &tag.name, value, order);
    }
    warning
}

/// Decodes little-endian UTF-16 (`UCS-2`) bytes up to the first NUL unit.
pub(super) fn decode_utf16le_nul(bytes: &[u8]) -> String {
    char::decode_utf16(
        bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .take_while(|unit| *unit != 0),
    )
    .map(|ch| ch.unwrap_or(char::REPLACEMENT_CHARACTER))
    .collect()
}

/// The reference's value conversions for what the cases above leave as
/// read, and its rule that undefined data is text unless the tag is binary.
fn reference_values(tag: &mut Tag, id: u16, flags: u8) {
    let stored = tag.stored.as_deref().unwrap_or_default();
    let converted = match id {
        // Windows XP tags: UCS-2, little-endian, up to the first NUL
        0x4747 | 0x9c9b..=0x9c9f => Some(Value::Text(decode_utf16le_nul(stored))),
        0x9290..=0x9292 => Some(Value::Text(
            fix_utf8(stored).trim_end_matches(' ').to_owned(),
        )),
        0xc719 | 0xc71c | 0xc71d | 0xc7a7 => Some(Value::Text(
            stored.iter().map(|byte| format!("{byte:02x}")).collect(),
        )),
        0xc763 => Some(Value::Text(
            stored
                .as_chunks::<8>()
                .0
                .iter()
                .map(|code| {
                    code.iter()
                        .map(|byte| format!("{byte:02x}"))
                        .collect::<Vec<_>>()
                        .join(".")
                })
                .collect::<Vec<_>>()
                .join(" "),
        )),
        0xa40d => tag
            .raw
            .as_u64()
            .map(|value| Value::Text(format!("{} {}", value >> 8, value & 0xff))),
        _ => None,
    };
    if let Some(value) = converted {
        tag.converted = Some(value);
    } else if tag.converted.is_none()
        && flags & super::print::BINARY == 0
        && let Value::Bytes(bytes) = &tag.raw
        && bytes.len() != 1
        && let Ok(text) = std::str::from_utf8(bytes)
    {
        tag.converted = Some(Value::Text(text.trim_end_matches('\0').to_owned()));
    }
    // binary data, or a long list the reference keeps as binary
    let limit = match id {
        0x0111 | 0x0117 | 0x0120 | 0x0121 | 0x0144 | 0x0145 => Some(32),
        0x927c | 0xc61b | 0xc61c | 0xc6fa | 0xc6fb | 0xc6fc | 0xc726 | 0xcd39 => Some(64),
        _ => None,
    };
    let value = tag.converted.as_ref().unwrap_or(&tag.raw);
    if !matches!(value, Value::Bytes(_)) {
        let text = value.to_string();
        if flags & super::print::BINARY != 0 || limit.is_some_and(|limit| text.len() > limit) {
            tag.converted = Some(Value::Bytes(text.into_bytes()));
        }
    }
}

fn rational_number(value: f64) -> f64 {
    // The reference rounds the decoded TIFF fraction before tag-specific conversion.
    if value.is_finite() {
        format!("{value:.9e}").parse().unwrap_or(value)
    } else {
        value
    }
}

pub(super) fn rational_values(raw: &Value) -> Option<Value> {
    match raw {
        // the reference's ReadValue spells a zero denominator out
        Value::Rational(value) if value.as_f64().is_nan() => Some(Value::Text("undef".into())),
        // whatever the numerator's sign
        Value::Rational(value) if value.as_f64().is_infinite() => Some(Value::Text("inf".into())),
        Value::Rational(value) => Some(Value::Float(rational_number(value.as_f64()))),
        Value::List(values)
            if values
                .iter()
                .any(|value| matches!(value, Value::Rational(_))) =>
        {
            Some(Value::List(
                values
                    .iter()
                    .map(|value| rational_values(value).unwrap_or_else(|| value.clone()))
                    .collect(),
            ))
        }
        _ => None,
    }
}

/// The reference's PrintLensInfo: "18-55mm f/3.5-5.6", with "?" for an
/// unknown value.
pub(crate) fn lens_info(value: &str) -> String {
    let values: Vec<&str> = value.split(' ').collect();
    let [short, long, wide, narrow] = values[..] else {
        return value.into();
    };
    fn known(item: &str) -> Option<&str> {
        match item {
            "inf" | "undef" => Some("?"),
            _ => item.parse::<f64>().is_ok().then_some(item),
        }
    }
    let (Some(short), Some(long), Some(wide), Some(narrow)) =
        (known(short), known(long), known(wide), known(narrow))
    else {
        return value.into();
    };
    let set = |item: &str| !item.is_empty() && item != "0";
    let mut text = short.to_owned();
    if set(long) && long != short {
        text += &format!("-{long}");
    }
    text += &format!("mm f/{wide}");
    if set(narrow) && narrow != wide {
        text += &format!("-{narrow}");
    }
    text
}

fn ycbcr_subsampling(value: &str) -> Option<&'static str> {
    Some(match value {
        "1 1" => "YCbCr4:4:4 (1 1)",
        "1 2" => "YCbCr4:4:0 (1 2)",
        "1 4" => "YCbCr4:4:1 (1 4)",
        "2 1" => "YCbCr4:2:2 (2 1)",
        "2 2" => "YCbCr4:2:0 (2 2)",
        "2 4" => "YCbCr4:2:1 (2 4)",
        "4 1" => "YCbCr4:1:1 (4 1)",
        "4 2" => "YCbCr4:1:0 (4 2)",
        _ => return None,
    })
}

/// The reference's DecodeCFAPattern: repeat width and height, then one
/// colour per cell. A size that overruns the data is tried byte-swapped.
fn cfa_pattern(bytes: &[u8], order: ByteOrder) -> Option<Vec<u16>> {
    let (size, cells) = bytes.split_at_checked(4)?;
    let mut values = vec![order.u16(&size[..2]), order.u16(&size[2..])];
    let fits =
        |values: &[u16]| 2 + usize::from(values[0]) * usize::from(values[1]) <= 2 + cells.len();
    if !fits(&values) {
        let swapped = [values[0].swap_bytes(), values[1].swap_bytes()];
        if fits(&swapped) {
            values = swapped.to_vec();
        }
    }
    values.extend(cells.iter().map(|&cell| u16::from(cell)));
    Some(values)
}

/// The reference's PrintCFAPattern.
fn print_cfa_pattern(values: &[u16]) -> String {
    const COLOURS: [&str; 7] = ["Red", "Green", "Blue", "Cyan", "Magenta", "Yellow", "White"];
    let [width, height, cells @ ..] = values else {
        return "<truncated data>".into();
    };
    if *width == 0 || *height == 0 {
        return "<zero pattern size>".into();
    }
    let (width, count) = (
        usize::from(*width),
        usize::from(*width) * usize::from(*height),
    );
    if count > cells.len() {
        return "<invalid pattern size>".into();
    }
    let rows: Vec<String> = cells[..count]
        .chunks(width)
        .map(|row| {
            row.iter()
                .map(|&cell| COLOURS.get(usize::from(cell)).copied().unwrap_or("Unknown"))
                .collect::<Vec<_>>()
                .join(",")
        })
        .collect();
    format!("[{}]", rows.join("]["))
}

/// The reference's ConvertExifText: an 8-byte encoding header, then text
/// with trailing blanks removed. Headers padded with spaces are accepted.
/// The reference's `ConvertExifText`: the text, or `None` when it is shorter
/// than its header, and whether the header named a known encoding.
fn comment(bytes: &[u8], order: ByteOrder) -> (Option<String>, bool) {
    // shorter than its header: the value as it is
    let Some((id, rest)) = bytes.split_at_checked(8) else {
        return (Some(fix_utf8(bytes)), true);
    };
    let after = id.strip_prefix(b"ASCII").unwrap_or(id);
    let (text, valid) =
        if after.first() == Some(&0) || after.iter().all(|byte| matches!(byte, 0 | b' ')) {
            (text(rest), true)
        } else if id.starts_with(b"UNICODE") && matches!(id[7], 0 | b' ') {
            (unicode(rest, order), true)
        } else if id.starts_with(b"JIS") && id[3..].iter().all(|byte| matches!(byte, 0 | b' ')) {
            (jis(rest, order), true)
        } else {
            // the whole value, header and NULs included
            (fix_utf8(bytes), false)
        };
    (Some(text.trim_end_matches(' ').to_owned()), valid)
}

/// The reference's Copyright RawConv: the first NUL becomes a newline, the
/// second ends the text, and blanks before either go.
fn copyright(text: &str) -> String {
    let (photographer, rest) = match text.split_once('\0') {
        Some((photographer, rest)) => (photographer.trim_end_matches(' '), Some(rest)),
        None => (text, None),
    };
    let Some(rest) = rest else {
        return photographer.to_owned();
    };
    let editor = rest.split('\0').next().unwrap_or_default();
    // a NUL after the editor's notice also drops the blanks before it
    let editor = if rest.contains('\0') {
        editor.trim_end_matches(' ')
    } else {
        editor
    };
    if editor.is_empty() {
        photographer.to_owned()
    } else {
        format!("{photographer}\n{editor}")
    }
}

/// Text with each byte that is not part of a UTF-8 character as "?", like
/// the reference's FixUTF8.
pub(crate) fn fix_utf8(bytes: &[u8]) -> String {
    bytes
        .utf8_chunks()
        .flat_map(|chunk| {
            std::iter::once(chunk.valid().to_owned())
                .chain(std::iter::once("?".repeat(chunk.invalid().len())))
        })
        .collect()
}

/// 16-bit units in the given order; a trailing odd byte is dropped.
fn units(bytes: &[u8], order: ByteOrder) -> Vec<u16> {
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|item| order.u16(item))
        .collect()
}

/// The reference's UTF-8 output ends at the first NUL.
fn until_nul(chars: impl IntoIterator<Item = u32>) -> impl Iterator<Item = u32> {
    chars.into_iter().take_while(|code| *code != 0)
}

/// UTF-16 with a byte order mark, or else in the order whose high bytes
/// vary less, as the reference guesses (Microsoft Photo writes
/// little-endian text into big-endian EXIF).
fn unicode(bytes: &[u8], order: ByteOrder) -> String {
    let (order, rest) = if let Some(rest) = bytes.strip_prefix(&[0xfe, 0xff]) {
        (ByteOrder::Big, rest)
    } else if let Some(rest) = bytes.strip_prefix(&[0xff, 0xfe]) {
        (ByteOrder::Little, rest)
    } else {
        let units = units(bytes, order);
        let high: std::collections::BTreeSet<u16> = units.iter().map(|unit| unit >> 8).collect();
        let low: std::collections::BTreeSet<u16> = units.iter().map(|unit| unit & 0xff).collect();
        let zero_high = units.iter().filter(|unit| *unit & 0xff00 == 0).count();
        let zero_low = units.iter().filter(|unit| *unit & 0x00ff == 0).count();
        let swapped = high.len() > low.len() || (high.len() == low.len() && zero_low > zero_high);
        let order = match (swapped, order) {
            (false, order) => order,
            (true, ByteOrder::Big) => ByteOrder::Little,
            (true, ByteOrder::Little) => ByteOrder::Big,
        };
        (order, bytes)
    };
    let units: Vec<u16> = units(rest, order)
        .into_iter()
        .take_while(|unit| *unit != 0)
        .collect();
    String::from_utf16_lossy(&units)
}

/// JIS X 0208 codes in the EXIF byte order, or in the other one when that
/// leaves fewer codes outside the table. Codes outside it are kept as
/// characters, as the reference keeps them.
fn jis(bytes: &[u8], order: ByteOrder) -> String {
    let map = |units: Vec<u16>| {
        let mut misses = 0;
        let chars: Vec<u32> = units
            .into_iter()
            .map(
                |unit| match super::jis::JIS.binary_search_by_key(&unit, |(code, _)| *code) {
                    Ok(index) => u32::from(super::jis::JIS[index].1),
                    Err(_) => {
                        misses += 1;
                        u32::from(unit)
                    }
                },
            )
            .collect();
        (chars, misses)
    };
    let (chars, misses) = map(units(bytes, order));
    let other = match order {
        ByteOrder::Big => ByteOrder::Little,
        ByteOrder::Little => ByteOrder::Big,
    };
    let chars = match map(units(bytes, other)) {
        (swapped, fewer) if misses > 0 && fewer < misses => swapped,
        _ => chars,
    };
    until_nul(chars)
        .map(|code| char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

fn triple(value: &Value) -> Option<[f64; 3]> {
    let Value::List(values) = value else {
        return None;
    };
    let [first, second, third] = values.as_slice() else {
        return None;
    };
    let angles = [first.as_f64()?, second.as_f64()?, third.as_f64()?].map(rational_number);
    angles
        .iter()
        .all(|value| value.is_finite())
        .then_some(angles)
}

pub(crate) fn dms(value: f64) -> String {
    let hundredths = (value.abs() * 360_000.0).round() as u64;
    let degrees = hundredths / 360_000;
    let minutes = hundredths / 6_000 % 60;
    let seconds = hundredths % 6_000;
    format!(
        "{degrees} deg {minutes}' {}.{:02}\"",
        seconds / 100,
        seconds % 100
    )
}

pub(super) const LIGHT_SOURCE: &[(u64, &str)] = &[
    (0, "Unknown"),
    (1, "Daylight"),
    (2, "Fluorescent"),
    (3, "Tungsten (Incandescent)"),
    (4, "Flash"),
    (9, "Fine Weather"),
    (10, "Cloudy"),
    (11, "Shade"),
    (12, "Daylight Fluorescent"),
    (13, "Day White Fluorescent"),
    (14, "Cool White Fluorescent"),
    (15, "White Fluorescent"),
    (16, "Warm White Fluorescent"),
    (17, "Standard Light A"),
    (18, "Standard Light B"),
    (19, "Standard Light C"),
    (20, "D55"),
    (21, "D65"),
    (22, "D75"),
    (23, "D50"),
    (24, "ISO Studio Tungsten"),
    (25, "Daylight"),
    (26, "Day White"),
    (27, "Cool White"),
    (28, "White"),
    (29, "Warm White"),
    (30, "Daylight LED"),
    (31, "Day White LED"),
    (32, "Cool White LED"),
    (33, "White LED"),
    (34, "Warm White LED"),
    (255, "Other"),
];

pub(super) fn lookup(value: u64, table: &[(u64, &'static str)]) -> Option<&'static str> {
    table
        .iter()
        .find(|(id, _)| *id == value)
        .map(|(_, label)| *label)
}

/// The reference's subSecConv: sub-seconds after the time unless it already
/// has some, then the zone unless the date already has one.
fn sub_sec_date(date: &str, sub_sec: Option<String>, offset: Option<String>) -> Option<String> {
    let mut value = None;
    if let Some(digits) = sub_sec.as_deref().map(|text| {
        text.chars()
            .take_while(char::is_ascii_digit)
            .collect::<String>()
    }) && !digits.is_empty()
    {
        // the first " hh:mm:ss" not already followed by a fraction
        let bytes = date.as_bytes();
        let time = (0..bytes.len()).find(|&at| {
            let pattern = b" dd:dd:dd";
            bytes.get(at..at + 9).is_some_and(|window| {
                window.iter().zip(pattern).all(|(byte, want)| match want {
                    b'd' => byte.is_ascii_digit(),
                    want => byte == want,
                })
            }) && !(bytes.get(at + 9) == Some(&b'.')
                && bytes.get(at + 10).is_some_and(u8::is_ascii_digit))
        });
        value = time.map(|at| format!("{}.{digits}{}", &date[..at + 9], &date[at + 9..]));
    }
    if let Some(offset) = offset
        && !date.contains(['-', '+'])
        && let Some((sign, rest)) = offset.split_at_checked(1)
        && matches!(sign, "+" | "-")
        && let Some((hours, minutes)) = rest.split_once(':')
        && (1..=2).contains(&hours.len())
        && hours.bytes().all(|byte| byte.is_ascii_digit())
        && minutes.len() >= 2
        && minutes[..2].bytes().all(|byte| byte.is_ascii_digit())
    {
        let hours: u32 = hours.parse().ok()?;
        value = Some(format!(
            "{}{sign}{hours:02}:{}",
            value.as_deref().unwrap_or(date),
            &minutes[..2]
        ));
    }
    value
}

pub(crate) fn composites(output: &mut Metadata) {
    let mut thumbnails: Vec<_> = output
        .tags
        .extract_if(.., |tag| {
            tag.group == Group::Ifd1 && tag.name() == "ThumbnailImage"
        })
        .collect();
    // the rebuilt TIFF images are composites too, found while building
    // ThumbnailTIFF, which sorts after ThumbnailImage
    let mut rebuilt: Vec<_> = output
        .tags
        .extract_if(.., |tag| {
            matches!(tag.name(), "PreviewTIFF" | "ThumbnailTIFF")
        })
        .collect();
    rebuilt.sort_by_key(|tag| tag.name() == "ThumbnailTIFF");
    thumbnails.extend(rebuilt);
    let get = |group, name| output.get(&TagSelector::qualified(group, name));
    let as_number = |group, name| get(group, name).and_then(|tag| tag.value().as_f64());
    // the reference takes these from any group, a maker note's after EXIF's;
    // an MIE trailer is read last at the same priority, so its value wins
    let aperture = get(Group::Mie, "FNumber")
        .or_else(|| get(Group::ExifIfd, "FNumber"))
        .or_else(|| get(Group::Ifd0, "FNumber"))
        .or_else(|| get(Group::SigmaRaw, "FNumber"))
        .or_else(|| get(Group::Lytro, "FNumber"))
        .or_else(|| get(Group::MakerNotes, "FNumber"))
        .or_else(|| get(Group::Xmp, "FNumber"))
        .or_else(|| get(Group::ExifIfd, "ApertureValue"))
        .or_else(|| get(Group::MakerNotes, "ApertureValue"))
        .or_else(|| get(Group::Xmp, "ApertureValue"));
    // the reference gives the first full-resolution image's directory
    // priority over the IFD0 dimensions
    let full_resolution = output
        .tags
        .iter()
        .find(|tag| {
            matches!(tag.group, Group::Ifd0 | Group::Ifd1 | Group::SubIfd)
                && tag.name() == "SubfileType"
                && tag.raw_value().as_u64() == Some(0)
        })
        .map(|tag| (tag.group, tag.location.clone()));
    let full = |name| {
        let (group, location) = full_resolution.as_ref()?;
        output
            .tags
            .iter()
            .find(|tag| tag.group == *group && tag.location == *location && tag.name() == name)
    };
    let srw = get(Group::File, "FileType").is_some_and(|tag| tag.value() == &Value::from("SRW"));
    // a TIFF file has no File dimensions; the reference then uses IFD0's
    let dimension = |name| {
        get(Group::File, name)
            .or_else(|| get(Group::Riff, name))
            .or_else(|| get(Group::Png, name))
            .or_else(|| get(Group::Mng, name))
            .or_else(|| get(Group::Gimp, name))
            .or_else(|| get(Group::Miff, name))
            .or_else(|| get(Group::Psp, name))
            .or_else(|| get(Group::Photoshop, name))
            .or_else(|| get(Group::PhotoCd, name))
            .or_else(|| get(Group::Itc, name))
            .or_else(|| get(Group::Gif, name))
            .or_else(|| get(Group::Jpeg2000, name))
            .or_else(|| get(Group::QuickTime, name))
            .or_else(|| get(Group::SigmaRaw, name))
            .or_else(|| get(Group::Flir, name))
            .or_else(|| get(Group::Lytro, name))
            .or_else(|| {
                output
                    .get(&TagSelector::qualified(Group::MakerNotes, name).in_location("MinoltaRaw"))
            })
            // PostScript's own ImageWidth and ImageHeight composites
            .or_else(|| get(Group::Composite, name))
            .or_else(|| full(name))
            .or_else(|| srw.then(|| get(Group::SubIfd, name)).flatten())
            .or_else(|| get(Group::Ifd0, name))
            .or_else(|| get(Group::MakerNotes, name))
            .or_else(|| get(Group::Xmp, name))
            .or_else(|| get(Group::Xml, name))
            .and_then(|tag| {
                tag.value()
                    .as_u64()
                    .or_else(|| tag.value().to_string().trim().parse::<u64>().ok())
            })
    };
    // Canon and Phase One RAW files give the image size in ExifIFD
    let exif_size = get(Group::File, "FileType")
        .is_some_and(
            |tag| matches!(tag.value(), Value::Text(kind) if matches!(kind.as_str(), "CR2" | "IIQ" | "Canon 1D RAW")),
        )
        .then(|| {
            let size = |name| as_number(Group::ExifIfd, name).filter(|value| *value != 0.0);
            Some((
                size("ExifImageWidth")? as u64,
                size("ExifImageHeight")? as u64,
            ))
        })
        .flatten();
    // a Panasonic RAW file's composite size inside the sensor borders; the
    // reference makes ImageSize from it, after the PanasonicRaw composites
    let border = |start, end| Some(as_number(Group::Ifd0, end)? - as_number(Group::Ifd0, start)?);
    let panasonic = border("SensorLeftBorder", "SensorRightBorder")
        .zip(border("SensorTopBorder", "SensorBottomBorder"))
        .map(|(w, h)| (w as u64, h as u64));
    // a FujiFilm RAF file's cropped raw size, from its first RAF directory
    let raf = get(Group::Raf, "RawImageCroppedSize").and_then(|tag| match tag.value() {
        Value::List(size) => Some((size.first()?.as_u64()?, size.get(1)?.as_u64()?)),
        _ => None,
    });
    let dimensions = panasonic
        .or(raf)
        .or(exif_size)
        .or_else(|| dimension("ImageWidth").zip(dimension("ImageHeight")));
    let shutter = get(Group::Mie, "ExposureTime")
        .or_else(|| get(Group::ExifIfd, "ExposureTime"))
        .or_else(|| get(Group::Ifd0, "ExposureTime"))
        .or_else(|| get(Group::ExifIfd, "ShutterSpeedValue"))
        .or_else(|| get(Group::Sony, "ExposureTime"))
        .or_else(|| get(Group::SigmaRaw, "ExposureTime"))
        .or_else(|| get(Group::Lytro, "ExposureTime"))
        .or_else(|| get(Group::MakerNotes, "ExposureTime"))
        .or_else(|| get(Group::MakerNotes, "ShutterSpeedValue"))
        .or_else(|| get(Group::Xmp, "ExposureTime"))
        .or_else(|| get(Group::Xmp, "ShutterSpeedValue"));
    // the reference's ToDMS takes the letter from the sign of the result
    let coord = |name, reference, [positive, negative]: [&str; 2]| {
        let value = as_number(Group::Gps, name)?;
        let text = get(Group::Gps, reference)?.value().to_string();
        let signed = if text.to_ascii_uppercase().starts_with(negative) {
            -value
        } else {
            value
        };
        let letter = if signed < 0.0 { negative } else { positive };
        Some((signed, format!("{} {letter}", dms(signed.abs()))))
    };
    let latitude = coord("GPSLatitude", "GPSLatitudeRef", ["N", "S"]);
    let longitude = coord("GPSLongitude", "GPSLongitudeRef", ["E", "W"]);
    let destination = (
        coord("GPSDestLatitude", "GPSDestLatitudeRef", ["N", "S"]),
        coord("GPSDestLongitude", "GPSDestLongitudeRef", ["E", "W"]),
    );
    // each composite with the reference's pass and table key: it builds them
    // sorted by "Module-Name", and a later pass holds those that need a
    // composite sorted after them
    let mut tags: Vec<(u8, &str, Tag)> = Vec::new();
    let group = Group::Composite;
    let shutter_value = shutter.and_then(|tag| to_float(&tag.value().to_string()));
    let aperture_value = aperture.and_then(|tag| to_float(&tag.value().to_string()));
    if let Some(aperture) = aperture
        && aperture_value != Some(0.0)
    {
        let mut tag = Tag::new(group, "Aperture", aperture.value().clone());
        tag.display = Some(
            if aperture.location.as_deref() == Some("KyoceraRaw")
                && let Some(value) = aperture.value().as_f64()
            {
                format!("{value:.1}")
            } else if matches!(aperture.group, Group::Mie | Group::Xmp)
                && let Some(value) = aperture.value().as_f64().filter(|value| *value > 0.0)
            {
                // the reference's PrintFNumber, which MIE and XMP do not apply themselves
                if value < 1.0 {
                    format!("{value:.2}")
                } else {
                    format!("{value:.1}")
                }
            } else {
                aperture.display_value()
            },
        );
        tags.push((1, "Exif-Aperture", tag));
    }
    // without width and height, Megapixels still follows a stored ImageSize
    let stored = dimensions.is_none().then(|| {
        let text = output
            .get(&TagSelector::named("ImageSize"))?
            .value()
            .to_string();
        let mut numbers = text
            .split(|c: char| !c.is_ascii_digit())
            .filter(|part| !part.is_empty());
        Some((
            numbers.next()?.parse::<u64>().ok()?,
            numbers.next()?.parse::<u64>().ok()?,
        ))
    });
    let megapixels_only = stored.flatten();
    let sized = dimensions.or(megapixels_only).map(|(w, h)| {
        let mut size = Tag::new(group, "ImageSize", format!("{w} {h}").into());
        size.display = Some(format!("{w}x{h}"));
        let pixels = (w * h) as f64 / 1_000_000.0;
        let mut megapixels = Tag::new(group, "Megapixels", Value::Float(pixels));
        megapixels.display = Some(match pixels {
            p if p >= 1.0 => format!("{p:.1}"),
            p if p >= 0.001 => format!("{p:.3}"),
            p => format!("{p:.6}"),
        });
        [size, megapixels]
    });
    if let Some([size, megapixels]) = sized {
        // with only a stored ImageSize the reference builds Megapixels alone
        if megapixels_only.is_none() {
            tags.push((1, "Exif-ImageSize", size));
        }
        tags.push((1, "Exif-Megapixels", megapixels));
    }
    if let Some((w, h)) = panasonic {
        tags.push((
            1,
            "PanasonicRaw-ImageHeight",
            Tag::new(group, "ImageHeight", Value::Unsigned(h)),
        ));
        tags.push((
            1,
            "PanasonicRaw-ImageWidth",
            Tag::new(group, "ImageWidth", Value::Unsigned(w)),
        ));
    }
    if let (Some(width), Some(height)) = (
        output.get(&TagSelector::named("PreviewImageWidth")),
        output.get(&TagSelector::named("PreviewImageHeight")),
    ) {
        let size = format!("{}x{}", width.value(), height.value());
        tags.push((
            1,
            "Exif-PreviewImageSize",
            Tag::new(group, "PreviewImageSize", size.into()),
        ));
    }
    let scale = scale_factor(output);
    if let Some(scale) = scale {
        let mut tag = Tag::new(group, "ScaleFactor35efl", Value::Float(scale));
        tag.display = Some(format!("{scale:.1}"));
        tags.push((1, "Exif-ScaleFactor35efl", tag));
    }
    if let Some(shutter) = shutter {
        let mut tag = Tag::new(group, "ShutterSpeed", shutter.value().clone());
        let display = shutter_value
            .map(super::print::exposure)
            .unwrap_or_else(|| shutter.display_value());
        tag.display = Some(display);
        tags.push((1, "Exif-ShutterSpeed", tag));
    }
    // the reference's SubSec composites, in its alphabetical order: the date with its sub-seconds and
    // time zone, when it has either
    let exif = |name| {
        [Group::ExifIfd, Group::Ifd0, Group::SubIfd, Group::Ifd1]
            .into_iter()
            .find_map(|group| get(group, name))
            .map(|tag| tag.value().to_string())
    };
    for (key, name, date, sub_sec, offset) in [
        (
            "Exif-SubSecCreateDate",
            "SubSecCreateDate",
            "CreateDate",
            "SubSecTimeDigitized",
            "OffsetTimeDigitized",
        ),
        (
            "Exif-SubSecDateTimeOriginal",
            "SubSecDateTimeOriginal",
            "DateTimeOriginal",
            "SubSecTimeOriginal",
            "OffsetTimeOriginal",
        ),
        (
            "Exif-SubSecModifyDate",
            "SubSecModifyDate",
            "ModifyDate",
            "SubSecTime",
            "OffsetTime",
        ),
    ] {
        if let Some(value) =
            exif(date).and_then(|date| sub_sec_date(&date, exif(sub_sec), exif(offset)))
        {
            tags.push((1, key, Tag::new(group, name, value.into())));
        }
    }
    // the rebuilt TIFF images come from building ThumbnailTIFF
    tags.extend(thumbnails.into_iter().map(|tag| {
        let key = if tag.name() == "ThumbnailImage" {
            "Exif-ThumbnailImage"
        } else {
            "Exif-ThumbnailTIFF"
        };
        (1, key, tag)
    }));
    for (key, name, reference, coordinate) in [
        (
            "GPS-GPSLatitude",
            "GPSLatitude",
            "GPSLatitudeRef",
            &latitude,
        ),
        (
            "GPS-GPSLongitude",
            "GPSLongitude",
            "GPSLongitudeRef",
            &longitude,
        ),
        (
            "GPS-GPSDestLatitude",
            "GPSDestLatitude",
            "GPSDestLatitudeRef",
            &destination.0,
        ),
        (
            "GPS-GPSDestLongitude",
            "GPSDestLongitude",
            "GPSDestLongitudeRef",
            &destination.1,
        ),
    ] {
        if let Some((value, display)) = coordinate {
            let mut tag = Tag::new(group, name, Value::Float(*value));
            tag.display = Some(display.clone());
            tags.push((1, key, tag));
        } else if get(Group::Gps, name)
            .is_some_and(|tag| matches!(tag.value(), Value::Text(text) if text.is_empty()))
            && get(Group::Gps, reference).is_some()
        {
            tags.push((1, key, Tag::new(group, name, "".into())));
        }
    }
    if let Some(tag) = gps_altitude(output) {
        tags.push((1, "GPS-GPSAltitude", tag));
    }
    if let (Some(date), Some(time)) = (
        get(Group::Gps, "GPSDateStamp"),
        get(Group::Gps, "GPSTimeStamp"),
    ) {
        let value = format!("{} {}Z", date.value(), time.value());
        tags.push((
            1,
            "GPS-GPSDateTime",
            Tag::new(group, "GPSDateTime", value.into()),
        ));
    }
    // without EXIF coordinates the reference takes another group's, such as
    // an MIE trailer's or a FLIR GPS record's
    let other = |name| {
        let tag = get(Group::Mie, name).or_else(|| get(Group::Flir, name))?;
        Some((tag.value().as_f64()?, tag.display_value()))
    };
    if let (Some((lat, lat_display)), Some((lon, lon_display))) = (
        latitude.or_else(|| other("GPSLatitude")),
        longitude.or_else(|| other("GPSLongitude")),
    ) {
        let mut tag = Tag::new(
            group,
            "GPSPosition",
            Value::List(vec![Value::Float(lat), Value::Float(lon)]),
        );
        tag.display = Some(format!("{lat_display}, {lon_display}"));
        tags.push((2, "Exif-GPSPosition", tag));
    }
    let maker = crate::makernotes::composites(output, scale);
    // a maker note's ISO composite counts when no other ISO is read
    let maker_iso = maker
        .iter()
        .find(|(_, tag)| tag.name() == "ISO")
        .and_then(|(_, tag)| to_float(&tag.display_value()));
    tags.extend(
        optics(output, scale, aperture_value, shutter_value, maker_iso)
            .into_iter()
            .map(|(key, tag)| (2, key, tag)),
    );
    tags.extend(balances(output, &maker));
    if let (Some(dimensions), Some(pattern)) = (
        get_any(output, "CFARepeatPatternDim"),
        get_any(output, "CFAPattern2"),
    ) {
        let (a, b) = (dimensions.value().to_string(), pattern.value().to_string());
        let (a, b): (Vec<&str>, Vec<&str>) = (a.split(' ').collect(), b.split(' ').collect());
        let size = a
            .iter()
            .map(|part| crate::number::numify(part))
            .product::<f64>();
        let value = if a.len() == 2 && b.len() as f64 == size {
            format!("{} {}", a.join(" "), b.join(" "))
        } else {
            "?".to_owned()
        };
        let mut tag = Tag::new(Group::Composite, "CFAPattern", Value::Text(value.clone()));
        tag.display = Some(super::print::cfa_pattern(&value));
        tags.push((1, "Exif-CFAPattern", tag));
    }
    tags.extend(maker.into_iter().map(|(key, tag)| (1, key, tag)));
    if let Some(tag) = crate::makernotes::lens_id(output) {
        tags.push((1, "Exif-LensID", tag));
    }
    if !tags
        .iter()
        .any(|(_, _, tag)| tag.group == Group::Composite && tag.name() == "LensID")
        && let Some(tag) = lens_id_fallback(output)
    {
        tags.push((3, "Exif-LensID-2", tag));
    }
    tags.extend(
        xmp_composites(output)
            .into_iter()
            .map(|(key, tag)| (1, key, tag)),
    );
    tags.extend(
        crate::iptc::composites(output)
            .into_iter()
            .map(|(key, tag)| (1, key, tag)),
    );
    if let Some(planck) = output.get(&TagSelector::qualified(Group::Flir, "PlanckB"))
        && let Some(planck) = planck.value().as_f64()
    {
        let peak = 14387.6515 / planck;
        let mut tag = Tag::new(
            Group::Composite,
            "PeakSpectralSensitivity",
            Value::Float(peak),
        );
        tag.location = Some("FLIR".into());
        tag.display = Some(format!("{peak:.1} um"));
        tags.push((1, "FLIR-PeakSpectralSensitivity", tag));
    }
    // FlashPix's PreviewImage: the JPEG inside ScreenNail, in its group
    if let Some(nail) = output.get(&TagSelector::named("ScreenNail"))
        && let Value::Bytes(bytes) = nail.value()
        && let Some(at) = bytes
            .windows(3)
            .position(|window| window == b"\xff\xd8\xff")
    {
        let image = Tag::new(
            nail.group,
            "PreviewImage",
            Value::Bytes(bytes[at..].to_vec()),
        );
        tags.push((1, "FlashPix-PreviewImage", image));
    }
    // shortcut: only CR3 takes the movie composites here; HEIF appends its own
    // bitrate after all of them
    if file_type_is(output, "CR3") {
        tags.extend(movie_composites(output));
    }
    let modules = loaded_modules(output);
    let mut pending = Pending {
        output,
        tags: tags.into_iter().map(|(_, key, tag)| (key, tag)).collect(),
        built: Vec::new(),
    };
    super::schedule::order(&modules, &mut pending);
    let Pending {
        tags: mut rest,
        built,
        ..
    } = pending;
    // shortcut: a composite whose module the reference would not load is
    // kept after the scheduled ones; none is expected
    debug_assert!(rest.is_empty(), "unscheduled composites: {rest:?}");
    rest.sort_by_key(|(key, _)| *key);
    output.tags.extend(built);
    output.tags.extend(rest.into_iter().map(|(_, tag)| tag));
    if output
        .get(&TagSelector::named("DateTimeOriginal"))
        .is_none()
        && let Some(created) =
            output.get(&TagSelector::qualified(Group::Composite, "DateTimeCreated"))
    {
        output.tags.push(Tag::new(
            Group::Composite,
            "DateTimeOriginal",
            created.value().clone(),
        ));
    }
}

/// The Composite tags built so far and those waiting for the scheduler.
struct Pending<'a> {
    output: &'a Metadata,
    tags: Vec<(&'static str, Tag)>,
    built: Vec<Tag>,
}

impl super::schedule::Builder for Pending<'_> {
    fn exists(&self, group: Option<&str>, name: &str) -> bool {
        // the table spells some groups with two colons, as `QuickTime::Duration`
        let group = group.map(|group| group.trim_end_matches(':'));
        let matches = |tag: &Tag| {
            tag.name() == name
                && group.is_none_or(|group| tag.family() == group || tag.location() == group)
        };
        self.built.iter().any(matches) || self.output.tags.iter().any(matches)
    }

    fn build(&mut self, spec: &'static super::schedule::Spec) -> bool {
        let mut made = false;
        while let Some(at) = self.tags.iter().position(|(key, _)| *key == spec.key) {
            let mut tag = self.tags.remove(at).1;
            if spec.priority != 0 {
                tag.priority = i16::from(spec.priority);
            }
            self.built.push(tag);
            made = true;
        }
        made
    }
}

/// The modules whose Composite tables the reference has loaded for this
/// file: Exif always, the others when their metadata was read.
fn loaded_modules(output: &Metadata) -> Vec<&'static str> {
    let mut modules = vec!["Exif"];
    if file_type_is(output, "CR3") {
        modules.push("QuickTime");
    }
    let any = |test: &dyn Fn(&Tag) -> bool| output.tags.iter().any(test);
    let file_type = output
        .get(&TagSelector::qualified(Group::File, "FileType"))
        .map(|tag| tag.value().to_string())
        .unwrap_or_default();
    // XMP and other GPS coordinates load the GPS module too
    if any(&|tag| tag.group == Group::Gps || tag.name().starts_with("GPS")) {
        modules.push("GPS");
    }
    if any(&|tag| tag.group == Group::Xmp) {
        modules.push("XMP");
    }
    if any(&|tag| tag.group == Group::Iptc) {
        modules.push("IPTC");
    }
    if any(&|tag| tag.family() == "FlashPix") {
        modules.push("FlashPix");
    }
    // Contax RAW files are of type RAW too
    let panasonic = matches!(file_type.as_str(), "RW2" | "RWL" | "RAW")
        && !any(&|tag| tag.location() == "KyoceraRaw");
    if panasonic || any(&|tag| tag.location() == "PanasonicRaw") {
        modules.push("PanasonicRaw");
    }
    for (module, prefix) in [
        ("Apple", "Apple"),
        ("Canon", "Canon"),
        ("FLIR", "FLIR"),
        ("Kodak", "Kodak"),
        ("Nikon", "Nikon"),
        ("Olympus", "Olympus"),
        ("Panasonic", "Panasonic"),
        ("Ricoh", "Ricoh"),
        ("Samsung", "Samsung"),
        ("Sony", "Sony"),
    ] {
        let maker =
            any(&|tag| tag.group == Group::MakerNotes && tag.location().starts_with(prefix));
        let raw = match module {
            "Canon" => matches!(file_type.as_str(), "CRW" | "CR3"),
            // FLIR records outside maker notes load the same module
            "FLIR" => any(&|tag| tag.group == Group::Flir),
            "Nikon" if file_type == "SRW" => {
                any(&|tag| tag.group == Group::MakerNotes && tag.location() == "PreviewIFD")
            }
            _ => false,
        };
        if maker || raw {
            modules.push(module);
        }
    }
    modules
}

fn file_type_is(output: &Metadata, kind: &str) -> bool {
    output
        .get(&TagSelector::qualified(Group::File, "FileType"))
        .is_some_and(|tag| tag.value() == &Value::from(kind))
}

/// The reference's AvgBitrate tag.
pub(crate) fn bitrate(bytes: u64, seconds: f64) -> Option<Tag> {
    if bytes == 0 || seconds == 0.0 {
        return None;
    }
    let bps = (bytes as f64 * 8.0 / seconds).round();
    let (value, unit) = if bps >= 1e9 {
        (bps / 1e9, "Gbps")
    } else if bps >= 1e6 {
        (bps / 1e6, "Mbps")
    } else if bps >= 1e3 {
        (bps / 1e3, "kbps")
    } else {
        (bps, "bps")
    };
    let value = if value >= 100.0 {
        format!("{value:.0}")
    } else {
        number::general(value, 3)
    };
    let mut tag = Tag::new(Group::Composite, "AvgBitrate", bps.into());
    tag.display = Some(format!("{value} {unit}"));
    Some(tag)
}

/// AvgBitrate, and Rotation from the matrix of the video track.
fn movie_composites(output: &Metadata) -> Vec<(u8, &'static str, Tag)> {
    let movie = |name| output.get(&TagSelector::qualified(Group::QuickTime, name));
    let mut tags = Vec::new();
    if let Some(bytes) = movie("MediaDataSize").and_then(|tag| tag.value().as_u64())
        && let Some(seconds) = movie("Duration").and_then(|tag| tag.value().as_f64())
        && let Some(tag) = bitrate(bytes, seconds)
    {
        tags.push((1, "QuickTime-AvgBitrate", tag));
    }
    let video = output
        .tags
        .iter()
        .find(|tag| tag.name() == "HandlerType" && tag.raw_value() == &Value::from("vide"));
    if let Some(video) = video
        && let Some(matrix) = output
            .tags
            .iter()
            .find(|tag| tag.name() == "MatrixStructure" && tag.location == video.location)
    {
        let matrix = matrix.value().to_string();
        let mut words = matrix
            .split(' ')
            .filter_map(|word| word.parse::<f64>().ok());
        if let (Some(cos), Some(sin)) = (words.next(), words.next()) {
            let degrees = sin.atan2(cos).to_degrees().rem_euclid(360.0);
            let degrees = (degrees * 1000.0 + 0.5).floor() / 1000.0;
            let tag = Tag::new(Group::Composite, "Rotation", degrees.into());
            tags.push((1, "QuickTime-Rotation", tag));
        }
    }
    tags
}

fn get_any<'a>(output: &'a Metadata, name: &str) -> Option<&'a Tag> {
    output.get(&TagSelector::named(name))
}

/// The reference's RedBalance and BlueBalance (RedBlueBalance): the red or
/// blue level over green from the first white balance levels it finds,
/// a maker note's WB_RGGBLevels composite included.
fn balances(output: &Metadata, maker: &[(&'static str, Tag)]) -> Vec<(u8, &'static str, Tag)> {
    // indices of the red, two green and blue levels in each layout
    const LAYOUTS: [(&str, [usize; 4]); 9] = [
        ("WB_RGGBLevels", [0, 1, 2, 3]),
        ("WB_RGBGLevels", [0, 1, 3, 2]),
        ("WB_RBGGLevels", [0, 2, 3, 1]),
        ("WB_GRBGLevels", [1, 0, 3, 2]),
        ("WB_GRGBLevels", [1, 0, 2, 3]),
        ("WB_GBRGLevels", [2, 3, 0, 1]),
        ("WB_RGBLevels", [0, 1, 1, 2]),
        ("WB_GRBLevels", [1, 0, 0, 2]),
        ("WB_RBLevels", [0, 256, 256, 1]),
    ];
    let value = |name: &str| {
        get_any(output, name)
            .or_else(|| {
                maker
                    .iter()
                    .find(|(_, tag)| tag.name() == name)
                    .map(|(_, tag)| tag)
            })
            .map(|tag| tag.value().to_string())
    };
    let balance = |blue: bool| -> Option<f64> {
        for (name, lookup) in LAYOUTS {
            let Some(levels) = value(name).filter(|text| !text.is_empty() && text != "0") else {
                continue;
            };
            let levels: Vec<f64> = levels
                .split_whitespace()
                .map(crate::number::numify)
                .collect();
            if levels.len() < 2 {
                continue;
            }
            let colour = lookup[if blue { 3 } else { 0 }];
            let mut green = lookup[1] as f64;
            if lookup[1] < 4 {
                if levels.len() < 3 {
                    continue;
                }
                green = (levels[lookup[1]] + levels[lookup[2]]) / 2.0;
                if green == 0.0 {
                    continue;
                }
            } else if levels.get(colour).copied().unwrap_or(0.0) < 4.0 {
                // some Nikon cameras scale by 1
                green = 1.0;
            }
            return Some(levels.get(colour).copied().unwrap_or(0.0) / green);
        }
        let level = crate::number::numify(&value(if blue { "WBBlueLevel" } else { "WBRedLevel" })?);
        let green = crate::number::numify(&value("WBGreenLevel")?);
        (level != 0.0 && green != 0.0).then(|| level / green)
    };
    let mut tags = Vec::new();
    for (key, name, blue) in [
        ("Exif-BlueBalance", "BlueBalance", true),
        ("Exif-RedBalance", "RedBalance", false),
    ] {
        if let Some(ratio) = balance(blue) {
            let mut tag = Tag::new(Group::Composite, name, Value::Float(ratio));
            tag.display = Some(crate::number::perl(((ratio * 1e6 + 0.5).trunc()) * 1e-6));
            tags.push((1, key, tag));
        }
    }
    tags
}

/// The reference's XMP composites: the GPS reference letters of XMP-exif
/// coordinates, and the EXIF Flash value from the XMP flash fields.
fn xmp_composites(output: &Metadata) -> Vec<(&'static str, Tag)> {
    let get = |name: &str| {
        output.tags.iter().find(|tag| {
            tag.group == Group::Xmp
                && tag.location.as_deref() == Some("XMP-exif")
                && tag.name() == name
        })
    };
    let mut tags = Vec::new();
    for (key, name, source, [positive, negative], [north, south]) in [
        (
            "XMP-GPSDestLatitudeRef",
            "GPSDestLatitudeRef",
            "GPSDestLatitude",
            ['N', 'S'],
            ["North", "South"],
        ),
        (
            "XMP-GPSDestLongitudeRef",
            "GPSDestLongitudeRef",
            "GPSDestLongitude",
            ['E', 'W'],
            ["East", "West"],
        ),
        (
            "XMP-GPSLatitudeRef",
            "GPSLatitudeRef",
            "GPSLatitude",
            ['N', 'S'],
            ["North", "South"],
        ),
        (
            "XMP-GPSLongitudeRef",
            "GPSLongitudeRef",
            "GPSLongitude",
            ['E', 'W'],
            ["East", "West"],
        ),
    ] {
        let Some(coordinate) = get(source) else {
            continue;
        };
        // a number by its sign, otherwise the last letter in the text
        let letter = match coordinate.value() {
            Value::Float(value) => Some(if *value < 0.0 { negative } else { positive }),
            value => value
                .to_string()
                .chars()
                .rev()
                .find(|char| [positive, negative].contains(char)),
        };
        if let Some(letter) = letter {
            let mut tag = Tag::new(Group::Composite, name, Value::Text(letter.to_string()));
            tag.display = Some(if letter == positive { north } else { south }.into());
            tags.push((key, tag));
        }
    }
    // Fired, Return, Mode, Function and RedEyeMode, flat or as the Flash structure
    let fields = ["Fired", "Return", "Mode", "Function", "RedEyeMode"];
    let structure = output.tags.iter().find_map(|tag| match tag.value() {
        Value::Struct(fields) if tag.group == Group::Xmp && tag.name() == "Flash" => Some(fields),
        _ => None,
    });
    let values: Vec<Option<String>> = fields
        .iter()
        .map(|field| match structure {
            Some(structure) => structure
                .iter()
                .find(|(name, _)| name == field)
                .map(|(_, value)| value.to_string()),
            None => get(&format!("Flash{field}")).map(|tag| tag.value().to_string()),
        })
        .collect();
    if structure.is_some() || values.iter().any(Option::is_some) {
        let truth = |value: &Option<String>| {
            value
                .as_deref()
                .is_some_and(|text| text.eq_ignore_ascii_case("true"))
        };
        let number = |value: &Option<String>| {
            value
                .as_deref()
                .and_then(to_float)
                .map_or(0, |value| value as u64)
        };
        let flash = u64::from(truth(&values[0]))
            | number(&values[1]) << 1
            | number(&values[2]) << 3
            | u64::from(truth(&values[3])) << 5
            | u64::from(truth(&values[4])) << 6;
        let mut tag = Tag::new(Group::Composite, "Flash", Value::Unsigned(flash));
        tag.display = super::print::display(
            false,
            0x9209,
            "Flash",
            &Value::Unsigned(flash),
            crate::ByteOrder::Big,
        );
        tags.push(("XMP-Flash", tag));
    }
    tags
}

fn contains_lens_spec(text: &str) -> bool {
    text.contains("mm")
        || text
            .as_bytes()
            .windows(3)
            .any(|w| w[0].is_ascii_digit() && w[1] == b'/' && w[2] == b'F')
}

fn format_lens_id_2(value: &str) -> String {
    use regex::Regex;
    use std::sync::LazyLock;

    static SLASH_F: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(\d)/F").expect("lens slash F"));
    static MM_F: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"mmF").expect("lens mmF"));
    static DIGIT_MM: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(\d) mm").expect("lens digit mm"));
    static DASH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r" - ").expect("lens range dash"));

    let s = SLASH_F.replace(value, "${1}mm F");
    let s = MM_F.replace(&s, "mm F");
    let s = DIGIT_MM.replace(&s, "${1}mm");
    DASH.replace(&s, "-").into_owned()
}

/// ExifTool's `LensID-2` composite fallback from `LensModel` or `Lens`.
fn lens_id_fallback(output: &Metadata) -> Option<Tag> {
    let has_aux_lens_id = output.tags.iter().any(|tag| {
        tag.group == Group::Xmp
            && tag.location.as_deref() == Some("XMP-aux")
            && tag.name() == "LensID"
    });
    if has_aux_lens_id && output.get(&TagSelector::named("Make")).is_some() {
        return None;
    }
    let raw = [
        output.get(&TagSelector::named("LensModel")),
        output.get(&TagSelector::named("Lens")),
    ]
    .into_iter()
    .flatten()
    .map(|tag| tag.value().to_string())
    .find(|val| contains_lens_spec(val))?;
    let display = format_lens_id_2(&raw);
    let mut tag = Tag::new(Group::Composite, "LensID", Value::Text(raw));
    tag.display = Some(display);
    Some(tag)
}

/// The first number in a value, as the reference's ToFloat finds it.
fn to_float(text: &str) -> Option<f64> {
    let start = text.find(|char: char| char.is_ascii_digit() || matches!(char, '+' | '-' | '.'))?;
    let rest = &text[start..];
    // a sign or point must lead to a digit
    let mut candidate = rest;
    while !candidate.is_empty() {
        if let Ok(number) = candidate.parse::<f64>()
            && candidate.bytes().any(|byte| byte.is_ascii_digit())
            && !candidate.contains(['i', 'n', 'I', 'N'])
        {
            return Some(number);
        }
        candidate = &candidate[..candidate.len() - 1];
    }
    to_float(&rest[1..])
}

/// The highest-priority value of a tag in any group, as a number.
fn number_of(output: &Metadata, name: &str) -> Option<f64> {
    output
        .get(&TagSelector::named(name))
        .and_then(|tag| to_float(&tag.value().to_string()))
}

/// The reference's CalcScaleFactor35efl: the 35 mm focal length ratio, or
/// the sensor diagonal from its size or the focal plane resolution.
fn scale_factor(output: &Metadata) -> Option<f64> {
    const NAMES: [&str; 15] = [
        "FocalLength",
        "FocalLengthIn35mmFormat",
        "FocalPlaneDiagonal",
        "SensorSize",
        "FocalPlaneXSize",
        "FocalPlaneYSize",
        "FocalPlaneResolutionUnit",
        "FocalPlaneXResolution",
        "FocalPlaneYResolution",
        "ExifImageWidth",
        "ExifImageHeight",
        "CanonImageWidth",
        "CanonImageHeight",
        "ImageWidth",
        "ImageHeight",
    ];
    // built when any of its inputs exists
    if NAMES
        .iter()
        .all(|name| output.get(&TagSelector::named(*name)).is_none())
    {
        return None;
    }
    let value = |name| number_of(output, name).filter(|value| *value != 0.0);
    if let (Some(focal), Some(film)) = (value("FocalLength"), value("FocalLengthIn35mmFormat")) {
        return Some(film / focal);
    }
    let mut diagonal = value("FocalPlaneDiagonal");
    if output
        .get(&TagSelector::named("Make"))
        .is_some_and(|make| make.value().to_string() == "Canon")
        && let Some(canon) = canon_sensor_diagonal(output)
    {
        diagonal = Some(canon);
    }
    if diagonal.is_none() {
        let sensor = output
            .get(&TagSelector::named("SensorSize"))
            .map(|tag| tag.value().to_string());
        let second = sensor.as_deref().and_then(|text| {
            let last = text.rsplit(' ').next()?;
            text.contains(' ').then(|| to_float(last)).flatten()
        });
        if let (Some(width), Some(height)) = (value("SensorSize"), second) {
            diagonal = Some(width.hypot(height));
        } else if let (Some(x), Some(y)) = (value("FocalPlaneXSize"), value("FocalPlaneYSize")) {
            // the sizes are unreliable, so only a usual aspect ratio counts
            let ratio = x / y;
            if (ratio - 1.3333).abs() < 0.1 || (ratio - 1.5).abs() < 0.1 {
                diagonal = Some(x.hypot(y));
            }
        }
    }
    let diagonal = match diagonal {
        Some(diagonal) => diagonal,
        None => {
            let units = match value("FocalPlaneResolutionUnit").map(|unit| unit as i64) {
                Some(3) => 10.0,
                Some(4) => 1.0,
                Some(5) => 0.001,
                _ => 25.4,
            };
            let x = value("FocalPlaneXResolution")?;
            let y = value("FocalPlaneYResolution").unwrap_or(x);
            let (width, height) = [
                ("ExifImageWidth", "ExifImageHeight"),
                ("CanonImageWidth", "CanonImageHeight"),
                ("ImageWidth", "ImageHeight"),
            ]
            .into_iter()
            .filter_map(|(w, h)| Some((value(w)?, value(h)?)))
            .find(|(w, h)| (0.5..2.0).contains(&(w / h)) && w / h != 0.5)?;
            let w = width * units / x;
            let h = height * units / y;
            let diagonal = (w * w + h * h).sqrt();
            if !(diagonal > 1.0 && diagonal < 100.0) {
                return None;
            }
            diagonal
        }
    };
    Some((36f64 * 36.0 + 24.0 * 24.0).sqrt() / diagonal)
}

/// The reference's Canon CalcSensorDiag: most Canon cameras store the
/// sensor size in inches * 1000 in the focal plane resolution denominators.
fn canon_sensor_diagonal(output: &Metadata) -> Option<f64> {
    let rational = |name| match output.get(&TagSelector::named(name))?.raw_value() {
        Value::Rational(value) => Some((value.numerator, value.denominator)),
        _ => None,
    };
    let (x, x_size) = rational("FocalPlaneXResolution")?;
    let (y, y_size) = rational("FocalPlaneYResolution")?;
    (x % 1000 == 0
        && y % 1000 == 0
        && x >= 640_000
        && y >= 480_000
        && x < 10_000_000
        && y < 10_000_000
        && (61..1500).contains(&x_size)
        && (61..1000).contains(&y_size)
        && x_size != y_size)
        .then(|| {
            let x = x_size as f64;
            let y = y_size as f64;
            (x * x + y * y).sqrt() * 0.0254
        })
}

/// The reference's GPSAltitude composite, from GPS or else XMP, with the
/// height cut (not rounded) to tenths.
fn gps_altitude(output: &Metadata) -> Option<Tag> {
    let pair = |group| {
        let get = |name| output.get(&TagSelector::qualified(group, name));
        (get("GPSAltitude"), get("GPSAltitudeRef"))
    };
    let (gps, xmp) = (pair(Group::Gps), pair(Group::Xmp));
    // built only with a reference, from the first source with a number
    if gps.1.is_none() && xmp.1.is_none() {
        return None;
    }
    let (altitude, reference) = [gps, xmp].into_iter().find_map(|(altitude, reference)| {
        let altitude = altitude.and_then(|tag| tag.value().as_f64())?;
        Some((altitude, reference?))
    })?;
    let below = reference.value().as_f64().is_some_and(|value| value != 0.0);
    let value = if below { -altitude.abs() } else { altitude };
    let cut = |value: f64| crate::number::perl((value * 10.0).trunc() / 10.0);
    let printed = reference.display_value();
    let display = if printed.contains("Sea") {
        format!("{} m {printed}", cut(altitude))
    } else {
        let shown = cut(value);
        match shown.strip_prefix('-') {
            Some(shown) => format!("{shown} m Below Sea Level"),
            None => format!("{shown} m Above Sea Level"),
        }
    };
    let mut tag = Tag::new(Group::Composite, "GPSAltitude", Value::Float(value));
    tag.display = Some(display);
    Some(tag)
}

/// The reference's derived optics composites, which all wait for
/// ScaleFactor35efl or ShutterSpeed, in its key order.
fn optics(
    output: &Metadata,
    scale: Option<f64>,
    aperture: Option<f64>,
    shutter: Option<f64>,
    maker_iso: Option<f64>,
) -> Vec<(&'static str, Tag)> {
    let group = Group::Composite;
    let exists = |name| output.get(&TagSelector::named(name)).is_some();
    let value = |name| number_of(output, name);
    let focal = value("FocalLength");
    let mut tags = Vec::new();
    let circle = scale.map(|scale| (24f64 * 24.0 + 36.0 * 36.0).sqrt() / (scale * 1440.0));
    if let Some(circle) = circle {
        let mut tag = Tag::new(group, "CircleOfConfusion", Value::Float(circle));
        tag.display = Some(format!("{circle:.3} mm"));
        tags.push(("Exif-CircleOfConfusion", tag));
    }
    let truthy = |value: Option<f64>| value.filter(|value| *value != 0.0);
    if exists("FocalLength")
        && aperture.is_some()
        && let Some(circle) = circle
    {
        let focus = value("FocusDistance");
        let distance = match focus {
            Some(distance) => Some(if distance == 0.0 { 1e10 } else { distance }),
            None => truthy(value("SubjectDistance"))
                .or_else(|| truthy(value("ObjectDistance")))
                .or_else(|| value("ApproximateFocusDistance"))
                .or_else(|| {
                    Some((value("FocusDistanceLower")? + value("FocusDistanceUpper")?) / 2.0)
                }),
        };
        if let Some(distance) = distance {
            let near_far = match truthy(focal) {
                Some(focal) if circle != 0.0 => {
                    let t = aperture.unwrap_or_default() * circle * (distance * 1000.0 - focal)
                        / (focal * focal);
                    let far = distance / (1.0 - t);
                    vec![distance / (1.0 + t), if far < 0.0 { 0.0 } else { far }]
                }
                _ => vec![0.0],
            };
            let display = match near_far.as_slice() {
                [near, far] if *far != 0.0 => {
                    let depth = far - near;
                    let precision = if depth > 0.0 && depth < 0.02 { 3 } else { 2 };
                    format!("{depth:.precision$} m ({near:.precision$} - {far:.precision$} m)")
                }
                [near, ..] => format!("inf ({near:.2} m - inf)"),
                [] => unreachable!(),
            };
            let joined = near_far
                .iter()
                .map(|v| crate::number::perl(*v))
                .collect::<Vec<_>>()
                .join(" ");
            let mut tag = Tag::new(group, "DOF", Value::Text(joined));
            tag.display = Some(display);
            tags.push(("Exif-DOF", tag));
        }
    }
    let perl_float = |value: f64| crate::number::perl(value).parse::<f64>().unwrap_or(value);
    let rounded_scale = scale.map(perl_float);
    if let (Some(focal), Some(scale)) = (truthy(focal), rounded_scale.filter(|scale| *scale != 0.0))
    {
        let focus = truthy(value("FocusDistance"));
        let mut correction = 1.0;
        if let Some(focus) = focus {
            let distance = 1000.0 * focus - focal;
            if distance > 0.0 {
                correction += focal / distance;
            }
        }
        let half = 36f64.atan2(2.0 * focal * scale * correction);
        // the reference divides by 3.14159, not by pi
        let mut fov = vec![half * 360.0 / (314_159.0 / 100_000.0)];
        if let Some(focus) = focus.filter(|focus| *focus > 0.0 && *focus < 10000.0) {
            fov.push(2.0 * focus * half.sin() / half.cos());
        }
        let mut display = format!("{:.1} deg", fov[0]);
        if let Some(width) = fov.get(1).filter(|width| **width != 0.0) {
            display.push_str(&format!(" ({width:.2} m)"));
        }
        let joined = fov
            .iter()
            .map(|v| crate::number::perl(*v))
            .collect::<Vec<_>>()
            .join(" ");
        let mut tag = Tag::new(group, "FOV", Value::Text(joined));
        tag.display = Some(display);
        tags.push(("Exif-FOV", tag));
    }
    if exists("FocalLength") {
        let focal = focal.map(perl_float).unwrap_or_default();
        // alignment: ExifTool's ToFloat coerces numeric inputs through Perl's default %.15g string form.
        let equivalent = focal * truthy(rounded_scale).unwrap_or(1.0);
        let mut tag = Tag::new(group, "FocalLength35efl", Value::Float(equivalent));
        tag.display = Some(if truthy(rounded_scale).is_some() {
            format!("{focal:.1} mm (35 mm equivalent: {equivalent:.1} mm)")
        } else {
            format!("{equivalent:.1} mm")
        });
        tags.push(("Exif-FocalLength35efl", tag));
    }
    if exists("FocalLength")
        && aperture.is_some()
        && let Some(circle) = circle
    {
        // alignment: ExifTool's HyperfocalDistance runs ToFloat on aperture and CircleOfConfusion.
        let distance = match (
            truthy(aperture.map(perl_float)),
            truthy(Some(perl_float(circle))),
        ) {
            (Some(aperture), Some(circle)) => {
                let focal = focal.map(perl_float).unwrap_or_default();
                Value::Float(focal * focal / (aperture * circle * 1000.0))
            }
            _ => Value::Text("inf".into()),
        };
        let mut tag = Tag::new(group, "HyperfocalDistance", distance.clone());
        tag.display = Some(match distance {
            Value::Float(metres) => format!("{metres:.2} m"),
            _ => "inf m".into(),
        });
        tags.push(("Exif-HyperfocalDistance", tag));
    }
    // LightValue = log2(N^2 * 100 / (t * ISO)), each a positive number. A
    // list ISO (XMP's Seq) is an array to the structured reference, whose
    // CalculateLV then reads the 0 of `ARRAY(0x...)` and gives no value
    let iso = match output
        .get(&TagSelector::named("ISO"))
        .filter(|tag| tag.name() == "ISO")
    {
        // a maker note's list, as Nikon's `0 200`, has its own print
        Some(tag) if tag.group == Group::Xmp && matches!(tag.value(), Value::List(_)) => None,
        Some(tag) => to_float(&tag.display_value()).or(maker_iso),
        None => maker_iso,
    };
    if let (Some(aperture), Some(shutter), Some(iso)) = (aperture, shutter, iso)
        && aperture > 0.0
        && shutter > 0.0
        && iso > 0.0
    {
        // the reference divides natural logarithms, not log2
        let light = (aperture * aperture * 100.0 / (shutter * iso)).ln() / std::f64::consts::LN_2;
        let mut tag = Tag::new(group, "LightValue", Value::Float(light));
        tag.display = Some(format!("{light:.1}"));
        tags.push(("Exif-LightValue", tag));
    }
    tags
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sub_sec_dates_follow_the_reference() {
        let some = |text: &str| Some(text.to_owned());
        let date = "2004:06:09 16:02:35";
        assert_eq!(
            sub_sec_date(date, some("00"), None).as_deref(),
            Some("2004:06:09 16:02:35.00")
        );
        assert_eq!(
            sub_sec_date(date, some("5"), some("+9:00")).as_deref(),
            Some("2004:06:09 16:02:35.5+09:00")
        );
        // a fraction or zone already present is kept
        assert_eq!(sub_sec_date("2004:06:09 16:02:35.1", some("7"), None), None);
        assert_eq!(
            sub_sec_date("2004:06:09 16:02:35+01:00", None, some("+02:00")),
            None
        );
        assert_eq!(sub_sec_date(date, some("  "), None), None);
    }

    #[test]
    fn decodes_exif_text_headers_as_the_reference() {
        // every expected value is what ExifTool 13.55 reads from the same bytes
        let big = |header: &[u8], body: &[u8]| comment(&[header, body].concat(), ByteOrder::Big);
        let jis = b"JIS\0\0\0\0\0";
        let text = |value: &str| (Some(value.to_owned()), true);
        // JIS X 0208 in the EXIF order, or the other when it maps better
        assert_eq!(
            big(jis, &[0x30, 0x24, 0x3b, 0x7a, 0, 0]),
            text("\u{963f}\u{5b57}")
        );
        assert_eq!(
            big(jis, &[0x24, 0x30, 0x7a, 0x3b, 0, 0]),
            text("\u{963f}\u{5b57}")
        );
        // unmapped codes stay as characters and a NUL ends the text
        let unmapped = [0x30, 0x24, 0x7f, 0x7f, 0x00, 0x41, 0, 0, 0x3b, 0x7a];
        assert_eq!(big(jis, &unmapped), text("\u{963f}\u{7f7f}A"));
        // a trailing odd byte is dropped
        assert_eq!(big(b"JIS     ", &[0x30, 0x24, 0x30]), text("\u{963f}"));
        // UTF-16 without a mark in the order whose high bytes vary less
        let little: Vec<u8> = "hello".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(big(b"UNICODE\0", &little), text("hello"));
        // an unknown header keeps the whole value and is reported
        assert_eq!(
            big(b"XYZ\0\0\0\0\0", b"hi  "),
            (Some("XYZ\0\0\0\0\0hi".to_owned()), false)
        );
    }
}
