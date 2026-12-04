use super::field::text;
use crate::{ByteOrder, Group, Metadata, Tag, TagId, TagSelector, Value};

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
        (Group::Gps, 1 | 3 | 19 | 21) => {
            if let Value::Text(value) = &tag.raw {
                tag.display = Some(
                    match value.as_str() {
                        "N" => "North",
                        "S" => "South",
                        "E" => "East",
                        "W" => "West",
                        _ => return None,
                    }
                    .into(),
                );
            }
        }
        (Group::Gps, 2 | 4 | 20 | 22) => {
            if let Some([degrees, minutes, seconds]) = triple(&tag.raw) {
                let value = degrees + minutes / 60.0 + seconds / 3600.0;
                tag.converted = Some(Value::Float(value));
                tag.display = Some(dms(value));
            }
        }
        (Group::Gps, 7) => {
            if let Some([hours, minutes, seconds]) = triple(&tag.raw) {
                let seconds = if seconds.fract() == 0.0 {
                    format!("{seconds:02.0}")
                } else {
                    let rendered = format!("{seconds:09.6}");
                    rendered.trim_end_matches('0').to_string()
                };
                tag.converted = Some(format!("{hours:02.0}:{minutes:02.0}:{seconds}").into());
            }
        }
        (Group::Gps, 27 | 28) | (Group::ExifIfd, 0x9286) => {
            if let Value::Bytes(bytes) = &tag.raw {
                let (text, valid) = comment(bytes, order);
                if !valid {
                    warning = Some(format!("Invalid EXIF text encoding for {}", tag.name));
                }
                tag.converted = text.map(Value::from);
            }
        }
        (Group::InteropIfd, 2) | (Group::ExifIfd, 0x9000 | 0xa000) => {
            if let Value::Bytes(bytes) = &tag.raw {
                tag.converted = Some(text(bytes).into());
            }
        }
        (Group::ExifIfd, 0x9101) => {
            if let Value::Bytes(bytes) = &tag.raw {
                let display = bytes
                    .iter()
                    .map(|byte| match byte {
                        0 => "-",
                        1 => "Y",
                        2 => "Cb",
                        3 => "Cr",
                        4 => "R",
                        5 => "G",
                        6 => "B",
                        _ => "?",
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
        (Group::ExifIfd, 0x9201 | 0x9202 | 0x9205) => {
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
                    exposure(converted)
                } else {
                    format!("{converted:.1}")
                });
            }
        }
        (Group::ExifIfd, 0x829a | 0x829d | 0x9204 | 0x920a) => {
            if let Some(value) = tag.raw.as_f64() {
                tag.display = Some(match id {
                    0x829a => exposure(value),
                    0x829d => {
                        let mut rounded = format!("{value:.2}");
                        if rounded.ends_with('0') {
                            rounded.pop();
                        }
                        rounded
                    }
                    0x9204 => format!("{value:.2}")
                        .trim_end_matches('0')
                        .trim_end_matches('.')
                        .into(),
                    _ => format!("{value:.1} mm"),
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
        (Group::InteropIfd, 1) => {
            if let Value::Text(index) = &tag.raw {
                tag.display = match index.as_str() {
                    "R98" => Some("R98 - DCF basic file (sRGB)".into()),
                    "R03" => Some("R03 - DCF option file (Adobe RGB)".into()),
                    "THM" => Some("THM - DCF thumbnail file".into()),
                    _ => None,
                };
            }
        }
        (Group::ExifIfd, 0xa405) => tag.display = Some(format!("{} mm", tag.raw)),
        // the reference trims trailing blanks from Make, Model and Software
        (Group::Ifd0 | Group::Ifd1, 0x010f | 0x0110 | 0x0131) => {
            if let Value::Text(text) = &tag.raw {
                tag.raw = Value::Text(text.trim_end().to_owned());
            }
        }
        // and the spaces before the NUL that ends Copyright's photographer
        // shortcut: the text stops at the first NUL, so an editor's notice
        // after it is lost; read the whole field when a fixture has one
        (Group::Ifd0, 0x8298) => {
            if let Value::Text(text) = &tag.raw {
                tag.raw = Value::Text(text.trim_end_matches(' ').to_owned());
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
        _ => {
            if let Some(number) = tag.raw.as_u64() {
                tag.display = label(group, id, number);
            }
        }
    }
    if tag.converted.is_none() {
        tag.converted = rational_values(&tag.raw);
    }
    warning
}

fn rational_number(value: f64) -> f64 {
    // The reference rounds the decoded TIFF fraction before tag-specific conversion.
    if value.is_finite() {
        format!("{value:.9e}").parse().unwrap_or(value)
    } else {
        value
    }
}

fn rational_values(raw: &Value) -> Option<Value> {
    match raw {
        // the reference's ReadValue spells a zero denominator out
        Value::Rational(value) if value.as_f64().is_nan() => Some(Value::Text("undef".into())),
        Value::Rational(value) if value.as_f64().is_infinite() => Some(Value::Text(
            if value.as_f64() < 0.0 { "-inf" } else { "inf" }.into(),
        )),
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
    let Some((id, rest)) = bytes.split_at_checked(8) else {
        return (None, true);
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
            (bytes_text(bytes), false)
        };
    (Some(text.trim_end_matches(' ').to_owned()), valid)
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

/// Bytes as UTF-8 when they are, otherwise as Latin-1, keeping NULs.
fn bytes_text(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(_) => bytes.iter().copied().map(char::from).collect(),
    }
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

fn exposure(seconds: f64) -> String {
    if seconds > 0.0 && seconds < 0.5 {
        format!("1/{:.0}", seconds.recip())
    } else {
        let rendered = format!("{seconds:.3}");
        rendered.trim_end_matches('0').trim_end_matches('.').into()
    }
}

fn label(group: Group, id: u16, value: u64) -> Option<String> {
    let label = match (group, id) {
        (Group::Ifd0 | Group::Ifd1, 0x00fe) => lookup(
            value,
            &[
                (0, "Full-resolution image"),
                (1, "Reduced-resolution image"),
                (2, "Single page of multi-page image"),
                (3, "Single page of multi-page reduced-resolution image"),
                (4, "Transparency mask"),
                (5, "Transparency mask of reduced-resolution image"),
                (6, "Transparency mask of multi-page image"),
                (
                    7,
                    "Transparency mask of reduced-resolution multi-page image",
                ),
                (8, "Depth map"),
                (9, "Depth map of reduced-resolution image"),
                (16, "Enhanced image data"),
                (0x10001, "Alternate reduced-resolution image"),
                (0x10004, "Semantic Mask"),
                (0xffffffff, "invalid"),
            ],
        ),
        (Group::Ifd0 | Group::Ifd1, 0x0106) => lookup(
            value,
            &[
                (0, "WhiteIsZero"),
                (1, "BlackIsZero"),
                (2, "RGB"),
                (3, "RGB Palette"),
                (4, "Transparency Mask"),
                (5, "CMYK"),
                (6, "YCbCr"),
                (8, "CIELab"),
                (9, "ICCLab"),
                (10, "ITULab"),
                (32803, "Color Filter Array"),
                (32844, "Pixar LogL"),
                (32845, "Pixar LogLuv"),
                (32892, "Sequential Color Filter"),
                (34892, "Linear Raw"),
                (51177, "Depth Map"),
                (52527, "Semantic Mask"),
            ],
        ),
        (Group::Ifd0 | Group::Ifd1, 0x011c) => lookup(value, &[(1, "Chunky"), (2, "Planar")]),
        (Group::Ifd0 | Group::Ifd1, 0x013d) => lookup(
            value,
            &[
                (1, "None"),
                (2, "Horizontal differencing"),
                (3, "Floating point"),
                (34892, "Horizontal difference X2"),
                (34893, "Horizontal difference X4"),
                (34894, "Floating point X2"),
                (34895, "Floating point X4"),
            ],
        ),
        (Group::Ifd0 | Group::Ifd1, 0x0103) => lookup(
            value,
            &[
                (1, "Uncompressed"),
                (2, "CCITT 1D"),
                (3, "T4/Group 3 Fax"),
                (4, "T6/Group 4 Fax"),
                (5, "LZW"),
                (6, "JPEG (old-style)"),
                (7, "JPEG"),
                (8, "Adobe Deflate"),
                (9, "JBIG B&W or VC-5"),
                (10, "JBIG Color"),
                (99, "JPEG"),
                (262, "Kodak 262"),
                (32766, "NeXt or Sony ARW Compressed 2"),
                (32767, "Sony ARW Compressed"),
                (32769, "Packed RAW"),
                (32770, "Samsung SRW Compressed"),
                (32771, "CCIRLEW"),
                (32772, "Samsung SRW Compressed 2"),
                (32773, "PackBits"),
                (32809, "Thunderscan"),
                (32867, "Kodak KDC Compressed"),
                (32895, "IT8CTPAD"),
                (32896, "IT8LW"),
                (32897, "IT8MP"),
                (32898, "IT8BL"),
                (32908, "PixarFilm"),
                (32909, "PixarLog"),
                (32946, "Deflate"),
                (32947, "DCS"),
                (33003, "Aperio JPEG 2000 YCbCr"),
                (33005, "Aperio JPEG 2000 RGB"),
                (34661, "JBIG"),
                (34676, "SGILog"),
                (34677, "SGILog24"),
                (34712, "JPEG 2000"),
                (34713, "Nikon NEF Compressed"),
                (34715, "JBIG2 TIFF FX"),
                (34718, "Microsoft Document Imaging (MDI) Binary Level Codec"),
                (
                    34719,
                    "Microsoft Document Imaging (MDI) Progressive Transform Codec",
                ),
                (34720, "Microsoft Document Imaging (MDI) Vector"),
                (34887, "ESRI Lerc"),
                (34892, "Lossy JPEG"),
                (34925, "LZMA2"),
                (34926, "Zstd (old)"),
                (34927, "WebP (old)"),
                (34933, "PNG"),
                (34934, "JPEG XR"),
                (50000, "Zstd"),
                (50001, "WebP"),
                (50002, "JPEG XL (old)"),
                (52546, "JPEG XL"),
                (65000, "Kodak DCR Compressed"),
                (65535, "Pentax PEF Compressed"),
            ],
        ),
        (Group::Ifd0 | Group::Ifd1, 0x0112) => lookup(
            value,
            &[
                (1, "Horizontal (normal)"),
                (2, "Mirror horizontal"),
                (3, "Rotate 180"),
                (4, "Mirror vertical"),
                (5, "Mirror horizontal and rotate 270 CW"),
                (6, "Rotate 90 CW"),
                (7, "Mirror horizontal and rotate 90 CW"),
                (8, "Rotate 270 CW"),
            ],
        ),
        (Group::Ifd0 | Group::Ifd1, 0x0128) | (Group::ExifIfd, 0xa210) => lookup(
            value,
            &[(1, "None"), (2, "inches"), (3, "cm"), (4, "mm"), (5, "um")],
        ),
        (Group::Ifd0 | Group::Ifd1, 0x0213) => lookup(value, &[(1, "Centered"), (2, "Co-sited")]),
        (Group::ExifIfd, 0x8822) => lookup(
            value,
            &[
                (0, "Not Defined"),
                (1, "Manual"),
                (2, "Program AE"),
                (3, "Aperture-priority AE"),
                (4, "Shutter speed priority AE"),
                (5, "Creative (Slow speed)"),
                (6, "Action (High speed)"),
                (7, "Portrait"),
                (8, "Landscape"),
                (9, "Bulb"),
            ],
        ),
        (Group::ExifIfd, 0x9207) => lookup(
            value,
            &[
                (0, "Unknown"),
                (1, "Average"),
                (2, "Center-weighted average"),
                (3, "Spot"),
                (4, "Multi-spot"),
                (5, "Multi-segment"),
                (6, "Partial"),
                (255, "Other"),
            ],
        ),
        (Group::ExifIfd, 0x9208) | (_, 0xc65a | 0xc65b) => lookup(value, LIGHT_SOURCE),
        (_, 0xc617) => lookup(
            value,
            &[
                (1, "Rectangular"),
                (2, "Even columns offset down 1/2 row"),
                (3, "Even columns offset up 1/2 row"),
                (4, "Even rows offset right 1/2 column"),
                (5, "Even rows offset left 1/2 column"),
                (
                    6,
                    "Even rows offset up by 1/2 row, even columns offset left by 1/2 column",
                ),
                (
                    7,
                    "Even rows offset up by 1/2 row, even columns offset right by 1/2 column",
                ),
                (
                    8,
                    "Even rows offset down by 1/2 row, even columns offset left by 1/2 column",
                ),
                (
                    9,
                    "Even rows offset down by 1/2 row, even columns offset right by 1/2 column",
                ),
            ],
        ),
        (Group::ExifIfd, 0x9209) => lookup(
            value,
            &[
                (0, "No Flash"),
                (1, "Fired"),
                (5, "Fired, Return not detected"),
                (7, "Fired, Return detected"),
                (8, "On, Did not fire"),
                (9, "On, Fired"),
                (16, "Off, Did not fire"),
                (24, "Auto, Did not fire"),
                (25, "Auto, Fired"),
                (32, "No flash function"),
                (65, "Fired, Red-eye reduction"),
                (89, "Auto, Fired, Red-eye reduction"),
            ],
        ),
        (Group::ExifIfd, 0xa001) => lookup(
            value,
            &[(1, "sRGB"), (2, "Adobe RGB"), (65535, "Uncalibrated")],
        ),
        (Group::ExifIfd, 0xa217) => lookup(
            value,
            &[
                (1, "Not defined"),
                (2, "One-chip color area"),
                (3, "Two-chip color area"),
                (4, "Three-chip color area"),
                (5, "Color sequential area"),
                (7, "Trilinear"),
                (8, "Color sequential linear"),
            ],
        ),
        (Group::ExifIfd, 0xa401) => lookup(value, &[(0, "Normal"), (1, "Custom")]),
        (Group::ExifIfd, 0xa402) => {
            lookup(value, &[(0, "Auto"), (1, "Manual"), (2, "Auto bracket")])
        }
        (Group::ExifIfd, 0xa403) => lookup(value, &[(0, "Auto"), (1, "Manual")]),
        (Group::ExifIfd, 0xa406) => lookup(
            value,
            &[
                (0, "Standard"),
                (1, "Landscape"),
                (2, "Portrait"),
                (3, "Night"),
            ],
        ),
        (Group::ExifIfd, 0xa408 | 0xa40a) => {
            lookup(value, &[(0, "Normal"), (1, "Soft"), (2, "Hard")])
        }
        (Group::ExifIfd, 0xa409) => lookup(value, &[(0, "Normal"), (1, "Low"), (2, "High")]),
        (Group::ExifIfd, 0xa407) => lookup(
            value,
            &[
                (0, "None"),
                (1, "Low gain up"),
                (2, "High gain up"),
                (3, "Low gain down"),
                (4, "High gain down"),
            ],
        ),
        (Group::ExifIfd, 0xa40c) => lookup(
            value,
            &[(0, "Unknown"), (1, "Macro"), (2, "Close"), (3, "Distant")],
        ),
        (Group::ExifIfd, 0x8830) => lookup(
            value,
            &[
                (0, "Unknown"),
                (1, "Standard Output Sensitivity"),
                (2, "Recommended Exposure Index"),
                (3, "ISO Speed"),
                (
                    4,
                    "Standard Output Sensitivity and Recommended Exposure Index",
                ),
                (5, "Standard Output Sensitivity and ISO Speed"),
                (6, "Recommended Exposure Index and ISO Speed"),
                (
                    7,
                    "Standard Output Sensitivity, Recommended Exposure Index and ISO Speed",
                ),
            ],
        ),
        (Group::Gps, 5) => lookup(value, &[(0, "Above Sea Level"), (1, "Below Sea Level")]),
        _ => return None,
    };
    Some(label.map_or_else(|| format!("Unknown ({value})"), str::to_owned))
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
    // the reference takes these from any group, a maker note's after EXIF's
    let aperture = get(Group::ExifIfd, "FNumber")
        .or_else(|| get(Group::SigmaRaw, "FNumber"))
        .or_else(|| get(Group::MakerNotes, "FNumber"))
        .or_else(|| get(Group::ExifIfd, "ApertureValue"))
        .or_else(|| get(Group::MakerNotes, "ApertureValue"));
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
    // a TIFF file has no File dimensions; the reference then uses IFD0's
    let dimension = |name| {
        get(Group::File, name)
            .or_else(|| get(Group::Riff, name))
            .or_else(|| get(Group::Png, name))
            .or_else(|| get(Group::Mng, name))
            .or_else(|| get(Group::Gimp, name))
            .or_else(|| get(Group::Miff, name))
            .or_else(|| get(Group::Psp, name))
            .or_else(|| get(Group::PhotoCd, name))
            .or_else(|| get(Group::Gif, name))
            .or_else(|| get(Group::Jpeg2000, name))
            .or_else(|| get(Group::QuickTime, name))
            .or_else(|| get(Group::SigmaRaw, name))
            .or_else(|| full(name))
            .or_else(|| get(Group::Ifd0, name))
            .or_else(|| get(Group::MakerNotes, name))
            .and_then(|tag| tag.value().as_u64())
    };
    // Canon and Phase One RAW files give the image size in ExifIFD
    let exif_size = get(Group::File, "FileType")
        .is_some_and(
            |tag| matches!(tag.value(), Value::Text(kind) if kind == "CR2" || kind == "IIQ"),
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
    let shutter = get(Group::ExifIfd, "ExposureTime")
        .or_else(|| get(Group::ExifIfd, "ShutterSpeedValue"))
        .or_else(|| get(Group::Sony, "ExposureTime"))
        .or_else(|| get(Group::SigmaRaw, "ExposureTime"))
        .or_else(|| get(Group::MakerNotes, "ExposureTime"))
        .or_else(|| get(Group::MakerNotes, "ShutterSpeedValue"));
    let coord = |name, reference, negative| {
        let value = as_number(Group::Gps, name)?;
        let text = get(Group::Gps, reference)?;
        let Value::Text(hemisphere) = text.value() else {
            return None;
        };
        let signed = if hemisphere == negative {
            -value
        } else {
            value
        };
        Some((signed, format!("{} {hemisphere}", dms(value))))
    };
    let latitude = coord("GPSLatitude", "GPSLatitudeRef", "S");
    let longitude = coord("GPSLongitude", "GPSLongitudeRef", "W");
    let altitude =
        as_number(Group::Gps, "GPSAltitude").zip(as_number(Group::Gps, "GPSAltitudeRef"));
    let mut tags = Vec::new();
    let group = Group::Composite;
    if let Some(aperture) = aperture {
        let mut tag = Tag::new(group, "Aperture", aperture.value().clone());
        tag.display = Some(
            if aperture.location.as_deref() == Some("KyoceraRaw")
                && let Some(value) = aperture.value().as_f64()
            {
                format!("{value:.1}")
            } else {
                aperture.display_value()
            },
        );
        tags.push(tag);
    }
    let sized = dimensions.map(|(w, h)| {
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
    if panasonic.is_none()
        && let Some(sized) = &sized
    {
        tags.extend(sized.clone());
    }
    if let Some(shutter) = shutter {
        let mut tag = Tag::new(group, "ShutterSpeed", shutter.value().clone());
        tag.display = Some(shutter.display_value());
        tags.push(tag);
    }
    // the reference's SubSec composites, in its alphabetical order: the date with its sub-seconds and
    // time zone, when it has either
    let exif = |name| {
        [Group::ExifIfd, Group::Ifd0, Group::SubIfd, Group::Ifd1]
            .into_iter()
            .find_map(|group| get(group, name))
            .map(|tag| tag.value().to_string())
    };
    for (name, date, sub_sec, offset) in [
        (
            "SubSecCreateDate",
            "CreateDate",
            "SubSecTimeDigitized",
            "OffsetTimeDigitized",
        ),
        (
            "SubSecDateTimeOriginal",
            "DateTimeOriginal",
            "SubSecTimeOriginal",
            "OffsetTimeOriginal",
        ),
        ("SubSecModifyDate", "ModifyDate", "SubSecTime", "OffsetTime"),
    ] {
        if let Some(value) =
            exif(date).and_then(|date| sub_sec_date(&date, exif(sub_sec), exif(offset)))
        {
            tags.push(Tag::new(group, name, value.into()));
        }
    }
    tags.extend(thumbnails);
    for (name, coordinate) in [("GPSLatitude", &latitude), ("GPSLongitude", &longitude)] {
        if let Some((value, display)) = coordinate {
            let mut tag = Tag::new(group, name, Value::Float(*value));
            tag.display = Some(display.clone());
            tags.push(tag);
        }
    }
    if let Some((value, reference)) = altitude {
        let below = reference == 1.0;
        let mut tag = Tag::new(
            group,
            "GPSAltitude",
            Value::Float(if below { -value } else { value }),
        );
        tag.display = Some(format!(
            "{value:.1} m {} Sea Level",
            if below { "Below" } else { "Above" }
        ));
        tags.push(tag);
    }
    if let (Some((lat, lat_display)), Some((lon, lon_display))) = (latitude, longitude) {
        let mut tag = Tag::new(
            group,
            "GPSPosition",
            Value::List(vec![Value::Float(lat), Value::Float(lon)]),
        );
        tag.display = Some(format!("{lat_display}, {lon_display}"));
        tags.push(tag);
    }
    output.tags.extend(tags);
    crate::makernotes::composites(output);
    if let (Some((w, h)), Some(sized)) = (panasonic, sized) {
        output.tags.extend([
            Tag::new(group, "ImageHeight", Value::Unsigned(h)),
            Tag::new(group, "ImageWidth", Value::Unsigned(w)),
        ]);
        output.tags.extend(sized);
    }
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
