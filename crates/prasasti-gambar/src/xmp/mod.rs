//! XMP packets, independent of the carrier: decoding, the RDF walk and the
//! reference's tag naming.

mod catalog;
mod parse;
mod write;

use std::collections::HashMap;
use std::fmt::Write;
use std::sync::{LazyLock, OnceLock};

use regex::Regex;

use crate::{Group, Metadata, Tag, Value};

use self::parse::{Event, Parser, Property};

pub(crate) use write::{
    Carrier, apply, empty_in_place, empty_packet, format_date, shadows, writes,
};

/// The `x:xmptk` value a rewrite writes.
pub(crate) fn toolkit(options: &crate::WriteOptions) -> String {
    options
        .xmp_toolkit
        .clone()
        .unwrap_or_else(|| format!("prasasti-gambar {}", env!("CARGO_PKG_VERSION")))
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Str,
    Date,
    Rational,
    Integer,
    Real,
    Boolean,
    LangAlt,
}

#[derive(Clone, Copy, PartialEq)]
enum List {
    Single,
    Bag,
    Seq,
}

/// The tag's value conversion.
#[derive(Clone, Copy, PartialEq)]
enum Convert {
    Plain,
    /// Strips the PLUS vocabulary URI.
    Vocabulary,
    Base64,
    /// Kept as written but shown as binary data.
    Binary,
    XmpDate,
    ExifTime,
    NoSlash,
    /// APEX shutter speed to seconds.
    Shutter,
    /// APEX aperture to an f-number.
    Aperture,
    /// Four rationals as numbers, `inf` or `undef`.
    RationalList,
    /// `ConvertUnixTime` of seconds, in UTC.
    UnixTime,
    /// `ConvertUnixTime` of milliseconds with three decimals in the local
    /// zone, which is UTC here as elsewhere in this crate.
    UnixMillis,
    /// `ToDegrees` with the sign of an S or W reference.
    Degrees,
    PdfDate,
    /// 0xffffffff, as some software writes, is the EXIF 0xffff.
    ColorSpace,
    /// Base64 of a little-endian double.
    Base64Double,
    /// Base64 of three little-endian doubles: degrees, minutes, seconds.
    Base64Degrees,
    /// Base64 bytes joined with dots.
    Base64Bytes,
    /// Base64 of a little-endian 32-bit number.
    Base64Long,
}

/// The tag's print conversion when it is code rather than a table.
#[derive(Clone, Copy, PartialEq)]
enum Print {
    Same,
    Meters,
    MetersOrInf,
    Fixed1,
    Fixed2,
    Millimeters,
    Fixed1Mm,
    Prefs,
    ExposureTime,
    LensInfo,
    MediaSummary,
    /// A lookup whose unlisted values print as themselves (an `OTHER` sub
    /// that returns its value).
    PassOther,
    /// `ToDMS` without a reference, then with the N or E one (S or W when
    /// negative).
    Dms,
    DmsNorth,
    DmsEast,
    Fraction,
    FNumber,
    /// An integer printed as its four characters when they are word
    /// characters.
    FourCc,
    /// An integer's four bytes joined with dots.
    PackedVersion,
}

/// A value as Perl reads it as a number: its leading number, or zero.
fn numeric(value: &Value) -> f64 {
    static LEADING: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^\s*[+-]?(?:\d+\.?\d*|\.\d+)(?:[eE][+-]?\d+)?").expect("number pattern")
    });
    value.as_f64().unwrap_or_else(|| {
        let text = value.to_string();
        LEADING
            .find(&text)
            .and_then(|found| found.as_str().trim().parse().ok())
            .unwrap_or(0.0)
    })
}

fn le_double(bytes: &[u8], at: usize) -> Option<f64> {
    Some(f64::from_le_bytes(bytes.get(at..at + 8)?.try_into().ok()?))
}

/// The four bytes of `pack("N", $val)` for an integer (`IsInt`).
fn packed(text: &str) -> Option<[u8; 4]> {
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // pack keeps the low 32 bits
    let number: i64 = text.parse().ok()?;
    Some((number as u32).to_be_bytes())
}

/// The reference's `ConvertUnixTime` with `decimals` places and a zone.
fn unix_time(time: f64, decimals: usize, zone: &str) -> String {
    if time == 0.0 {
        return "0000:00:00 00:00:00".into();
    }
    let mut whole = time.floor();
    let fraction = format!("{:.decimals$}", time - whole);
    // the digit before the point carries into the seconds
    let (carry, rest) = fraction.split_at(1);
    if carry == "1" {
        whole += 1.0;
    }
    format!("{}{rest}{zone}", crate::number::unix_time(whole))
}

/// The reference's `ToDegrees` with the sign taken from an S or W
/// reference; empty for `inf`, `undef` or no number.
fn to_degrees(text: &str) -> Value {
    static INVALID: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\b(?:inf|undef)\b").expect("invalid pattern"));
    static NUMBER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:[Ee][+-]\d+)?").expect("number pattern")
    });
    static SOUTH_WEST: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)[^A-Z](?:S(?:outh)?|W(?:est)?)\s*$").expect("reference pattern")
    });
    if INVALID.is_match(text) {
        return Value::Text(String::new());
    }
    let parts: Vec<f64> = NUMBER
        .find_iter(text)
        .take(3)
        .filter_map(|found| found.as_str().parse().ok())
        .collect();
    let Some(&degrees) = parts.first() else {
        return Value::Text(String::new());
    };
    let part = |at: usize| parts.get(at).copied().unwrap_or(0.0);
    let value = degrees + (part(1) + part(2) / 60.0) / 60.0;
    Value::Float(if SOUTH_WEST.is_match(text) {
        -value
    } else {
        value
    })
}

/// The reference's `ToDMS` print conversion, with the reference letters for
/// a positive and a negative value.
fn to_dms(value: &Value, reference: Option<(char, char)>) -> String {
    let text = value.to_string();
    if text.is_empty() {
        return text;
    }
    let mut number = numeric(value);
    let suffix = match reference {
        Some((_, negative)) if number < 0.0 => {
            number = -number;
            format!(" {negative}")
        }
        Some((positive, _)) => format!(" {positive}"),
        None => {
            number = number.abs();
            String::new()
        }
    };
    let mut degrees = number.trunc();
    let mut minutes = ((number - degrees) * 60.0).trunc();
    let mut seconds = format!("{:.2}", (number - degrees - minutes / 60.0) * 3600.0);
    // round-off: "72 59 60.00" becomes "73 0 0.00"
    let rounded: f64 = seconds.parse().unwrap_or(0.0);
    if rounded >= 60.0 {
        seconds = format!("{:.2}", rounded - 60.0);
        minutes += 1.0;
        if minutes >= 60.0 {
            minutes -= 60.0;
            degrees += 1.0;
        }
    }
    format!(
        "{} deg {}' {seconds}\"{suffix}",
        degrees as i64, minutes as i64
    )
}

/// The reference's `ConvertPDFDate`.
fn pdf_date(text: &str) -> String {
    static DATE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(\d{4})(\d{2})(\d{2})(\d{2})(\d{2})(\d{2})(.*)").expect("PDF date pattern")
    });
    static ZONE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\s*([-+])\s*(\d+)[': ]+(\d*)").expect("PDF zone pattern"));
    const DEFAULT: &str = "00000101000000";
    let mut date = text.strip_prefix("D:").unwrap_or(text).to_owned();
    if date.len() < DEFAULT.len() {
        date.push_str(&DEFAULT[date.len()..]);
    }
    let Some(parts) = DATE.captures(&date) else {
        return date;
    };
    let mut out = format!(
        "{}:{}:{} {}:{}:{}",
        &parts[1], &parts[2], &parts[3], &parts[4], &parts[5], &parts[6]
    );
    let zone = &parts[7];
    // Perl's truth: an empty or "0" zone is ignored
    if !zone.is_empty() && zone != "0" {
        if zone.trim_start().starts_with(['Z', 'z']) {
            out.push('Z');
        } else if let Some(found) = ZONE.captures(zone) {
            let minutes = if found[3].is_empty() { "00" } else { &found[3] };
            write!(out, "{}{}:{minutes}", &found[1], &found[2]).expect("writing to String");
        }
    }
    out
}

/// The reference's `DecodeBase64`, which stops at the first character that
/// is not base64 or white space.
pub(crate) fn decode_base64(text: &str) -> Vec<u8> {
    let mut bits = 0u32;
    let mut count = 0;
    let mut out = Vec::new();
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b' ' | b'\t' | b'\n' | b'\r' | 0x0c => continue,
            _ => break,
        };
        bits = (bits << 6) | u32::from(value);
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
        }
    }
    out
}

/// Binary XML properties may hold a short printable value that the reference
/// treats as text. The legacy compatibility set also includes x, 0 and c.
fn base64_is_binary(data: &[u8]) -> bool {
    data.len() > 100
        || data
            .iter()
            .any(|byte| matches!(byte, 0..=8 | 11 | 14..=31 | b'x' | b'0' | b'c'))
}

fn base64_text(data: &[u8]) -> String {
    let mut text = String::new();
    for chunk in data.utf8_chunks() {
        text.push_str(chunk.valid());
        if !chunk.invalid().is_empty() {
            text.push('?');
        }
    }
    text_value(&text)
}

/// The reference's `ExifTime`.
fn exif_time(value: &str) -> String {
    let mut time = value.replace(' ', ":");
    if time.ends_with('\0') {
        time.pop();
    }
    let bytes = time.as_bytes();
    if bytes.len() >= 6 && bytes[..6].iter().all(u8::is_ascii_digit) {
        time = format!(
            "{}:{}:{}{}",
            &time[..2],
            &time[2..4],
            &time[4..6],
            &time[6..]
        );
    }
    let trimmed = time.trim_end();
    let tail = trimmed.as_bytes();
    if tail.len() >= 5 {
        let zone = &tail[tail.len() - 5..];
        if matches!(zone[0], b'+' | b'-') && zone[1..].iter().all(u8::is_ascii_digit) {
            let at = trimmed.len() - 5;
            time = format!(
                "{}{}:{}",
                &trimmed[..at],
                &trimmed[at..at + 3],
                &trimmed[at + 3..]
            );
        }
    }
    time
}

/// Perl's `sprintf("%.Nf")` of a value that may not be numeric.
fn fixed(value: &Value, decimals: usize) -> String {
    let number = value
        .as_f64()
        .or_else(|| value.to_string().trim().parse().ok())
        .unwrap_or(0.0);
    format!("{number:.decimals$}")
}

fn print(code: Print, value: &Value) -> Option<String> {
    let text = value.to_string();
    Some(match code {
        Print::Same | Print::MediaSummary | Print::PassOther => return None,
        Print::Dms => to_dms(value, None),
        Print::DmsNorth => to_dms(value, Some(('N', 'S'))),
        Print::DmsEast => to_dms(value, Some(('E', 'W'))),
        Print::Fraction => crate::makernotes::print_fraction(numeric(value)),
        Print::FNumber => match value.as_f64().or_else(|| {
            crate::number::is_float(text.trim())
                .then(|| text.trim().parse().ok())
                .flatten()
        }) {
            Some(number) if number > 0.0 && number < 1.0 => format!("{number:.2}"),
            Some(number) if number > 0.0 => format!("{number:.1}"),
            _ => text,
        },
        Print::FourCc => match packed(&text) {
            Some(bytes)
                if bytes
                    .iter()
                    .all(|b| b.is_ascii_alphanumeric() || *b == b'_') =>
            {
                String::from_utf8_lossy(&bytes).into_owned()
            }
            _ => text,
        },
        Print::PackedVersion => match packed(&text) {
            Some(bytes) => bytes.map(|b| b.to_string()).join("."),
            None => text,
        },
        Print::Meters => format!("{text} m"),
        Print::MetersOrInf if matches!(text.as_str(), "inf" | "undef") => text,
        Print::MetersOrInf => format!("{text} m"),
        Print::Fixed1 => fixed(value, 1),
        Print::Fixed2 => fixed(value, 2),
        Print::Millimeters => format!("{text} mm"),
        Print::Fixed1Mm => format!("{} mm", fixed(value, 1)),
        Print::ExposureTime => print_exposure_time(text.parse().ok()?),
        Print::LensInfo => crate::exif::lens_info(&text),
        Print::Prefs => {
            // `s[\s*(\d+):\s*(\d+):\s*(\d+):\s*(\S*)][Tagged:$1, ...]`
            let parts: Vec<&str> = text.splitn(4, ':').collect();
            let number = |part: &str| {
                let part = part.trim_start();
                (!part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
                    .then(|| part.to_owned())
            };
            match parts.as_slice() {
                [a, b, c, rest] => match (number(a), number(b), number(c)) {
                    (Some(a), Some(b), Some(c)) => {
                        let rest = rest.trim_start();
                        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
                        format!(
                            "Tagged:{a}, ColorClass:{b}, Rating:{c}, FrameNum:{}{}",
                            &rest[..end],
                            &rest[end..]
                        )
                    }
                    _ => text,
                },
                _ => text,
            }
        }
    })
}

fn media_summary(text: &str, choices: &[(&str, &str)]) -> String {
    static VERSION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"V0*([0-9]+)([0-9]{2})$").expect("version pattern"));
    static COUNT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"U0*([0-9]+)").expect("usage count pattern"));
    static ITEM: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[0-9][A-Z]{3}").expect("usage item pattern"));
    let text = text.to_uppercase();
    let Some((version, count, code)) = text
        .strip_prefix("|PLUS|")
        .and_then(|rest| rest.split_once('|'))
        .and_then(|(version, rest)| {
            rest.split_once('|')
                .map(|(count, code)| (version, count, code))
        })
    else {
        return text;
    };
    let mut display = format!("PLUS {version}");
    if let Some(parts) = VERSION.captures(version) {
        write!(display, " (LDF Version {}.{})", &parts[1], &parts[2]).expect("writing to String");
    }
    write!(display, " {count}").expect("writing to String");
    if let Some(parts) = COUNT.captures(count) {
        write!(display, " ({} Media Usages:)", &parts[1]).expect("writing to String");
    }
    let cleaned = code.replace(
        |c: char| !(c.is_ascii_uppercase() || c.is_ascii_digit() || c == '|'),
        "",
    );
    for item in ITEM.find_iter(&cleaned).map(|item| item.as_str()) {
        if let Ok(index) = choices.binary_search_by_key(&item, |(key, _)| key) {
            write!(display, " {item} ({})", choices[index].1).expect("writing to String");
        } else if let [b'1', b'I', tens, units] = item.as_bytes() {
            let count = 26 * u16::from(tens - b'A') + u16::from(units - b'A') + 1;
            write!(display, "; {item} ({count} Usage Items:)").expect("writing to String");
        } else if let [b'1', b'U', b'N', number] = item.as_bytes() {
            write!(display, " (Usage Number {})", char::from(*number)).expect("writing to String");
        } else {
            write!(display, " {item}").expect("writing to String");
        }
    }
    display
}

/// (namespace, tag ID, name, kind, list, print table index, value
/// conversion, print conversion, write flags)
type Entry = (
    &'static str,
    &'static str,
    &'static str,
    Kind,
    List,
    u16,
    Convert,
    Print,
    u8,
);

/// Namespace prefixes the reference shortens for its group names.
/// List tags joined into one string before conversion (`RawJoin`).
const RAW_JOIN: &[(&str, &str)] = &[
    ("tiff", "YCbCrSubSampling"),
    ("exifEX", "LensSpecification"),
];

/// Structures whose fields may come from any namespace (`NAMESPACE => undef`).
const VARIABLE_STRUCTS: &[(&str, &str)] = &[
    ("xmpMM", "Pantry"),
    ("iptcExt", "ImageRegion"),
    ("mwg-rs", "RegionsRegionListExtensions"),
];

const SHORT_PREFIXES: &[(&str, &str)] = &[
    ("Iptc4xmpCore", "iptcCore"),
    ("Iptc4xmpExt", "iptcExt"),
    ("photomechanic", "photomech"),
    ("MicrosoftPhoto", "microsoft"),
    ("prismusagerights", "pur"),
    ("GettyImagesGIFT", "getty"),
    ("hdr_metadata", "hdr"),
];

struct Lookup {
    uri2ns: HashMap<&'static str, &'static str>,
    prefixes: HashMap<&'static str, ()>,
    tables: HashMap<&'static str, ()>,
    tags: HashMap<(&'static str, &'static str), usize>,
}

fn lookup() -> &'static Lookup {
    static LOOKUP: OnceLock<Lookup> = OnceLock::new();
    LOOKUP.get_or_init(|| {
        let mut uri2ns: HashMap<_, _> = catalog::NAMESPACES
            .iter()
            .map(|(prefix, uri)| (*uri, *prefix))
            .collect();
        uri2ns.insert("http://ns.exiftool.ca/1.0/", "et");
        Lookup {
            uri2ns,
            prefixes: catalog::NAMESPACES.iter().map(|(p, _)| (*p, ())).collect(),
            tables: catalog::TAGS.iter().map(|tag| (tag.0, ())).collect(),
            tags: catalog::TAGS
                .iter()
                .enumerate()
                .map(|(index, tag)| ((tag.0, tag.1), index))
                .collect(),
        }
    })
}

/// Decodes the Unicode encodings used by XMP packets.
pub(crate) fn decode(data: &[u8]) -> Vec<u8> {
    let (data, width, big) = match data {
        [0, 0, 0xfe, 0xff, rest @ ..] => (rest, 4, true),
        [0xff, 0xfe, 0, 0, rest @ ..] => (rest, 4, false),
        [0xfe, 0xff, rest @ ..] => (rest, 2, true),
        [0xff, 0xfe, rest @ ..] => (rest, 2, false),
        [0, 0, 0, b'<', ..] => (data, 4, true),
        [b'<', 0, 0, 0, ..] => (data, 4, false),
        [0, b'<', 0, ..] => (data, 2, true),
        [b'<', 0, _, 0, ..] => (data, 2, false),
        _ => return data.to_vec(),
    };
    if width == 2 {
        let units: Vec<_> = data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&unit| {
                if big {
                    u16::from_be_bytes(unit)
                } else {
                    u16::from_le_bytes(unit)
                }
            })
            .collect();
        return String::from_utf16_lossy(&units).into_bytes();
    }
    data.as_chunks::<4>()
        .0
        .iter()
        .map(|&unit| {
            if big {
                u32::from_be_bytes(unit)
            } else {
                u32::from_le_bytes(unit)
            }
        })
        .map(|unit| char::from_u32(unit).unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect::<String>()
        .into_bytes()
}

/// One level of a property path: the field name and its list indices.
type Level = (String, Vec<usize>);

/// Path elements that are RDF syntax or ExifTool bookkeeping, not tag names.
fn ignored(prop: &str) -> bool {
    let ns = prop.split_once(':').map_or("", |(ns, _)| ns);
    matches!(ns, "x" | "rdf" | "xmlns" | "xml" | "svg" | "office")
        || matches!(
            prop,
            "et:desc"
                | "et:prt"
                | "et:val"
                | "et:id"
                | "et:tagid"
                | "et:toolkit"
                | "et:table"
                | "et:index"
        )
}

/// The reference's `GetXMPTagID`: the tag ID, the namespace of the first
/// property that contributes to it, and the structure path.
fn tag_id(props: &[String]) -> Option<(String, String, Vec<Level>)> {
    let mut tag: Option<String> = None;
    let mut namespace = None;
    let mut levels: Vec<Level> = Vec::new();
    for prop in props {
        let (ns, name) = prop.split_once(':').unwrap_or(("", prop));
        if ignored(prop) {
            // list indices carry their digit count first, so they sort as text
            if let Some(index) = prop.strip_prefix("rdf:li ")
                && let Some(last) = levels.last_mut()
                && let Some(number) = index.get(1..).and_then(|n| n.parse().ok())
            {
                last.1.push(number);
            }
            // numbered RDF items still count
            let Some(number) = prop.strip_prefix("rdf:").filter(|n| {
                n.len() > 1 && n.starts_with('_') && n[1..].bytes().all(|b| b.is_ascii_digit())
            }) else {
                continue;
            };
            if let Some(tag) = &mut tag {
                tag.push_str(number);
            }
        } else {
            let mut name = name.split(' ').next().unwrap_or_default().to_owned();
            if !name.bytes().any(|byte| byte.is_ascii_lowercase()) {
                let table = SHORT_PREFIXES
                    .iter()
                    .find(|(long, _)| *long == ns)
                    .map_or(ns, |(_, short)| short);
                if !lookup().tags.contains_key(&(table, name.as_str())) {
                    // all-uppercase names become camel case at underscores
                    let lower = name.to_ascii_lowercase();
                    let mut out = String::with_capacity(lower.len());
                    let mut chars = lower.chars().peekable();
                    while let Some(ch) = chars.next() {
                        match chars.peek() {
                            Some(next) if ch == '_' && next.is_ascii_lowercase() => {
                                out.push(next.to_ascii_uppercase());
                                chars.next();
                            }
                            _ => out.push(ch),
                        }
                    }
                    name = out;
                }
            }
            match &mut tag {
                Some(tag) => tag.push_str(&ucfirst(&name)),
                None => tag = Some(name.clone()),
            }
            levels.push((name, Vec::new()));
        }
        if namespace.is_none() {
            namespace = Some(ns.to_owned());
        }
    }
    Some((tag?, namespace.unwrap_or_default(), levels))
}

/// Places a value at a structure path, as the reference's `RestoreStruct`
/// does; the error number matches its warning.
fn place(fields: &mut Vec<(String, Value)>, levels: &[Level], leaf: Value) -> Result<(), u8> {
    let ((name, indices), rest) = levels.split_first().expect("at least one level");
    let at = match fields.binary_search_by(|(field, _)| field.as_str().cmp(name)) {
        Ok(at) => at,
        Err(at) => {
            let empty = if indices.is_empty() {
                Value::Struct(Vec::new())
            } else {
                Value::List(Vec::new())
            };
            if indices.is_empty() && rest.is_empty() {
                fields.insert(at, (name.clone(), leaf));
                return Ok(());
            }
            fields.insert(at, (name.clone(), empty));
            at
        }
    };
    let slot = &mut fields[at].1;
    let Some((&first, deeper)) = indices.split_first() else {
        return match slot {
            Value::Struct(inner) if !rest.is_empty() => place(inner, rest, leaf),
            Value::Struct(_) => Ok(()),
            _ => Err(3),
        };
    };
    if !matches!(slot, Value::List(_)) {
        return Err(2);
    }
    let Value::List(mut items) = std::mem::replace(slot, Value::Text(String::new())) else {
        unreachable!()
    };
    let mut list = &mut items;
    let mut index = first;
    // multi-dimensional lists
    for &next in deeper {
        if list.len() <= index {
            list.resize(index + 1, Value::Text(String::new()));
        }
        if !matches!(list[index], Value::List(_)) {
            list[index] = Value::List(Vec::new());
        }
        let Value::List(inner) = &mut list[index] else {
            unreachable!()
        };
        list = inner;
        index = next;
    }
    if list.len() <= index {
        list.resize(index + 1, Value::Text(String::new()));
    }
    let result = if rest.is_empty() {
        list[index] = leaf;
        Ok(())
    } else {
        if !matches!(list[index], Value::Struct(_)) {
            list[index] = Value::Struct(Vec::new());
        }
        let Value::Struct(inner) = &mut list[index] else {
            unreachable!()
        };
        place(inner, rest, leaf)
    };
    fields[at].1 = Value::List(items);
    result
}

fn ucfirst(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// The name the reference's `AddTagToTable` gives a tag it did not know:
/// only ASCII word characters and hyphens, starting with a letter.
fn tag_name(id: &str) -> String {
    let kept: String = id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .collect();
    let name = ucfirst(&kept);
    if name.len() < 2 || !name.starts_with(|c: char| c.is_ascii_alphabetic()) {
        format!("Tag{name}")
    } else {
        name
    }
}

/// Lowercases a language code and uppercases a two-letter region.
fn standard_lang(lang: &str) -> String {
    let lower = lang.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let alpha = |range: std::ops::Range<usize>| {
        bytes
            .get(range)
            .is_some_and(|part| part.iter().all(u8::is_ascii_alphabetic))
    };
    // the first subtag is two or three letters, or a lone x or i
    for first in [3, 2, 1] {
        let valid = if first == 1 {
            matches!(bytes.first(), Some(b'x' | b'i'))
        } else {
            alpha(0..first)
        };
        let boundary = bytes
            .get(first + 3)
            .is_none_or(|byte| !(byte.is_ascii_alphanumeric() || *byte == b'_'));
        if valid && bytes.get(first) == Some(&b'-') && alpha(first + 1..first + 3) && boundary {
            let region = lower[first + 1..first + 3].to_ascii_uppercase();
            return format!("{}-{region}{}", &lower[..first], &lower[first + 3..]);
        }
    }
    lower
}

/// The reference's `ConvertXMPDate`, which turns ISO 8601 into EXIF form.
pub(crate) fn convert_date(value: &str, unsure: bool) -> Option<String> {
    let bytes = value.as_bytes();
    let digits = |range: std::ops::Range<usize>| {
        bytes
            .get(range)
            .is_some_and(|part| part.iter().all(u8::is_ascii_digit))
    };
    if digits(0..4)
        && bytes.get(4) == Some(&b'-')
        && digits(5..7)
        && bytes.get(7) == Some(&b'-')
        && digits(8..10)
        && matches!(bytes.get(10), Some(b'T' | b' '))
        && digits(11..13)
        && bytes.get(13) == Some(&b':')
        && digits(14..16)
    {
        let seconds = if bytes.get(16) == Some(&b':') && digits(17..19) {
            &value[16..19]
        } else {
            ""
        };
        let zone = value[16 + seconds.len()..].trim_start();
        if !zone.chars().any(char::is_whitespace) {
            return Some(format!(
                "{}:{}:{} {}{seconds}{zone}",
                &value[..4],
                &value[5..7],
                &value[8..10],
                &value[11..16]
            ));
        }
    }
    // otherwise any value that starts with a year has every hyphen replaced
    (!unsure && digits(0..4)).then(|| value.replace('-', ":"))
}

/// Parses an integer rational (`numerator/denominator`) without reducing it.
fn parse_rational(value: &str) -> Option<crate::Rational> {
    let (numerator, denominator) = value.split_once('/')?;
    let numerator = numerator.strip_prefix('+').unwrap_or(numerator);
    let integer = |text: &str| {
        let digits = text.strip_prefix('-').unwrap_or(text);
        (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
            .then(|| text.parse::<i64>().ok())
            .flatten()
    };
    Some(crate::Rational::new(
        integer(numerator)?,
        integer(denominator)?,
    ))
}

/// The reference's `ConvertRational`.
fn convert_rational(value: &str) -> Option<Value> {
    let (numerator, denominator) = value.split_once('/')?;
    let numerator = numerator.strip_prefix('+').unwrap_or(numerator);
    let integer = |text: &str| {
        let digits = text.strip_prefix('-').unwrap_or(text);
        (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
            .then(|| text.parse::<f64>().ok())
            .flatten()
    };
    let (numerator, denominator) = (integer(numerator)?, integer(denominator)?);
    Some(if denominator != 0.0 {
        Value::Float(numerator / denominator)
    } else if numerator != 0.0 {
        Value::Text("inf".into())
    } else {
        Value::Text("undef".into())
    })
}

/// Unescapes a value, leaving CDATA sections as written.
fn text_value(value: &str) -> String {
    let mut out = String::new();
    let mut rest = value;
    while let Some(start) = rest.find("<![CDATA[") {
        let Some(len) = rest[start + 9..].find("]]>") else {
            break;
        };
        out.push_str(&parse::unescape(&rest[..start]));
        out.push_str(&rest[start + 9..start + 9 + len]);
        rest = &rest[start + 9 + len + 3..];
    }
    out.push_str(&parse::unescape(rest));
    out
}

struct Builder<'a> {
    output: &'a mut Metadata,
    namespaces: &'a HashMap<String, String>,
    /// Open lists: (namespace, tag ID, name) to the tag that collects them.
    lists: HashMap<(String, String, String), usize>,
    /// Structures by group and name, to the tag that holds them.
    structs: HashMap<(String, String), usize>,
    /// List tags the reference joins before converting, with their entry.
    joins: Vec<(usize, Entry)>,
    warnings: Vec<String>,
}

fn exported_namespace(uri: &str) -> Option<&str> {
    uri.strip_prefix("http://ns.exiftool.org/")
        .or_else(|| uri.strip_prefix("http://ns.exiftool.ca/"))
}

/// ExifTool's RDF export uses namespace URIs to identify the original groups.
fn exported_groups(uri: &str) -> Option<(&str, &str)> {
    let path = exported_namespace(uri)?;
    let (family, rest) = path.split_once('/')?;
    let (location, _) = rest.split_once('/')?;
    Some((family, location))
}

impl Builder<'_> {
    fn new_tag(&self, location: &str, name: String, raw: Value) -> Tag {
        let groups = location
            .strip_prefix("XMP-")
            .and_then(|prefix| self.namespaces.get(prefix))
            .and_then(|uri| exported_groups(uri));
        let Some((family, original)) = groups else {
            let mut tag = Tag::new(Group::Xmp, name, raw);
            tag.location = Some(location.into());
            return tag;
        };
        if original == "System" || original.starts_with(|c: char| c.is_ascii_digit()) {
            let mut tag = Tag::new(Group::Xml, name, raw);
            let source = if original == "System" {
                original
            } else {
                family
            };
            tag.location = Some(format!("XML-{source}").into());
            return tag;
        }
        let group = match (family, original) {
            ("EXIF", "IFD0") => Group::Ifd0,
            ("EXIF", "IFD1") => Group::Ifd1,
            ("EXIF", "ExifIFD") => Group::ExifIfd,
            ("EXIF", "GPS") => Group::Gps,
            ("EXIF", "InteropIFD") => Group::InteropIfd,
            ("EXIF", location) if location.starts_with("SubIFD") => Group::SubIfd,
            ("XMP", _) => Group::Xmp,
            ("IPTC", _) => Group::Iptc,
            ("QuickTime", _) => Group::QuickTime,
            _ => Group::Xml,
        };
        let mut tag = Tag::new(group, name, raw);
        tag.location = Some(original.into());
        if family != group.family() {
            tag.family = Some(family.into());
        }
        tag
    }

    fn simple(
        &mut self,
        location: String,
        name: String,
        raw: Value,
        display: Option<String>,
        priority: i16,
    ) {
        let mut tag = self.new_tag(&location, name, raw);
        tag.display = display;
        tag.priority = priority;
        self.output.tags.push(tag);
    }

    /// Adds a list item at its position; like the reference's
    /// `RestoreStruct`, items missing before it are left empty.
    fn list(
        &mut self,
        key: (String, String, String),
        location: &str,
        position: usize,
        raw: Value,
        printed: Value,
        priority: i16,
    ) {
        let place = |items: &mut Vec<Value>, item| {
            if items.len() < position {
                items.resize(position, Value::Text(String::new()));
            }
            items.push(item);
        };
        if let Some(&index) = self.lists.get(&key) {
            let tag = &mut self.output.tags[index];
            for (tree, item) in [(Some(&mut tag.raw), raw), (tag.printed.as_mut(), printed)] {
                if let Some(Value::List(items)) = tree {
                    place(items, item);
                }
            }
            return;
        }
        self.lists.insert(key.clone(), self.output.tags.len());
        let (mut raws, mut prints) = (Vec::new(), Vec::new());
        place(&mut raws, raw);
        place(&mut prints, printed);
        let mut tag = self.new_tag(location, key.2, Value::List(raws));
        tag.list = true;
        tag.priority = priority;
        tag.printed = Some(Value::List(prints));
        self.output.tags.push(tag);
    }

    fn special(&mut self, table: &'static str, value: String) {
        let (location, name) = match table {
            "rdf" => ("XMP-rdf", "About"),
            _ => ("XMP-x", "XMPToolkit"),
        };
        // the reference stores these once unless the value changes
        let same = self
            .output
            .tags
            .iter()
            .find(|tag| tag.name == name && tag.location() == location)
            .is_some_and(|tag| tag.raw == Value::Text(value.clone()));
        if !same {
            self.simple(location.into(), name.into(), Value::Text(value), None, 1);
        }
    }

    /// Adds a structure field, creating the structure tag on first use.
    fn field(
        &mut self,
        location: String,
        top: String,
        mut levels: Vec<Level>,
        raw: Value,
        printed: Value,
        priority: i16,
    ) -> Result<(), u8> {
        levels[0].0.clone_from(&top);
        let index = match self.structs.get(&(location.clone(), top.clone())) {
            Some(index) => *index,
            None => {
                let empty = if levels[0].1.is_empty() {
                    Value::Struct(Vec::new())
                } else {
                    Value::List(Vec::new())
                };
                let mut tag = self.new_tag(&location, top.clone(), empty.clone());
                tag.list = !levels[0].1.is_empty();
                tag.priority = priority;
                tag.printed = Some(empty);
                self.structs
                    .insert((location, top.clone()), self.output.tags.len());
                self.output.tags.push(tag);
                self.output.tags.len() - 1
            }
        };
        let tag = &mut self.output.tags[index];
        for (tree, leaf) in [
            (&mut tag.raw, raw),
            (tag.printed.as_mut().expect("printed tree"), printed),
        ] {
            let mut root = vec![(
                top.clone(),
                std::mem::replace(tree, Value::Text(String::new())),
            )];
            let result = place(&mut root, &levels, leaf);
            *tree = root.pop().expect("root field").1;
            result?;
        }
        Ok(())
    }

    fn property(&mut self, property: Property) {
        let Some((tag, ns, mut levels)) = tag_id(&property.props) else {
            return;
        };
        let ns = SHORT_PREFIXES
            .iter()
            .find(|(long, _)| *long == ns)
            .map_or(ns.as_str(), |(_, short)| short)
            .to_owned();
        let known = lookup().tables.contains_key(ns.as_str());
        let mut entry = known
            .then(|| lookup().tags.get(&(ns.as_str(), tag.as_str())))
            .flatten()
            .map(|index| catalog::TAGS[*index]);
        // A foreign field of a variable-namespace structure keeps its group in
        // the field name and borrows that namespace's top-level tag.
        let mut foreign = None;
        if entry.is_none() && known {
            let ids: Vec<String> = levels
                .iter()
                .scan(String::new(), |id, level| {
                    id.push_str(&if id.is_empty() {
                        level.0.clone()
                    } else {
                        ucfirst(&level.0)
                    });
                    Some(id.clone())
                })
                .collect();
            let spaces: Vec<&str> = property
                .props
                .iter()
                .filter(|prop| !ignored(prop))
                .map(|prop| prop.split_once(':').map_or("", |(ns, _)| ns))
                .collect();
            let inner = (0..levels.len().saturating_sub(1))
                .rev()
                .find(|&at| catalog::STRUCTS.iter().any(|s| s.0 == ns && s.1 == ids[at]));
            if let Some(at) = inner
                && VARIABLE_STRUCTS.contains(&(ns.as_str(), ids[at].as_str()))
                && let Some(space) = spaces.get(at + 1)
            {
                let space = SHORT_PREFIXES
                    .iter()
                    .find(|(long, _)| long == space)
                    .map_or(*space, |(_, short)| short);
                if space != ns {
                    let relative = levels[at + 2..]
                        .iter()
                        .fold(levels[at + 1].0.clone(), |id, level| {
                            id + &ucfirst(&level.0)
                        });
                    entry = lookup()
                        .tags
                        .get(&(space, relative.as_str()))
                        .map(|index| catalog::TAGS[*index]);
                    foreign = Some((at + 1, space.to_owned()));
                }
            }
        }
        let lang = property.attrs.get("xml:lang");
        let (name, kind, conversion, value_code, print_code, flags) = match entry {
            Some((_, _, name, kind, _, conversion, value_code, print_code, flags)) => (
                name.to_owned(),
                Some(kind),
                conversion,
                value_code,
                print_code,
                flags,
            ),
            None => {
                // Fields inside structures are placed by path, so this flat
                // name only shows for top-level tags.
                let props = &property.props;
                let lang_alt = props.len() > 2
                    && props[props.len() - 1].starts_with("rdf:li ")
                    && props[props.len() - 2] == "rdf:Alt"
                    && lang.is_some();
                (
                    tag_name(&tag),
                    lang_alt.then_some(Kind::LangAlt),
                    0,
                    Convert::Plain,
                    Print::Same,
                    0,
                )
            }
        };
        let priority = read_priority(&ns, &tag, flags);
        let lang = lang
            .filter(|lang| !lang.eq_ignore_ascii_case("x-default") && kind == Some(Kind::LangAlt))
            .map(|lang| standard_lang(&lang.replace('_', "-")));
        let encoded = property
            .attrs
            .get("rdf:datatype")
            .filter(|encoding| encoding.contains("base64"))
            .map(|_| decode_base64(&property.value));
        if ns == "seal" && tag == "seal" {
            let bytes = encoded.unwrap_or_else(|| text_value(&property.value).into_bytes());
            let mut seal = Metadata::default();
            extract_seal(&bytes, &mut seal);
            let tag = self.new_tag("XMP-seal", "Seal".into(), Value::Bytes(bytes));
            self.output.tags.push(tag);
            self.output.tags.extend(seal.tags);
            return;
        }
        let mut exact_rational = None;
        let raw = match encoded {
            Some(bytes) if base64_is_binary(&bytes) => Value::Bytes(bytes),
            text => {
                let value = text
                    .as_deref()
                    .map_or_else(|| text_value(&property.value), base64_text);
                // Unknown tags get the reference's automatic conversion.
                let unknown = entry.is_none();
                if kind == Some(Kind::Rational) {
                    exact_rational = parse_rational(&value);
                }
                if unknown || kind == Some(Kind::Rational) {
                    convert_rational(&value)
                } else {
                    None
                }
                .unwrap_or_else(|| {
                    let date = (unknown || kind == Some(Kind::Date))
                        .then(|| convert_date(&value, unknown))
                        .flatten();
                    Value::Text(date.unwrap_or(value))
                })
            }
        };
        let location = if ns.is_empty() {
            "XMP".into()
        } else {
            format!("XMP-{ns}")
        };
        if let Some(entry) = entry.filter(|entry| RAW_JOIN.contains(&(entry.0, entry.1)))
            && levels.len() == 1
            && !levels[0].1.is_empty()
        {
            // RawJoin: the items are converted as one string once all are read.
            let key = (ns, tag, name);
            let item = Value::Text(text_value(&property.value));
            self.list(
                key.clone(),
                &location,
                levels[0].1[0],
                item.clone(),
                item,
                priority,
            );
            let index = self.lists[&key];
            if !self.joins.iter().any(|(at, _)| *at == index) {
                self.joins.push((index, entry));
            }
            return;
        }
        // the reference's ValueConv gives undef, so the tag is not stored
        if too_short(&raw, value_code) {
            return;
        }
        let (raw, display) = convert(raw, kind, conversion, value_code, print_code);
        // lang-alt items are alternatives, not list items
        if kind == Some(Kind::LangAlt)
            && let Some(last) = levels.last_mut()
        {
            last.1.pop();
        }
        if levels.len() > 1 {
            let structure = known
                .then(|| {
                    catalog::STRUCTS
                        .iter()
                        .find(|s| s.0 == ns && s.1 == levels[0].0)
                })
                .flatten();
            let top = match structure {
                Some(structure) => structure.2.to_owned(),
                None if known
                    && lookup()
                        .tags
                        .contains_key(&(ns.as_str(), levels[0].0.as_str())) =>
                {
                    let name = catalog::TAGS[lookup().tags[&(ns.as_str(), levels[0].0.as_str())]].2;
                    self.warnings.push(format!("{name} is not a structure!"));
                    return self.simple(
                        location,
                        name_with(name, lang.as_deref()),
                        raw,
                        display,
                        priority,
                    );
                }
                None => tag_name(&levels[0].0),
            };
            for level in &mut levels[1..] {
                level.0 = ucfirst(&level.0);
            }
            if let Some((at, group)) = &foreign {
                levels[*at].0 = format!("XMP-{group}:{}", levels[*at].0);
            }
            if let Some(lang) = &lang {
                let last = levels.last_mut().expect("levels");
                last.0 = format!("{}-{lang}", last.0);
            }
            let printed = Value::Text(display.unwrap_or_else(|| raw.to_string()));
            let struct_priority = if matches!(ns.as_str(), "tiff" | "exif" | "exifEX") {
                0
            } else {
                1
            };
            if let Err(error) = self.field(location, top, levels, raw, printed, struct_priority) {
                self.warnings.push(format!(
                    "[minor] Error {error} placing {ns}:{tag} in structure or list"
                ));
            }
            return;
        }
        let name = name_with(&name, lang.as_deref());
        if let Some(&position) = levels.first().and_then(|level| level.1.first()) {
            let printed = Value::Text(display.unwrap_or_else(|| raw.to_string()));
            self.list((ns, tag, name), &location, position, raw, printed, priority);
        } else {
            self.simple(location, name, raw, display, priority);
            if let Some(rational) = exact_rational
                && let Some(tag) = self.output.tags.last_mut()
            {
                let converted = std::mem::replace(&mut tag.raw, Value::Rational(rational));
                tag.converted = Some(converted);
            }
        }
    }
}

/// Tag read precedence from ExifTool's `Priority` / `Avoid` / table `PRIORITY`.
fn read_priority(ns: &str, tag: &str, flags: u8) -> i16 {
    if ns == "pdf" && tag == "Keywords" {
        return -1;
    }
    if flags & 1 != 0
        || matches!(ns, "tiff" | "exif" | "exifEX")
        || matches!(
            (ns, tag),
            ("xmp", "CreateDate" | "ModifyDate") | ("aux", "LensID")
        )
    {
        return 0;
    }
    1
}

/// Whether base64 data is too short for the number its conversion unpacks.
fn too_short(raw: &Value, code: Convert) -> bool {
    let need = match code {
        Convert::Base64Double => 8,
        Convert::Base64Long => 4,
        _ => return false,
    };
    decode_base64(&raw.to_string()).len() < need
}

/// The value and print conversions of a tag's raw value.
fn convert(
    raw: Value,
    kind: Option<Kind>,
    conversion: u16,
    value_code: Convert,
    print_code: Print,
) -> (Value, Option<String>) {
    let raw = match (value_code, raw) {
        (_, raw @ Value::Bytes(_)) => raw,
        (Convert::Vocabulary, Value::Text(text)) => {
            Value::Text(text.replacen("http://ns.useplus.org/ldf/vocab/", "", 1))
        }
        (Convert::Base64, raw) => Value::Bytes(decode_base64(&raw.to_string())),
        (Convert::Binary, raw) => Value::Bytes(raw.to_string().into_bytes()),
        (Convert::XmpDate, raw) => {
            let text = raw.to_string();
            Value::Text(convert_date(&text, false).unwrap_or(text))
        }
        (Convert::ExifTime, raw) => Value::Text(exif_time(&raw.to_string())),
        (Convert::Shutter | Convert::Aperture, raw) => match raw.to_string().parse::<f64>() {
            Ok(apex) if value_code == Convert::Aperture => Value::Float(2f64.sqrt().powf(apex)),
            Ok(apex) if apex.abs() < 100.0 => Value::Float(1.0 / 2f64.powf(apex)),
            Ok(_) => Value::Float(0.0),
            Err(_) => raw,
        },
        (Convert::RationalList, raw) => {
            let text = raw.to_string();
            let values: Option<Vec<String>> = text
                .split(' ')
                .map(|item| {
                    convert_rational(item).map(|value| match value {
                        Value::Float(number) => crate::number::perl(number),
                        value => value.to_string(),
                    })
                })
                .collect();
            match values {
                Some(values) if values.len() == 4 => Value::Text(values.join(" ")),
                _ => raw,
            }
        }
        (Convert::UnixTime, raw) => Value::Text(unix_time(numeric(&raw), 0, "")),
        (Convert::UnixMillis, raw) => Value::Text(unix_time(numeric(&raw) / 1000.0, 3, "+00:00")),
        (Convert::Degrees, raw) => to_degrees(&raw.to_string()),
        (Convert::PdfDate, raw) => Value::Text(pdf_date(&raw.to_string())),
        (Convert::ColorSpace, raw) if numeric(&raw) == f64::from(u32::MAX) => {
            Value::Unsigned(0xffff)
        }
        (Convert::Base64Bytes, raw) => {
            let bytes = decode_base64(&raw.to_string());
            Value::Text(
                bytes
                    .iter()
                    .map(u8::to_string)
                    .collect::<Vec<_>>()
                    .join("."),
            )
        }
        (Convert::Base64Double, raw) => match le_double(&decode_base64(&raw.to_string()), 0) {
            Some(number) => Value::Float(number),
            None => raw,
        },
        (Convert::Base64Degrees, raw) => {
            let bytes = decode_base64(&raw.to_string());
            // a missing part counts as zero, as an undefined number does
            let part = |at| le_double(&bytes, at).unwrap_or(0.0);
            Value::Float(part(0) + part(8) / 60.0 + part(16) / 3600.0)
        }
        (Convert::Base64Long, raw) => match decode_base64(&raw.to_string()).get(..4) {
            Some(bytes) => Value::Unsigned(u64::from(u32::from_le_bytes(
                bytes.try_into().expect("four bytes"),
            ))),
            None => raw,
        },
        (Convert::NoSlash, Value::Text(text)) => {
            Value::Text(text.strip_prefix('/').unwrap_or(&text).to_owned())
        }
        (_, raw) => raw,
    };
    let display = (conversion > 0).then(|| {
        let text = raw.to_string();
        let choices = catalog::CONVERSIONS[usize::from(conversion) - 1];
        choices
            .iter()
            .find(|(key, _)| {
                *key == text || (kind == Some(Kind::Boolean) && key.eq_ignore_ascii_case(&text))
            })
            .map_or_else(
                || {
                    if print_code == Print::MediaSummary {
                        media_summary(&text, choices)
                    } else if print_code == Print::PassOther {
                        text.clone()
                    } else {
                        format!("Unknown ({text})")
                    }
                },
                |(_, shown)| (*shown).to_owned(),
            )
    });
    let display = display
        .or_else(|| print(print_code, &raw))
        .or_else(|| match &raw {
            Value::Float(number) => Some(crate::number::perl(*number)),
            _ => None,
        });
    (raw, display)
}

fn name_with(name: &str, lang: Option<&str>) -> String {
    lang.map_or_else(|| name.to_owned(), |lang| format!("{name}-{lang}"))
}

/// Reads one XMP packet into `output` and returns the reference's warnings.
pub(crate) fn extract(data: &[u8], output: &mut Metadata) -> Vec<String> {
    extract_document(data, output, false)
}

/// The leaf elements of an XML document: the names that lead to each, and
/// its unescaped text.
pub(crate) fn elements(data: &[u8]) -> Vec<(Vec<String>, String)> {
    let lookup = lookup();
    let mut parser = Parser::new(data, &lookup.uri2ns, &|_| false);
    parser.element(0, data.len(), &mut Vec::new());
    parser
        .events
        .into_iter()
        .filter_map(|event| match event {
            Event::Property(property) => Some((property.props, parse::unescape(&property.value))),
            _ => None,
        })
        .collect()
}

pub(crate) fn extract_seal(data: &[u8], output: &mut Metadata) {
    let data = decode(data);
    let lookup = lookup();
    let mut parser = Parser::new(&data, &lookup.uri2ns, &|_| false);
    parser.element(0, data.len(), &mut Vec::new());
    for event in parser.events {
        let Event::Property(property) = event else {
            continue;
        };
        let [root, key] = property.props.as_slice() else {
            continue;
        };
        if root != "seal" || property.value.is_empty() {
            continue;
        }
        let name = match key.as_str() {
            "seal" => "SEALVersion",
            "ka" => "KeyAlgorithm",
            "kv" => "KeyVersion",
            "da" => "DigestAlgorithm",
            "b" => "ByteRange",
            "d" => "Domain",
            "uid" => "UniqueIdentifier",
            "id" => "Identifier",
            "sf" => "SignatureFormat",
            "sl" => "SignatureLength",
            "s" => "Signature",
            "info" => "SEALComment",
            "copyright" => "Copyright",
            _ => continue,
        };
        let mut tag = Tag::new(Group::Xml, name, text_value(&property.value).into());
        tag.location = Some("SEAL".into());
        output.tags.push(tag);
    }
}

pub(crate) fn extract_svg(data: &[u8], output: &mut Metadata) -> Vec<String> {
    extract_document(data, output, true)
}

pub(crate) fn extract_xml(data: &[u8], output: &mut Metadata) -> Vec<String> {
    extract_generic_xml(data, output, false, false)
}

/// Media Jukebox's flat XML, its Date counted in days from 1899-12-30.
pub(crate) fn extract_media_jukebox(data: &[u8], output: &mut Metadata) -> Vec<String> {
    let start = output.tags.len();
    let warnings = extract_generic_xml(data, output, false, false);
    for tag in &mut output.tags[start..] {
        tag.location = Some("MediaJukebox".into());
        if tag.name == "Date"
            && let Some(days) = tag.raw.to_string().trim().parse::<f64>().ok()
        {
            let seconds = (days - f64::from(70 * 365 + 17 + 2)) * 86400.0;
            tag.raw = crate::number::unix_time(seconds).into();
        }
    }
    warnings
}

pub(crate) fn extract_xisf(data: &[u8], output: &mut Metadata, structured: bool) -> Vec<String> {
    extract_generic_xml(data, output, true, structured)
}

pub(crate) fn extract_named_xml(
    data: &[u8],
    output: &mut Metadata,
    ignore: &[&str],
    rename: impl Fn(String) -> String,
) -> Vec<String> {
    let data = decode(data);
    let lookup = lookup();
    let known = |prefix: &str| lookup.prefixes.contains_key(prefix);
    let mut parser = Parser::new(&data, &lookup.uri2ns, &known);
    parser.element(0, data.len(), &mut Vec::new());
    for event in parser.events {
        if let Event::Property(mut property) = event {
            property
                .props
                .retain(|part| !ignore.contains(&part.as_str()));
            if let Some((name, _, _)) = tag_id(&property.props) {
                let name = rename(ucfirst(&name));
                if !name.is_empty() {
                    let value = text_value(&property.value);
                    let value = convert_date(&value, true).unwrap_or(value);
                    output.tags.push(Tag::new(Group::Xml, name, value.into()));
                }
            }
        }
    }
    parser.warnings
}

pub(crate) fn extract_capture_one(data: &[u8], output: &mut Metadata) -> Vec<String> {
    let data = decode(data);
    let lookup = lookup();
    let mut parser = Parser::new(&data, &lookup.uri2ns, &|_| false);
    parser.capture_one = true;
    parser.element(0, data.len(), &mut Vec::new());
    for event in parser.events {
        if let Event::Property(property) = event
            && let Some(key) = property.props.last().filter(|key| !key.is_empty())
        {
            let value = parse::unescape(&property.value);
            let value = if key.match_indices("Date").any(|(at, _)| {
                !key.as_bytes()
                    .get(at + 4)
                    .is_some_and(u8::is_ascii_lowercase)
            }) {
                convert_date(&value, true).unwrap_or(value)
            } else {
                value
            };
            let value = if key == "ColorCorrections" {
                Value::Bytes(value.into_bytes())
            } else {
                value.into()
            };
            output.tags.push(Tag::new(Group::Xml, key, value));
        }
    }
    parser.warnings
}

fn extract_generic_xml(
    data: &[u8],
    output: &mut Metadata,
    xisf: bool,
    structured: bool,
) -> Vec<String> {
    let data = decode(data);
    let lookup = lookup();
    let known = |prefix: &str| lookup.prefixes.contains_key(prefix);
    let mut parser = Parser::new(&data, &lookup.uri2ns, &known);
    parser.xisf = xisf;
    parser.xisf_structured = structured;
    parser.element(0, data.len(), &mut Vec::new());
    let mut structures = HashMap::new();
    for event in parser.events {
        let Event::Property(mut property) = event else {
            continue;
        };
        if xisf {
            property
                .props
                .retain(|path| !matches!(path.as_str(), "xisf" | "Metadata" | "Property"));
        }
        let Some((name, _, mut levels)) = tag_id(&property.props) else {
            continue;
        };
        let value = parse::unescape(&property.value);
        if value.trim().is_empty() {
            continue;
        }
        let value = convert_date(&value, true).unwrap_or(value);
        let name = ucfirst(&name);
        let (name, value) = if xisf {
            let name = match name.as_str() {
                "ImageImageType" => "ImageType",
                "ImageColorSpace" => "ColorSpace",
                "ImageResolutionHorizontal" => "XResolution",
                "ImageResolutionVertical" => "YResolution",
                "ImageResolutionUnit" => "ResolutionUnit",
                "ImageICCProfile" => "ICC_Profile",
                "ImageICCProfileLocation" => "ICCProfileLocation",
                "ImageOffset" => "ImagePixelOffset",
                "ImageOrientation" => "Orientation",
                "ImageId" => "ImageID",
                "ImageUuid" => "UUID",
                "CreationTime" => "CreateDate",
                "OriginalCreationTime" => "DateTimeOriginal",
                _ => &name,
            };
            let value = match name {
                "ICC_Profile" => Value::Bytes(decode_base64(&value)),
                "ImageData" => Value::Bytes(value.into_bytes()),
                _ => value.into(),
            };
            (name.to_owned(), value)
        } else {
            (name, value.into())
        };
        let mut tag = Tag::new(Group::Xml, name, value);
        if let Some(namespace) = property
            .props
            .iter()
            .filter_map(|part| part.split_once(':').map(|(ns, _)| ns))
            .find(|ns| !matches!(*ns, "x" | "rdf" | "xmlns" | "xml" | "svg" | "office"))
        {
            tag.location = Some(format!("XML-{namespace}").into());
        }
        if structured && (levels.len() > 1 || !levels[0].1.is_empty()) {
            for (name, _) in &mut levels {
                *name = ucfirst(name);
            }
            let (name, indices) = &levels[0];
            let index = *structures.entry(name.clone()).or_insert_with(|| {
                let value = if indices.is_empty() {
                    Value::Struct(Vec::new())
                } else {
                    Value::List(Vec::new())
                };
                let mut structure = Tag::new(Group::Xml, name, value);
                structure.list = !indices.is_empty();
                output.tags.push(structure);
                output.tags.len() - 1
            });
            let tree = &mut output.tags[index].raw;
            let mut root = vec![(
                name.clone(),
                std::mem::replace(tree, Value::Text(String::new())),
            )];
            // The flat view retains leaves whose paths collide in the tree.
            let _ = place(&mut root, &levels, tag.raw.clone());
            *tree = root.pop().expect("root field").1;
        }
        output.tags.push(tag);
    }
    for index in structures.into_values() {
        let tag = &mut output.tags[index];
        tag.printed = Some(tag.raw.clone());
    }
    parser.warnings
}

fn svg_property(mut property: Property, output: &mut Metadata) {
    if property
        .props
        .first()
        .is_some_and(|name| name == "svg" || name == "svg:svg")
    {
        property.props.remove(0);
    }
    if property
        .props
        .first()
        .is_some_and(|name| name == "metadata" || name == "svg:metadata")
    {
        property.props[0] = if property.props.len() == 2 && property.props[1] == "id" {
            "metadata".into()
        } else {
            "svg:metadata".into()
        };
    }
    let Some((tag, _, mut levels)) = tag_id(&property.props) else {
        return;
    };
    let value = text_value(&property.value);
    if property
        .props
        .last()
        .is_some_and(|name| name == "c2pa:manifest")
    {
        let mut tag = Tag::new(Group::Jumbf, "JUMBF", Value::Bytes(decode_base64(&value)));
        tag.location = Some("SVG-c2pa".into());
        output.tags.push(tag);
        return;
    }
    let prefix = property.props.iter().find_map(|name| {
        name.split_once(':')
            .map(|(prefix, _)| prefix)
            .filter(|prefix| *prefix != "svg" && *prefix != "xmlns")
    });
    let location = prefix.map(|prefix| format!("SVG-{prefix}").into());
    if levels.len() > 1 {
        let name = ucfirst(&levels[0].0);
        let at = output
            .tags
            .iter()
            .rposition(|tag| {
                tag.group == Group::Svg
                    && tag.name() == name
                    && tag.location == location
                    && matches!(tag.raw, Value::Struct(_))
            })
            .unwrap_or_else(|| {
                let mut tag = Tag::new(Group::Svg, name, Value::Struct(Vec::new()));
                tag.location = location.clone();
                output.tags.push(tag);
                output.tags.len() - 1
            });
        for level in &mut levels[1..] {
            level.0 = ucfirst(&level.0);
        }
        if let Value::Struct(fields) = &mut output.tags[at].raw {
            let _ = place(fields, &levels[1..], value.into());
        }
        return;
    }
    let name = match tag.as_str() {
        "width" => "ImageWidth".into(),
        "height" => "ImageHeight".into(),
        "version" => "SVGVersion".into(),
        "metadataId" => "MetadataID".into(),
        _ => ucfirst(&tag),
    };
    let mut tag = Tag::new(Group::Svg, name, value.into());
    tag.location = location;
    output.tags.push(tag);
}

fn extract_document(data: &[u8], output: &mut Metadata, svg: bool) -> Vec<String> {
    let data = decode(data);
    let lookup = lookup();
    let known = |prefix: &str| lookup.prefixes.contains_key(prefix);
    let mut parser = Parser::new(&data, &lookup.uri2ns, &known);
    parser.svg = svg;
    let found = parser.element(0, data.len(), &mut Vec::new());
    let mut builder = Builder {
        output,
        namespaces: &parser.cur_uri,
        lists: HashMap::new(),
        structs: HashMap::new(),
        joins: Vec::new(),
        warnings: Vec::new(),
    };
    let mut starts = parser.list_starts.iter().peekable();
    for (index, event) in parser.events.into_iter().enumerate() {
        while starts.next_if(|start| **start <= index).is_some() {
            builder.lists.clear();
        }
        match event {
            Event::Property(mut property) if svg => {
                if let Some(rdf) = property.props.iter().position(|name| name == "rdf:RDF") {
                    property.props.drain(..rdf);
                    builder.property(property);
                } else {
                    svg_property(property, builder.output);
                }
            }
            Event::Property(property) => builder.property(property),
            Event::Special(table, value) => builder.special(table, value),
            Event::Capture(..) => {}
        }
    }
    for (index, entry) in builder.joins {
        let tag = &mut builder.output.tags[index];
        let Value::List(items) = &tag.raw else {
            continue;
        };
        let joined = items
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join(" ");
        let (raw, display) = convert(
            Value::Text(joined),
            Some(entry.3),
            entry.5,
            entry.6,
            entry.7,
        );
        // Each conversion step joins, so without a value conversion the
        // numeric value stays a list.
        if entry.6 != Convert::Plain {
            tag.raw = raw;
            tag.list = false;
        }
        tag.display = display;
        tag.printed = Some(Value::Text(tag.display_value()));
    }
    let mut warnings = parser.warnings;
    warnings.append(&mut builder.warnings);
    if found == 0 && warnings.is_empty() {
        let blank = data.iter().all(|byte| matches!(byte, b' ' | 0));
        warnings.push(if blank { "Invalid XMP" } else { "Empty XMP" }.to_owned());
    }
    warnings
}

/// The reference's `PrintExposureTime`.
pub(crate) fn print_exposure_time(secs: f64) -> String {
    if secs > 0.0 && secs < 0.25001 {
        return format!("1/{}", (0.5 + 1.0 / secs).trunc());
    }
    let shown = format!("{secs:.1}");
    shown
        .strip_suffix(".0")
        .map_or(shown.clone(), str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_and_rationals_convert() {
        assert_eq!(
            convert_date("2004-02-26", false).as_deref(),
            Some("2004:02:26")
        );
        assert_eq!(
            convert_date("2008-10-20T19:54:15Z", false).as_deref(),
            Some("2008:10:20 19:54:15Z")
        );
        assert_eq!(convert_rational("1/4"), Some(Value::Float(0.25)));
        assert_eq!(convert_rational("+1/4"), Some(Value::Float(0.25)));
        assert_eq!(convert_rational("1/+4"), None);
        assert_eq!(convert_rational("1/0"), Some(Value::Text("inf".into())));
        assert_eq!(standard_lang("EN-us"), "en-US");
    }

    #[test]
    fn code_conversions() {
        assert_eq!(decode_base64("aGk=\n!x"), b"hi");
        assert_eq!(exif_time("062751-0500"), "06:27:51-05:00");
        assert_eq!(
            print(Print::Prefs, &Value::Text("0:0:0:-00001".into())).as_deref(),
            Some("Tagged:0, ColorClass:0, Rating:0, FrameNum:-00001")
        );
    }

    #[test]
    fn formats_plus_media_summary_codes() {
        for (raw, display) in [
            (
                "|plus|V0121|U001|1IAA1UNZ2B.OB9ZZZ|",
                "PLUS V0121 (LDF Version 1.21) U001 (1 Media Usages:) 1IAA (1 Usage Item:) (Usage Number Z) 2BOB (Advertising|Periodicals|Magazine, Consumer|Printed) 9ZZZ",
            ),
            (
                "|PLUS|LDFV000102|prefixU000suffix|1IBB1UNX2ACE",
                "PLUS LDFV000102 (LDF Version 1.02) PREFIXU000SUFFIX (0 Media Usages:); 1IBB (28 Usage Items:) (Usage Number X) 2ACE (Advertising|Periodicals|Magazine, Consumer|Internet Website)",
            ),
            ("invalid plus code", "INVALID PLUS CODE"),
            ("1IAA", "1 Usage Item:"),
            ("1iaa", "1IAA"),
        ] {
            let value = Value::from(raw);
            assert_eq!(
                convert(
                    value.clone(),
                    Some(Kind::Str),
                    77,
                    Convert::Plain,
                    Print::MediaSummary
                ),
                (value, Some(display.into())),
            );
        }
    }

    #[test]
    fn names_follow_the_reference() {
        let props = |items: &[&str]| items.iter().map(|p| (*p).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            tag_id(&props(&[
                "x:xmpmeta",
                "rdf:RDF",
                "rdf:Description",
                "xmpBJ:JobRef",
                "rdf:Bag",
                "rdf:li 10",
                "stJob:name"
            ])),
            Some((
                "JobRefName".into(),
                "xmpBJ".into(),
                vec![("JobRef".into(), vec![0]), ("name".into(), vec![])]
            ))
        );
        assert_eq!(
            tag_id(&props(&["rdf:Description", "foo:SOME_NAME"])),
            Some((
                "someName".into(),
                "foo".into(),
                vec![("someName".into(), vec![])]
            ))
        );
    }
}
