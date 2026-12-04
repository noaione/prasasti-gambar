//! XMP rewriting, ported from the reference's `WriteXMP`: capture the packet
//! as property paths, apply edits to the paths, and serialize them again.

use std::collections::{BTreeMap, HashMap};
use std::sync::LazyLock;

use regex::Regex;

use md5::Digest;

use super::parse::{Event, Parser, unescape};
use super::{Entry, Kind, List, catalog, decode, lookup};
use crate::{Edit, Error, Group, TagSelector, Value};

const AVOID: u8 = 1;
const NOT_WRITABLE: u8 = 2;
const FLAT: u8 = 4;
const RESOURCE: u8 = 8;

const PACKET_OPEN: &str = "<?xpacket begin='\u{feff}' id='W5M0MpCehiHzreSzNTczkc9d'?>\n";
const RDF_OPEN: &str = "<rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'>\n";
const RDF_CLOSE: &str = "</rdf:RDF>\n";
const XMP_CLOSE: &str = "</x:xmpmeta>\n";
const PACKET_CLOSE: &str = "<?xpacket end='w'?>";
const PADDING_LINES: usize = 24;
const DESCRIPTION: &str = "rdf:Description";

/// A writable tag and the language of a lang-alt alternative.
struct Target {
    entry: &'static Entry,
    lang: Option<String>,
}

/// Finds the tag an edit names. Among namespaces that share a name the
/// reference avoids some; the first remaining one in catalog order wins.
fn resolve(selector: &TagSelector) -> Option<Target> {
    if selector.group.is_some_and(|group| group != Group::Xmp) {
        return None;
    }
    let candidates = |name: &str| {
        catalog::TAGS
            .iter()
            .filter(move |entry| entry.2.eq_ignore_ascii_case(name) && entry.8 & NOT_WRITABLE == 0)
            .collect::<Vec<_>>()
    };
    let pick = |found: Vec<&'static Entry>| {
        // every namespace has the same priority: a name in several of them
        // is created where it is not avoided (no name has two such places),
        // and all its copies are edited
        found
            .iter()
            .find(|entry| entry.8 & AVOID == 0)
            .or(found.first())
            .copied()
    };
    if let Some(entry) = pick(candidates(&selector.name)) {
        return Some(Target { entry, lang: None });
    }
    // a lang-alt alternative is the tag name and a language code
    let (base, lang) = selector.name.split_once('-')?;
    let entry = pick(
        candidates(base)
            .into_iter()
            .filter(|entry| entry.3 == Kind::LangAlt)
            .collect(),
    )?;
    let lang = super::standard_lang(&lang.replace('_', "-"));
    // an explicit x-default edits only that alternative, as in the reference
    Some(Target {
        entry,
        lang: Some(lang),
    })
}

pub(crate) fn writes(selector: &TagSelector) -> bool {
    resolve(selector).is_some()
}

/// Whether an edit of a name without a group that EXIF or IPTC takes also
/// reaches the XMP tag of that name, as every writable copy does in the
/// reference. Whether XMP may create it is up to the caller.
pub(crate) fn shadows(selector: &TagSelector) -> bool {
    selector.group.is_none() && writes(selector)
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("&quot;"),
            '&' => out.push_str("&amp;"),
            '\'' => out.push_str("&#39;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            // invalid XML characters become dots, as the reference does
            '\0'..='\x08' | '\x0b' | '\x0c' | '\x0e'..='\x1f' => out.push('.'),
            ch => out.push(ch),
        }
    }
    out
}

/// The reference's `FormatXMPDate`.
fn format_date(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let digit = |at: usize| bytes.get(at).is_some_and(u8::is_ascii_digit);
    // `(\d{4})[:-](\d{2})[:-](\d{2})[ T](\d{2}:\d{2}(:\d{2}(\.\d*)?)?)(.*)`, unanchored
    for start in 0..bytes.len() {
        let at = |offset: usize| start + offset;
        let separators = [(4, b':', b' '), (4, b'-', b'T')];
        for (_, sep, joint) in separators {
            if (0..4).all(|i| digit(at(i)))
                && bytes.get(at(4)) == Some(&sep)
                && digit(at(5))
                && digit(at(6))
                && bytes.get(at(7)) == Some(&sep)
                && digit(at(8))
                && digit(at(9))
                && bytes.get(at(10)) == Some(&joint)
                && digit(at(11))
                && digit(at(12))
                && bytes.get(at(13)) == Some(&b':')
                && digit(at(14))
                && digit(at(15))
            {
                let mut end = at(16);
                if bytes.get(end) == Some(&b':') && digit(end + 1) && digit(end + 2) {
                    end += 3;
                    if bytes.get(end) == Some(&b'.') {
                        end += 1;
                        while digit(end) {
                            end += 1;
                        }
                    }
                }
                let s = &value[start..];
                let mut out = format!(
                    "{}-{}-{}T{}",
                    &s[..4],
                    &s[5..7],
                    &s[8..10],
                    &value[at(11)..end]
                );
                let zone = &value[end..];
                if !zone.is_empty() {
                    let valid = zone == "Z"
                        || (zone.len() == 6
                            && matches!(zone.as_bytes()[0], b'+' | b'-')
                            && zone[1..3].bytes().all(|b| b.is_ascii_digit())
                            && zone.as_bytes()[3] == b':'
                            && zone[4..].bytes().all(|b| b.is_ascii_digit()));
                    if !valid {
                        return None;
                    }
                    out.push_str(zone);
                }
                return Some(out);
            }
        }
    }
    let trimmed = value.trim();
    let date_only = trimmed.len() >= 4
        && trimmed.as_bytes()[..4].iter().all(u8::is_ascii_digit)
        && matches!(trimmed.len(), 4 | 7 | 10)
        && trimmed.as_bytes()[4..].chunks(3).all(|part| {
            part.len() == 3 && part[0] == b':' && part[1..].iter().all(u8::is_ascii_digit)
        });
    if date_only {
        return Some(trimmed.replace(':', "-"));
    }
    // a time alone
    let start = value.len() - value.trim_start().len();
    let rest = &value[start..];
    let b = rest.as_bytes();
    if b.len() >= 5
        && b[..2].iter().all(u8::is_ascii_digit)
        && b[2] == b':'
        && b[3..5].iter().all(u8::is_ascii_digit)
    {
        let mut end = 5;
        if b.get(5) == Some(&b':')
            && b.get(6).is_some_and(u8::is_ascii_digit)
            && b.get(7).is_some_and(u8::is_ascii_digit)
        {
            end = 8;
            if b.get(8) == Some(&b'.') {
                end = 9;
                while b.get(end).is_some_and(u8::is_ascii_digit) {
                    end += 1;
                }
            }
        }
        let zone = rest[end..].trim_end();
        let mut out = rest[..end].to_owned();
        if !zone.is_empty() {
            let valid = zone == "Z"
                || (zone.len() == 6
                    && matches!(zone.as_bytes()[0], b'+' | b'-')
                    && zone.as_bytes()[3] == b':');
            if !valid {
                return None;
            }
            out.push_str(zone);
        }
        return Some(out);
    }
    None
}

/// The reference's `CheckXMP` for simple values.
fn check(kind: Kind, value: &Value) -> Result<String, &'static str> {
    let text = match value {
        Value::Rational(rational) if kind == Kind::Rational => {
            return Ok(format!("{}/{}", rational.numerator, rational.denominator));
        }
        Value::Text(text) => text.clone(),
        Value::Bytes(_) | Value::List(_) | Value::Struct(_) => {
            return Err("expected a single text or number");
        }
        other => other.to_string(),
    };
    Ok(match kind {
        Kind::Str | Kind::LangAlt => text,
        Kind::Rational | Kind::Real => {
            let rational = text.split_once('/').is_some_and(|(n, d)| {
                let n = n.strip_prefix(['+', '-']).unwrap_or(n);
                !n.is_empty()
                    && n.bytes().all(|b| b.is_ascii_digit())
                    && !d.is_empty()
                    && d.bytes().all(|b| b.is_ascii_digit())
            });
            let special = kind == Kind::Rational && (text == "inf" || text == "undef" || rational);
            if !crate::number::is_float(&text) && !special {
                return Err("not a floating point number");
            }
            if kind == Kind::Rational {
                match text.as_str() {
                    "inf" => "1/0".into(),
                    "undef" => "0/0".into(),
                    _ if rational => text.trim_start_matches('+').to_owned(),
                    _ => {
                        let (n, d) = crate::number::rationalize(
                            text.parse().map_err(|_| "not a floating point number")?,
                            u32::MAX,
                        );
                        format!("{n}/{d}")
                    }
                }
            } else {
                text
            }
        }
        Kind::Integer => {
            let body = text.strip_prefix(['+', '-']).unwrap_or(&text);
            if !body.is_empty() && body.bytes().all(|b| b.is_ascii_digit()) {
                text
            } else {
                let hex = text.strip_prefix("0x").unwrap_or(&text);
                if (1..=8).contains(&hex.len()) && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                    u32::from_str_radix(hex, 16)
                        .map_err(|_| "not an integer")?
                        .to_string()
                } else {
                    return Err("not an integer");
                }
            }
        }
        Kind::Date => format_date(&text)
            .ok_or("invalid date/time (use YYYY:mm:dd HH:MM:SS[.ss][+/-HH:MM|Z])")?,
        Kind::Boolean => {
            let lower = text.to_ascii_lowercase();
            if text.is_empty() || text == "0" || lower.contains("false") || lower == "no" {
                "False".into()
            } else {
                "True".into()
            }
        }
    })
}

/// The catalog path of a structure or flattened field.
fn catalog_path(group: &str, id: &str) -> Option<&'static str> {
    catalog::PATHS
        .binary_search_by(|(g, i, _)| (*g, *i).cmp(&(group, id)))
        .ok()
        .map(|at| catalog::PATHS[at].2)
}

/// The containing structures of a tag, outermost first, as (path, family 1
/// group and name), then the tag itself: the reference repairs each in turn.
fn repair_chain(entry: &Entry) -> Vec<(String, String)> {
    let path = property_path(entry);
    let mut chain: Vec<(String, String)> = catalog::STRUCTS
        .iter()
        .filter(|(group, ..)| *group == entry.0)
        .filter_map(|(group, id, name, _)| {
            let parent = catalog_path(group, id)?;
            path.strip_prefix(parent)?
                .starts_with('/')
                .then(|| (parent.to_owned(), format!("XMP-{group}:{name}")))
        })
        .collect();
    chain.sort_by_key(|(parent, _)| parent.len());
    chain.push((path, format!("XMP-{}:{}", entry.0, entry.2)));
    chain
}

/// The property path the reference writes a tag at.
fn property_path(entry: &Entry) -> String {
    if entry.8 & FLAT != 0
        && let Some(path) = catalog_path(entry.0, entry.1)
    {
        return path.to_owned();
    }
    let prefix = catalog::TABLE_PREFIXES
        .iter()
        .find(|(table, _)| *table == entry.0)
        .map_or(entry.0, |(_, prefix)| prefix);
    let mut path = format!("{prefix}:{}", entry.1);
    let list = if entry.3 == Kind::LangAlt {
        Some("Alt")
    } else {
        match entry.4 {
            List::Single => None,
            List::Bag => Some("Bag"),
            List::Seq => Some("Seq"),
        }
    };
    if let Some(list) = list {
        path.push_str(&format!("/rdf:{list}/rdf:li 10"));
    }
    path
}

fn uri_of(prefix: &str) -> Option<&'static str> {
    catalog::NAMESPACES
        .iter()
        .find(|(known, _)| *known == prefix)
        .map(|(_, uri)| *uri)
}

/// Matches `path` with any list index in place of each index.
fn same_but_indices(pattern: &str, path: &str) -> bool {
    let (mut a, mut b) = (pattern.split(' '), path.split(' '));
    let first = (a.next(), b.next());
    if first.0 != first.1 {
        return false;
    }
    loop {
        match (a.next(), b.next()) {
            (None, None) => return true,
            (Some(x), Some(y)) => {
                // each piece after a space starts with the index digits
                fn split(s: &str) -> (usize, &str) {
                    let end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
                    (end, &s[end..])
                }
                let ((xd, xr), (yd, yr)) = (split(x), split(y));
                if xd == 0 || yd == 0 || xr != yr {
                    return false;
                }
            }
            _ => return false,
        }
    }
}

/// Replaces the last list index of `path`, or the one before the last for
/// `second_last`, returning the index and its byte range.
fn last_index(path: &str, second_last: bool) -> Option<(String, usize, usize)> {
    let mut found: Vec<(usize, usize)> = Vec::new();
    let bytes = path.as_bytes();
    for (at, byte) in bytes.iter().enumerate() {
        if *byte == b' ' {
            let end = at
                + 1
                + bytes[at + 1..]
                    .iter()
                    .take_while(|b| b.is_ascii_digit())
                    .count();
            if end > at + 1 {
                found.push((at + 1, end));
            }
        }
    }
    let pick = if second_last {
        // `.* (\d+)(.*? \d+)`: the index before the last one
        found.len().checked_sub(2).map(|i| found[i])
    } else {
        found.last().copied()
    }?;
    Some((path[pick.0..pick.1].to_owned(), pick.0, pick.1))
}

fn bump(index: &str) -> String {
    let next = index
        .get(1..)
        .and_then(|n| n.parse::<u64>().ok())
        .unwrap_or(0)
        + 1;
    format!("{}{next}", next.to_string().len())
}

/// A captured property: its value as written and its attributes.
type Captured = (String, BTreeMap<String, String>);

struct Packet {
    capture: BTreeMap<String, Captured>,
    ns_used: Vec<(String, String)>,
    about: String,
    no_xpacket: bool,
    bom: bool,
    xml: bool,
    no_xmpmeta: bool,
}

fn capture(data: &[u8]) -> Result<Packet, String> {
    let data = decode(data);
    let without_bom = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&data);
    let xml = without_bom.starts_with(b"<?xml ");
    let bare_rdf = without_bom.starts_with(b"<rdf:RDF");
    let no_xpacket = xml
        || bare_rdf
        || !without_bom.starts_with(b"<?xpacket begin=")
            && [
                &b"<x:xmpmeta"[..],
                b"<x:xapmeta",
                b"<xmp:xmpmeta",
                b"<xmp:xapmeta",
            ]
            .iter()
            .any(|tag| without_bom.windows(tag.len()).any(|w| w == *tag));
    let lookup = lookup();
    let known = |prefix: &str| lookup.prefixes.contains_key(prefix);
    let mut parser = Parser::new(&data, &lookup.uri2ns, &known).capturing();
    parser.element(0, data.len(), &mut Vec::new());
    if let Some(warning) = parser.warnings.iter().find(|w| !w.starts_with("[minor]")) {
        return Err(warning.clone());
    }
    let mut packet = Packet {
        capture: BTreeMap::new(),
        ns_used: parser.ns_used,
        about: parser.about.unwrap_or_default(),
        no_xpacket,
        bom: data.starts_with(b"\xef\xbb\xbf"),
        xml,
        no_xmpmeta: false,
    };
    let mut error = parser.error;
    for event in parser.events {
        let Event::Capture(mut props, value, attrs) = event else {
            continue;
        };
        if props.len() <= 2 {
            continue;
        }
        if props[0] == "rdf:RDF" && is_description(&props[1]) {
            packet.no_xmpmeta = true;
            props.insert(0, "x:xmpmeta".into());
        }
        let enclosed = matches!(props[0].as_str(), "x:xmpmeta" | "x:xapmeta")
            && props[1] == "rdf:RDF"
            && is_description(&props[2]);
        if !enclosed {
            error = Some(format!(
                "Improperly enclosed XMP property: {}",
                props.join("/")
            ));
            continue;
        }
        if props.len() <= 3
            || matches!(
                props.last().map(String::as_str),
                Some("rdf:Bag" | "rdf:Seq" | "rdf:Alt")
            )
        {
            continue;
        }
        let path = props[3..].join("/");
        match packet.capture.entry(path) {
            std::collections::btree_map::Entry::Occupied(taken) => {
                error = Some(format!("Duplicate XMP property: {}", taken.key()));
            }
            std::collections::btree_map::Entry::Vacant(slot) => {
                slot.insert((value, attrs));
            }
        }
    }
    match error {
        Some(error) => Err(error),
        None => Ok(packet),
    }
}

fn is_description(prop: &str) -> bool {
    prop == DESCRIPTION || prop.starts_with("rdf:Description ")
}

impl Packet {
    fn uri(&self, prefix: &str) -> Option<String> {
        self.ns_used
            .iter()
            .find(|(used, _)| used == prefix)
            .map(|(_, uri)| uri.clone())
            .or_else(|| uri_of(prefix).map(str::to_owned))
    }

    /// The reference's `ConformPathToNamespace`: use the packet's own prefix
    /// for a namespace it already declares.
    fn conform(&self, path: &str) -> String {
        path.split('/')
            .map(|prop| {
                let Some((ns, tag)) = prop.split_once(':') else {
                    return prop.to_owned();
                };
                if self.ns_used.iter().any(|(used, _)| used == ns) {
                    return prop.to_owned();
                }
                let Some(uri) = uri_of(ns) else {
                    return prop.to_owned();
                };
                self.ns_used
                    .iter()
                    .find(|(_, used)| used == uri)
                    .map_or_else(|| prop.to_owned(), |(used, _)| format!("{used}:{tag}"))
            })
            .collect::<Vec<_>>()
            .join("/")
    }
}

/// Properties the reference writes last, in their own descriptions, so
/// they can move to extended XMP.
const EXTENDED_FIRST: &[&str] = &[
    "photoshop:History",
    "xap:Thumbnails",
    "xmp:Thumbnails",
    "crs",
    "crss",
];
/// Properties bigger than this also go last.
const NEW_DESCRIPTION_SIZE: usize = 10240;

fn xmp_open(toolkit: &str) -> String {
    let attr = if toolkit.is_empty() {
        String::new()
    } else {
        format!(" x:xmptk='{}'", escape(toolkit))
    };
    format!("<x:xmpmeta xmlns:x='adobe:ns:meta/'{attr}>\n")
}

/// The serialized packet up to its closing elements, with the offsets of its
/// descriptions and of the first one meant for extended XMP.
struct Serialized {
    text: String,
    starts: Vec<usize>,
    extended_start: Option<usize>,
}

/// Serializes the captured properties in the reference's default (not
/// compact) layout.
fn serialize(packet: &Packet, toolkit: &str, reorder: bool) -> Result<Serialized, String> {
    let mut out = String::new();
    if !packet.no_xpacket {
        out.push_str(PACKET_OPEN);
    } else if packet.bom {
        out.push('\u{feff}');
    }
    if packet.xml {
        out.push_str("<?xml version='1.0' encoding='UTF-8'?>\n");
    }
    if !packet.no_xmpmeta {
        out.push_str(&xmp_open(toolkit));
    }
    out.push_str(RDF_OPEN);
    let mut sorted: Vec<&String> = packet.capture.keys().collect();
    sorted.sort_by(|a, b| sort_paths(a, b));
    // group paths by their top property and move large groups last
    let mut paths: Vec<&String> = Vec::new();
    let mut last: Vec<&String> = Vec::new();
    let mut group: Vec<&String> = Vec::new();
    let mut group_prop = "";
    let mut group_ns = "";
    let mut size = 0;
    let top = |path: &str| -> (usize, usize) {
        let prop = path.find('/').unwrap_or(path.len());
        let ns = path
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
            .count();
        (prop, ns)
    };
    for path in sorted.iter().map(|p| Some(*p)).chain([None]) {
        let (prop, ns) = path.map_or(("", ""), |path| {
            let (prop, ns) = top(path);
            (&path[..prop], &path[..ns])
        });
        if let Some(path) = path.filter(|_| prop == group_prop) {
            group.push(path);
        } else {
            // only a size-limited packet moves properties
            if reorder
                && (EXTENDED_FIRST.contains(&group_prop)
                    || EXTENDED_FIRST.contains(&group_ns)
                    || size > NEW_DESCRIPTION_SIZE)
            {
                last.append(&mut group);
            } else {
                paths.append(&mut group);
            }
            let Some(path) = path else {
                break;
            };
            group.push(path);
            (group_prop, group_ns, size) = (prop, ns, 0);
        }
        size += path.map_or(0, |path| packet.capture[path].0.len());
    }

    let mut body = String::new();
    let mut current: Vec<String> = Vec::new();
    let mut ns_current: BTreeMap<String, String> = BTreeMap::new();
    let mut starts = Vec::new();
    let mut extended_start = None;
    let close = |current: &mut Vec<String>, out: &mut String, body: &mut String| {
        let prop = current.pop().expect("open property");
        let prop = prop.split(' ').next().unwrap_or_default().to_owned();
        body.push_str(&format!("{}</{prop}>\n", " ".repeat(current.len() + 1)));
        if current.is_empty() {
            out.push_str(">\n");
            out.push_str(body);
            body.clear();
        }
    };
    let mut queue: std::collections::VecDeque<&String> = paths.into_iter().collect();
    loop {
        let mut new_description = 0;
        if queue.is_empty() {
            if last.is_empty() {
                break;
            }
            queue = std::mem::take(&mut last).into_iter().collect();
            new_description = 2;
        }
        let path = queue.pop_front().expect("not empty");
        let mut props: Vec<String> = path.split('/').map(str::to_owned).collect();
        props.insert(0, DESCRIPTION.to_owned());
        let mut ns_new: BTreeMap<String, String> = BTreeMap::new();
        for prop in &props {
            let Some(at) = prop.rfind(':') else {
                continue;
            };
            let prefix = &prop[..at];
            if prefix == "rdf" {
                continue;
            }
            let Some(uri) = packet.uri(prefix) else {
                if !prefix.is_empty() {
                    return Err(format!("Undefined XMP namespace: {prefix}"));
                }
                continue;
            };
            ns_new.insert(prefix.to_owned(), uri);
            if !ns_current.contains_key(prefix) {
                new_description = 1;
            }
        }
        let mut close_to = 0;
        if new_description > 0 {
            // open the namespaces of following paths that share this one's
            for next in &queue {
                let mut opening = 0;
                for piece in next.split('/') {
                    let Some((prefix, _)) = piece.split_once(':') else {
                        continue;
                    };
                    if prefix == "rdf" {
                        continue;
                    }
                    if ns_new.contains_key(prefix) {
                        opening += 1;
                        continue;
                    }
                    if opening == 0 {
                        break;
                    }
                    let Some(uri) = packet.uri(prefix) else {
                        break;
                    };
                    ns_new.insert(prefix.to_owned(), uri);
                }
                if opening == 0 {
                    break;
                }
            }
        } else {
            while close_to < current.len()
                && close_to < props.len()
                && props[close_to] == current[close_to]
            {
                close_to += 1;
            }
        }
        while current.len() > close_to {
            close(&mut current, &mut out, &mut body);
        }
        if new_description > 0 {
            if new_description == 2 {
                extended_start = Some(out.len());
            }
            starts.push(out.len());
            ns_current = ns_new;
            out.push_str(&format!("\n <{DESCRIPTION} rdf:about='{}'", packet.about));
            for (prefix, uri) in &ns_current {
                out.push_str(&format!("\n  xmlns:{prefix}='{uri}'"));
            }
            current.push(DESCRIPTION.to_owned());
        }
        let (value, attrs) = &packet.capture[path];
        let last_prop = props.len() - 1;
        for n in current.len()..last_prop {
            let prop = props[n].clone();
            current.push(prop.clone());
            let name = prop.split(' ').next().unwrap_or_default();
            body.push_str(&format!("{}<{name}", " ".repeat(current.len())));
            let next = &props[n + 1];
            if name != DESCRIPTION
                && (!next.starts_with("rdf:") || (next == "rdf:type" && n + 1 == last_prop))
            {
                body.push_str(" rdf:parseType='Resource'>\n");
            } else {
                body.push_str(">\n");
            }
        }
        let name = props[last_prop].split(' ').next().unwrap_or_default();
        body.push_str(&format!("{}<{name}", " ".repeat(current.len() + 1)));
        for (attr, attr_value) in attrs {
            let quote = if attr_value.contains('\'') { '"' } else { '\'' };
            body.push_str(&format!(" {attr}={quote}{attr_value}{quote}"));
        }
        if value.is_empty() {
            body.push_str("/>\n");
        } else {
            body.push_str(&format!(">{value}</{name}>\n"));
        }
    }
    while !current.is_empty() {
        close(&mut current, &mut out, &mut body);
    }
    Ok(Serialized {
        text: out,
        starts,
        extended_start,
    })
}

/// The reference's `LimitXMPSize`: keep the smallest descriptions in the
/// main packet and move the rest to extended XMP, named by its MD5.
fn limit(
    serialized: &mut Serialized,
    max_len: usize,
    about: &str,
    toolkit: &str,
) -> Option<(String, String)> {
    let data = &serialized.text;
    if data.len() < max_len || serialized.starts.is_empty() {
        return None;
    }
    let extended_start = serialized.extended_start.unwrap_or(data.len());
    let mut bounds = serialized.starts.clone();
    bounds.push(data.len());
    let mut main = data[..bounds[0]].to_owned();
    let zeros = "0".repeat(32);
    main.push_str(&format!(
        "\n <{DESCRIPTION} rdf:about='{about}'\n  xmlns:xmpNote='http://ns.adobe.com/xmp/note/'>\n  <xmpNote:HasExtendedXMP>{zeros}</xmpNote:HasExtendedXMP>\n </{DESCRIPTION}>\n"
    ));
    let mut sized: Vec<(usize, usize)> = bounds.windows(2).map(|w| (w[0], w[1] - w[0])).collect();
    // a stable sort, smallest first, as the reference's
    sized.sort_by_key(|(_, size)| *size);
    let mut extended = xmp_open(toolkit) + RDF_OPEN;
    for later in [false, true] {
        for (start, size) in &sized {
            if (*start >= extended_start) != later {
                continue;
            }
            let piece = &data[*start..start + size];
            if main.len() + size > max_len {
                extended.push_str(piece);
            } else {
                main.push_str(piece);
            }
        }
    }
    extended.push_str(RDF_CLOSE);
    extended.push_str(XMP_CLOSE);
    let guid: String = md5::Md5::digest(extended.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect();
    serialized.text = main.replacen(&zeros, &guid, 1);
    Some((extended, guid))
}

fn sort_paths(a: &str, b: &str) -> std::cmp::Ordering {
    // `TypeFirst`: compare a path ending in rdf:type without that suffix
    let cut = |s: &str| -> Option<usize> { s.ends_with("rdf:type").then(|| s.len() - 8) };
    match (cut(a), cut(b)) {
        (Some(at), None) => a[..at].cmp(b),
        (None, Some(at)) => a.cmp(&b[..at]),
        _ => a.cmp(b),
    }
}

/// One tag's edit: its target and new values (`None` removes).
struct Change {
    target: Target,
    /// The escaped values to write.
    values: Option<Vec<String>>,
    /// `None` replaces every value; otherwise only the unescaped values
    /// listed go, and an empty list adds without replacing anything.
    only: Option<Vec<String>>,
    /// Shifts the existing value instead of writing `values`.
    shift: Option<Shift>,
    edits: Vec<usize>,
    /// Edit the tag only where it already exists, as the reference does for
    /// the same name in namespaces other than the preferred one.
    edit_only: bool,
}

/// The change for a target, created when it is the first edit of it.
fn change_at(changes: &mut Vec<Change>, target: Target, edit_only: bool) -> usize {
    let key = |change: &Change| {
        std::ptr::eq(change.target.entry, target.entry) && change.target.lang == target.lang
    };
    if let Some(at) = changes.iter().position(key) {
        changes[at].edit_only &= edit_only;
        return at;
    }
    changes.push(Change {
        target,
        values: None,
        only: None,
        shift: None,
        edits: Vec::new(),
        edit_only,
    });
    changes.len() - 1
}

/// A `+=` or `-=` on a single value, as the reference's `Shift` new value.
enum Shift {
    Number(f64),
    /// A date/time shift string with its direction sign.
    Time(String),
}

impl Shift {
    fn new(entry: &Entry, edit: &Edit) -> Result<Self, &'static str> {
        let (Edit::AddItems(_, value) | Edit::RemoveItems(_, value)) = edit else {
            unreachable!("only item edits shift");
        };
        let amount = match value {
            Value::Text(text) => text.clone(),
            Value::Unsigned(_) | Value::Signed(_) | Value::Float(_) => value.to_string(),
            _ => return Err("expected one shift value"),
        };
        if entry.3 == Kind::Date {
            let sign = if matches!(edit, Edit::RemoveItems(..)) {
                '-'
            } else {
                '+'
            };
            let shift = format!("{sign}{amount}");
            crate::shift::check_time(&shift).map_err(|_| "invalid date/time shift")?;
            Ok(Self::Time(shift))
        } else if crate::number::is_float(&amount) {
            Ok(Self::Number(
                amount
                    .parse()
                    .map_err(|_| "the shift value is not a number")?,
            ))
        } else {
            Err("the shift value is not a number")
        }
    }
}

/// The reference's `ConvertXMPDate`: an XMP date in EXIF form.
fn exif_date(value: &str) -> String {
    static FULL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(\d{4})-(\d{2})-(\d{2})T(\d{2}:\d{2})(:\d{2})?(\S*)$").expect("XMP date")
    });
    static DATE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\d{4}(-\d{2}){0,2}").expect("XMP date"));
    if let Some(parts) = FULL.captures(value) {
        let part = |index| {
            parts
                .get(index)
                .map_or("", |found: regex::Match<'_>| found.as_str())
        };
        format!(
            "{}:{}:{} {}{}{}",
            part(1),
            part(2),
            part(3),
            part(4),
            part(5),
            part(6)
        )
    } else if DATE.is_match(value) {
        value.replace('-', ":")
    } else {
        value.to_owned()
    }
}

/// The escaped value a shift gives the existing escaped `old`, or `None`
/// when it cannot shift or changes nothing.
fn shifted(
    old: &str,
    entry: &Entry,
    lang: Option<&str>,
    shift: &Shift,
    warnings: &mut Vec<String>,
) -> Option<String> {
    let text = unescape(old);
    // a lang-alt alternative has the language in its name
    let name = lang.map_or_else(|| entry.2.to_owned(), |lang| format!("{}-{lang}", entry.2));
    let shifted = match shift {
        Shift::Time(shift) => crate::shift::time(&exif_date(&text), shift)
            .map_err(|error| format!("{error} when shifting {name}")),
        Shift::Number(delta) => {
            // a rational shifts as its quotient
            let number = match text.split_once('/') {
                Some((n, d)) if entry.3 == Kind::Rational => n
                    .parse::<f64>()
                    .ok()
                    .zip(d.parse::<f64>().ok())
                    .map(|(n, d)| n / d),
                _ => crate::number::is_float(&text)
                    .then(|| text.parse().ok())
                    .flatten(),
            };
            number
                .map(|number| crate::number::perl(number + delta))
                .ok_or_else(|| format!("Can't shift {name} (not a number)"))
        }
    };
    let shifted = match shifted {
        Ok(shifted) => shifted,
        Err(message) => {
            if !warnings.contains(&message) {
                warnings.push(message);
            }
            return None;
        }
    };
    let new = check(entry.3, &Value::Text(shifted))
        .map(|text| escape(&text))
        .ok()?;
    (new != old).then_some(new)
}

/// The same tag name in the other namespaces that write it.
fn related(target: &Target) -> Vec<Target> {
    catalog::TAGS
        .iter()
        .filter(|entry| {
            !std::ptr::eq(*entry, target.entry)
                && entry.2.eq_ignore_ascii_case(target.entry.2)
                && entry.8 & NOT_WRITABLE == 0
                && (target.lang.is_none() || entry.3 == Kind::LangAlt)
        })
        .map(|entry| Target {
            entry,
            lang: target.lang.clone(),
        })
        .collect()
}

/// A rewritten packet and the extended XMP it needs, by GUID.
pub(crate) struct Rewritten {
    pub packet: Vec<u8>,
    pub extended: Option<(String, Vec<u8>)>,
}

/// Where a packet is written, which decides its layout as in the
/// reference's `WriteXMP`.
#[derive(Clone, Copy)]
pub(crate) enum Carrier {
    /// A size-limited segment such as JPEG APP1: large properties go last
    /// and may move to extended XMP.
    Segment(usize),
    /// A block inside another file, such as a TIFF tag: padded, no limit.
    Embedded,
    /// PNG packets are read-only and omit padding.
    ReadOnly,
    /// An XMP file: never padded, and kept when it is empty.
    File,
}

/// Applies XMP edits to an existing packet, or creates one. Returns the new
/// packet (empty to remove the segment) when anything changed, and which
/// edits applied. The edits flagged in `edit_only` (missing entries mean
/// false) change only tags that already exist.
pub(crate) fn apply(
    existing: Option<&[u8]>,
    edits: &[&Edit],
    edit_only: &[bool],
    toolkit: &str,
    carrier: Carrier,
    warnings: &mut Vec<String>,
) -> Result<(Option<Rewritten>, Vec<bool>), Error> {
    let max_len = match carrier {
        Carrier::Segment(max) => Some(max),
        Carrier::Embedded | Carrier::ReadOnly | Carrier::File => None,
    };
    let mut packet = match existing.filter(|data| !data.is_empty()) {
        Some(data) => capture(data)
            .map_err(|_| Error::UnsafeRewrite("XMP that the reference cannot rewrite"))?,
        None => Packet {
            capture: BTreeMap::new(),
            ns_used: Vec::new(),
            about: String::new(),
            no_xpacket: false,
            bom: false,
            xml: false,
            no_xmpmeta: false,
        },
    };

    // the last edit of a tag wins; outcomes are shared by its edits
    let mut changes: Vec<Change> = Vec::new();
    for (index, edit) in edits.iter().enumerate() {
        let (selector, value) = match edit {
            Edit::Set(selector, value)
            | Edit::AddItems(selector, value)
            | Edit::RemoveItems(selector, value) => (selector, Some(value)),
            Edit::Remove(selector) => (selector, None),
            Edit::ClearExif => unreachable!("routed to EXIF"),
        };
        let primary = resolve(selector).ok_or_else(|| Error::UnsupportedTag(selector.clone()))?;
        let first = edit_only.get(index).copied().unwrap_or(false);
        let others = related(&primary);
        // the reference creates every tag of the name when all are avoided,
        // and otherwise only edits the avoided copies that exist
        let all_avoided = primary.entry.8 & AVOID != 0;
        let targets = std::iter::once((primary, first))
            .chain(others.into_iter().map(|t| (t, first || !all_avoided)));
        for (target, edit_only) in targets {
            let entry = target.entry;
            // a single value takes `+=` as a shift and a date `-=` too
            let shifts = entry.4 == List::Single
                && (matches!(edit, Edit::AddItems(..))
                    || (matches!(edit, Edit::RemoveItems(..)) && entry.3 == Kind::Date));
            if shifts {
                let shift = match Shift::new(entry, edit) {
                    Ok(shift) => shift,
                    // a copy is only shifted where it can be
                    Err(_) if edit_only => continue,
                    Err(reason) => {
                        return Err(Error::InvalidValue {
                            tag: selector.clone(),
                            reason,
                        });
                    }
                };
                let at = change_at(&mut changes, target, edit_only);
                let change = &mut changes[at];
                change.edits.push(index);
                change.only.get_or_insert_default();
                // the last shift wins and replaces any values
                change.shift = Some(shift);
                continue;
            }
            let values = value
                .map(|value| {
                    let items: Vec<&Value> = match value {
                        Value::List(items) if entry.4 != List::Single => items.iter().collect(),
                        other => vec![other],
                    };
                    items
                        .into_iter()
                        .map(|item| {
                            check(entry.3, item).map_err(|reason| Error::InvalidValue {
                                tag: selector.clone(),
                                reason,
                            })
                        })
                        .collect::<Result<Vec<_>, _>>()
                })
                .transpose();
            // a value another namespace cannot hold only stops the edit there
            let values = match values {
                Ok(values) => values,
                Err(_) if edit_only => continue,
                Err(error) => return Err(error),
            };
            let at = change_at(&mut changes, target, edit_only);
            let change = &mut changes[at];
            change.edits.push(index);
            let escaped =
                || -> Vec<String> { values.iter().flatten().map(|text| escape(text)).collect() };
            // like the reference's new-value hash: a later set replaces
            // earlier values unless items were added or removed
            match edit {
                Edit::Remove(_) => {
                    change.values = None;
                    change.only = None;
                    change.shift = None;
                }
                Edit::Set(..) if change.only.is_none() => change.values = Some(escaped()),
                Edit::Set(..) | Edit::AddItems(..) => {
                    change.only.get_or_insert_default();
                    change.values.get_or_insert_default().extend(escaped());
                }
                Edit::RemoveItems(..) => change
                    .only
                    .get_or_insert_default()
                    .extend(values.into_iter().flatten()),
                Edit::ClearExif => unreachable!("routed to EXIF"),
            }
        }
    }
    // plain tags by name, then lang-alt alternatives in edit order
    let name = |change: &Change| change.target.entry.2;
    let (mut plain, langs): (Vec<_>, Vec<_>) = changes
        .into_iter()
        .partition(|change| change.target.lang.is_none());
    plain.sort_by(|a, b| name(a).cmp(name(b)));

    // writes never keep the extended XMP marker; it is recreated when needed
    packet.capture.remove("xmpNote:HasExtendedXMP");
    let mut applied = vec![false; edits.len()];
    let mut changed = false;
    let mut lang_state = LangState::default();
    for change in plain.into_iter().chain(langs) {
        let done = apply_one(&mut packet, &change, &mut lang_state, warnings)?;
        changed |= done;
        for index in &change.edits {
            applied[*index] |= done;
        }
    }
    if !changed {
        return Ok((None, applied));
    }
    // an XMP file keeps its packet even when it is empty
    if packet.capture.is_empty() && !matches!(carrier, Carrier::File) {
        let empty = Rewritten {
            packet: Vec::new(),
            extended: None,
        };
        return Ok((Some(empty), applied));
    }
    let mut serialized = serialize(&packet, toolkit, max_len.is_some())
        .map_err(|_| Error::UnsafeRewrite("XMP with an undefined namespace"))?;
    // room for the closing elements
    let room = max_len.map(|max| max - (RDF_CLOSE.len() + XMP_CLOSE.len() + PACKET_CLOSE.len()));
    let extended = room.and_then(|room| limit(&mut serialized, room, &packet.about, toolkit));
    let mut out = serialized.text;
    // an XMP file is never padded
    let no_padding = match room {
        Some(room) => out.len() + 101 * PADDING_LINES > room,
        None => matches!(carrier, Carrier::File | Carrier::ReadOnly),
    };
    out.push_str(RDF_CLOSE);
    if !packet.no_xmpmeta {
        out.push_str(XMP_CLOSE);
    }
    if !packet.no_xpacket {
        if !no_padding {
            for _ in 0..PADDING_LINES {
                out.push_str(&" ".repeat(100));
                out.push('\n');
            }
        }
        out.push_str(if matches!(carrier, Carrier::ReadOnly) {
            "<?xpacket end='r'?>"
        } else {
            PACKET_CLOSE
        });
    }
    if max_len.is_some_and(|max| out.len() > max) {
        return Err(Error::UnsafeRewrite("XMP larger than one segment"));
    }
    Ok((
        Some(Rewritten {
            packet: out.into_bytes(),
            extended: extended.map(|(data, guid)| (guid, data.into_bytes())),
        }),
        applied,
    ))
}

/// State the reference keeps between lang-alt tags of one property.
#[derive(Default)]
struct LangState {
    path: Option<String>,
    deleted: HashMap<String, Vec<String>>,
    all: Vec<String>,
    first_new: Option<String>,
}

/// The reference's repair of an existing tag's property path when no value is
/// at the expected one: wrong tag ID case and wrong or missing list types are
/// fixed at each containing structure, then at the tag. Returns whether it
/// changed the packet.
fn repair_path(
    capture: &mut BTreeMap<String, Captured>,
    path: &mut String,
    chain: &[(String, String)],
    warnings: &mut Vec<String>,
) -> bool {
    static INDEX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r" [0-9]+").expect("valid regex"));
    const LISTS: [&str; 3] = ["/rdf:Bag/", "/rdf:Seq/", "/rdf:Alt/"];
    const ANY_LIST: &str = "/rdf:(?:Bag|Seq|Alt)/";
    if capture.contains_key(path.as_str()) {
        return false;
    }
    let mut changed = false;
    for (at, (fix_path, tag)) in chain.iter().enumerate() {
        let last = at + 1 == chain.len();
        let quoted = INDEX
            .replace_all(&regex::escape(fix_path), " [0-9]+")
            .into_owned();
        let mut pattern = quoted.clone();
        let mut ok = quoted.clone();
        let mut ok2: Option<String> = None;
        if LISTS.iter().any(|list| pattern.contains(list)) {
            for list in LISTS {
                pattern = pattern.replace(list, ANY_LIST);
            }
            // also a missing bottom-level list
            let bottom = format!("{ANY_LIST}rdf:li [0-9]+");
            if let Some(stripped) = pattern.strip_suffix(&bottom) {
                pattern = stripped.to_owned();
                if last {
                    pattern.push_str("(?:/.*)?");
                }
            }
        } else if last {
            ok2 = Some(quoted.clone());
            // a property in a list that should not be
            pattern.push_str("(?:/rdf:(?:Bag|Seq|Alt)/rdf:li [0-9]+)?");
        }
        if !last {
            pattern.push_str("(?:/.*)?");
            ok.push_str("(?:/.*)?");
        }
        let matcher = Regex::new(&format!("(?i)^(?:{pattern})$")).expect("valid regex");
        let matches: Vec<String> = capture
            .keys()
            .filter(|key| matcher.is_match(key))
            .cloned()
            .collect();
        let Some(first) = matches.first() else {
            break;
        };
        let exact = |pattern: &str, text: &str| {
            Regex::new(&format!("^(?:{pattern})$")).is_ok_and(|re| re.is_match(text))
        };
        if exact(&ok, first) {
            if last {
                first.clone_into(path);
            }
            continue;
        }
        let fix_props: Vec<&str> = fix_path.split('/').collect();
        let mut fixed_paths: Vec<String> = Vec::new();
        let mut error = false;
        for found in &matches {
            let mut props: Vec<&str> = found.split('/').collect();
            // remove superfluous list properties if necessary
            if ok2.is_some() && props.len() > fix_props.len() {
                props.truncate(fix_props.len());
            }
            for (index, fix) in fix_props.iter().enumerate() {
                match props.get(index) {
                    None => props.push(fix),
                    Some(prop)
                        if prop == fix
                            || prop.rsplit_once(' ').is_some_and(|(_, n)| {
                                !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())
                            }) => {}
                    Some(_) => props[index] = fix,
                }
            }
            let fixed = props.join("/");
            error |=
                fixed_paths.contains(&fixed) || (capture.contains_key(&fixed) && *found != fixed);
            fixed_paths.push(fixed);
        }
        let wrong = if fixed_paths[0].eq_ignore_ascii_case(first) {
            "tag ID case"
        } else {
            "list type"
        };
        if error {
            warnings.push(format!(
                "Incorrect {wrong} for existing {tag} (not changed)"
            ));
            continue;
        }
        let mut did_fix = false;
        for (found, fixed) in matches.iter().zip(&fixed_paths) {
            if found == fixed {
                continue;
            }
            let mut value = capture.remove(found).expect("matched property");
            // an incorrect lang-alt list loses its language
            if ok2.as_deref().is_some_and(|ok2| !exact(ok2, found)) {
                value.1.remove("xml:lang");
            }
            capture.insert(fixed.clone(), value);
            did_fix = true;
        }
        if last && !capture.contains_key(path.as_str()) {
            path.clone_from(&fixed_paths[0]);
        }
        if did_fix {
            warnings.push(format!("[minor] Fixed incorrect {wrong} for {tag}"));
            changed = true;
        }
    }
    changed
}

/// One pass of the reference's edit loop for a simple tag. Returns whether it
/// changed the packet.
fn apply_one(
    packet: &mut Packet,
    change: &Change,
    state: &mut LangState,
    warnings: &mut Vec<String>,
) -> Result<bool, Error> {
    let entry = change.target.entry;
    let lang_alt = entry.3 == Kind::LangAlt;
    let is_list = entry.4 != List::Single;
    let lang_code = change.target.lang.as_deref();
    let mut path = packet.conform(&property_path(entry));
    let chain: Vec<(String, String)> = repair_chain(entry)
        .into_iter()
        .map(|(fix, tag)| (packet.conform(&fix), tag))
        .collect();
    let capture = &mut packet.capture;
    let mut changed = repair_path(capture, &mut path, &chain, warnings);
    if let Some(shift) = &change.shift {
        if !lang_alt {
            let Some((old, attrs)) = capture.get(&path) else {
                return Ok(changed);
            };
            let Some(new) = shifted(old, entry, lang_code, shift, warnings) else {
                return Ok(changed);
            };
            let mut attrs = attrs.clone();
            attrs.remove("rdf:value");
            attrs.remove("rdf:resource");
            capture.insert(path, (new, attrs));
            return Ok(true);
        }
        // the reference shifts the alternative in the edited language and
        // writes the result as a set of that language
        let lang = lang_code.unwrap_or("x-default").to_ascii_lowercase();
        let found = capture.iter().find(|(key, (_, attrs))| {
            (**key == path || same_but_indices(&path, key))
                && attrs
                    .get("xml:lang")
                    .map_or("x-default".into(), |l| l.to_ascii_lowercase())
                    == lang
        });
        let Some(new) =
            found.and_then(|(_, (old, _))| shifted(old, entry, lang_code, shift, warnings))
        else {
            return Ok(changed);
        };
        let set = Change {
            target: Target {
                entry,
                lang: change.target.lang.clone(),
            },
            values: Some(vec![new]),
            only: None,
            shift: None,
            edits: Vec::new(),
            edit_only: change.edit_only,
        };
        return Ok(apply_one(packet, &set, state, warnings)? || changed);
    }
    let mut del_paths: Vec<String> = Vec::new();
    let new_lang = lang_code.unwrap_or("x-default").to_ascii_lowercase();
    if lang_alt {
        if state.path.as_deref() == Some(path.as_str()) {
            del_paths = state.deleted.get(&new_lang).cloned().unwrap_or_default();
        } else {
            *state = LangState {
                path: Some(path.clone()),
                ..LangState::default()
            };
        }
        let mut resort = false;
        for prefix in state.all.clone() {
            if !del_paths.iter().any(|p| p.starts_with(&prefix)) {
                del_paths.push(format!("{prefix}10"));
                resort = true;
            }
        }
        if resort {
            del_paths.sort();
        }
    }
    let mut attrs: BTreeMap<String, String> = BTreeMap::new();
    let mut deleted = false;
    let mut added: Option<(usize, usize)> = None;
    // the reference's IsOverwriting: `None` for every value, else the values
    // that go (none at all when items are only added)
    let only = change.only.as_deref();
    let mut overwrite = only.is_none();
    let existed = capture.contains_key(&path);
    if change.edit_only && !existed && !capture.keys().any(|key| same_but_indices(&path, key)) {
        return Ok(false);
    }
    if let Some((_, old)) = capture.get(&path) {
        attrs = old.clone();
        let mut del_lang = false;
        let mut add_lang: Option<bool> = None;
        let mut old_lang: Option<String> = None;
        let mut langs_here: Vec<(String, String, bool)> = Vec::new();
        let matching: Vec<String> = if path.contains(' ') {
            capture
                .keys()
                .filter(|key| same_but_indices(&path, key))
                .cloned()
                .collect()
        } else {
            vec![path.clone()]
        };
        let mut lang_pattern: Option<String> = None;
        // adding items alone keeps every existing one
        let matching = if only.is_some_and(<[String]>::is_empty) {
            Vec::new()
        } else {
            matching
        };
        for found in matching {
            let Some((found_value, found_attrs)) = capture.get(&found) else {
                continue;
            };
            let (found_value, found_attrs) = (unescape(found_value), found_attrs.clone());
            let goes =
                |overwrite: bool| overwrite || only.is_some_and(|only| only.contains(&found_value));
            if lang_alt {
                let lang = found_attrs
                    .get("xml:lang")
                    .map_or_else(|| "x-default".to_owned(), |l| l.to_ascii_lowercase());
                old_lang = Some(lang.clone());
                let base = found
                    .trim_end_matches(|c: char| c.is_ascii_digit())
                    .to_owned();
                if lang_pattern.as_deref() != Some(base.as_str()) {
                    // another structure starts over with the requested overwrite
                    overwrite = only.is_none();
                    lang_pattern = Some(base.clone());
                }
                langs_here.push((base.clone(), lang.clone(), true));
                if add_lang.is_none() {
                    add_lang = Some(change.values.is_some());
                }
                if !overwrite {
                    if lang != new_lang {
                        continue;
                    }
                    add_lang = Some(goes(false));
                    if add_lang == Some(false) {
                        continue;
                    }
                }
                if lang == "x-default" && lang_code.is_none() {
                    del_lang = true;
                    overwrite = true;
                } else if lang_code.is_some() && !del_lang && lang != new_lang {
                    continue;
                }
                if let Some(here) = langs_here
                    .iter_mut()
                    .rev()
                    .find(|(b, l, _)| *b == base && *l == lang)
                {
                    here.2 = false;
                }
            } else if !goes(overwrite) {
                continue;
            }
            if del_paths.is_empty() {
                attrs = found_attrs;
            }
            let lang = old_lang.clone().unwrap_or_default();
            if !lang_alt || lang == new_lang {
                del_paths.push(found.clone());
            } else {
                state.deleted.entry(lang).or_default().push(found.clone());
            }
            if del_lang {
                let base = found
                    .trim_end_matches(|c: char| c.is_ascii_digit())
                    .to_owned();
                if !state.all.contains(&base) {
                    state.all.push(base);
                }
            }
            capture.remove(&found);
            changed = true;
            // an rdf:type left alone in its structure goes too
            if let Some((parent, _)) = found.rsplit_once('/') {
                let type_path = format!("{parent}/rdf:type");
                if capture.contains_key(&type_path)
                    && capture
                        .keys()
                        .filter(|key| key.starts_with(&format!("{parent}/")))
                        .count()
                        == 1
                {
                    capture.remove(&type_path);
                }
            }
        }
        if del_paths.is_empty() && !is_list && add_lang != Some(true) {
            return Ok(changed);
        }
        if !del_paths.is_empty() {
            path = del_paths.remove(0);
            while capture.contains_key(&path) {
                let Some((index, start, end)) = last_index(&path, false) else {
                    break;
                };
                path.replace_range(start..end, &bump(&index));
            }
            deleted = true;
        } else {
            if !is_list && old_lang.is_none() {
                return Ok(changed);
            }
            // step past a list that already has this language
            if lang_alt {
                let has = langs_here.iter().any(|(base, lang, kept)| {
                    path.starts_with(base.as_str()) && *lang == new_lang && *kept
                });
                if has && let Some((index, start, end)) = last_index(&path, true) {
                    path.replace_range(start..end, &bump(&index));
                }
            }
            let Some((_, start, end)) = last_index(&path, false) else {
                return Ok(changed);
            };
            added = Some((start, end));
        }
    } else if lang_alt && change.values.is_some() {
        // creating: a new lang-alt list starts at the first new path
        if let Some(first) = &state.first_new {
            path = first.clone();
        }
    }
    if let Some((start, end)) = added {
        let mut len = end - start;
        let mut next = path[start + 1..end].parse::<u64>().unwrap_or(0) + 1;
        if overwrite && lang_alt && lang_code.is_none() {
            // x-default goes first: shift the existing items down
            let mut saved = capture.remove(&path);
            while let Some(item) = saved {
                let mut moved = path.clone();
                moved.replace_range(
                    start..start + len,
                    &format!("{}{next}", next.to_string().len()),
                );
                saved = capture.insert(moved, item);
                next += 1;
            }
        } else {
            while capture.contains_key(&path) {
                let attempt = format!("{}{next}", next.to_string().len());
                path.replace_range(start..start + len, &attempt);
                len = attempt.len();
                next += 1;
            }
        }
    }
    let creating = change.values.is_some();
    if !(deleted || added.is_some() || (!existed && creating)) {
        return Ok(changed);
    }
    let Some(values) = &change.values else {
        return Ok(changed);
    };
    if values.is_empty() {
        return Ok(changed);
    }
    if lang_alt {
        attrs.insert(
            "xml:lang".into(),
            lang_code.map_or_else(|| "x-default".to_owned(), str::to_owned),
        );
        if added.is_some() {
            state.first_new = Some(path.clone());
        }
    }
    attrs.remove("rdf:value");
    attrs.remove("rdf:resource");
    let mut sub_index: Option<String> = None;
    let mut queue = values.iter();
    let mut value = queue.next();
    while let Some(text) = value {
        let resource = entry.8 & RESOURCE != 0
            && text
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b":/?#[]@!$&'()*+,;=.-_~".contains(&b));
        if resource {
            let mut with = attrs.clone();
            with.insert("rdf:resource".into(), text.clone());
            capture.insert(path.clone(), (String::new(), with));
        } else {
            let warning = format!(
                "[minor] XMP-{}:{} written as a literal because value is not a valid URI",
                entry.0, entry.2
            );
            // the reference reports a warning once
            if entry.8 & RESOURCE != 0 && !warnings.contains(&warning) {
                warnings.push(warning);
            }
            capture.insert(path.clone(), (text.clone(), attrs.clone()));
        }
        changed = true;
        value = queue.next();
        if value.is_none() {
            break;
        }
        let Some((index, start, end)) = last_index(&path, lang_alt) else {
            break;
        };
        let replacement = if let Some(sub) = &sub_index {
            let base = &index[..index.len() - sub.len()];
            let next = sub[1..].parse::<u64>().unwrap_or(0) + 1;
            let sub = format!("{}{next}", next.to_string().len());
            let replacement = format!("{base}{sub}");
            sub_index = Some(sub);
            replacement
        } else if !del_paths.is_empty() {
            path = del_paths.remove(0);
            while capture.contains_key(&path) {
                let Some((index, start, end)) = last_index(&path, false) else {
                    break;
                };
                path.replace_range(start..end, &bump(&index));
            }
            continue;
        } else {
            sub_index = Some("10".into());
            format!("{index}10")
        };
        path.replace_range(start..end, &replacement);
    }
    // a containing structure written as an empty property goes
    if entry.8 & FLAT != 0 {
        let mut parent = path.as_str();
        while let Some((up, _)) = parent.rsplit_once('/') {
            parent = up;
            if let Some((value, _)) = capture.remove(parent)
                && !value.trim().is_empty()
            {
                // the reference's minor error, which stops the write
                return Err(Error::UnsafeRewrite("improperly structured XMP"));
            }
        }
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_check_like_the_reference() {
        assert_eq!(
            check(Kind::Date, &"2024:01:02 03:04:05+01:00".into()).as_deref(),
            Ok("2024-01-02T03:04:05+01:00")
        );
        assert_eq!(
            check(Kind::Date, &"2024:01".into()).as_deref(),
            Ok("2024-01")
        );
        assert_eq!(
            check(Kind::Rational, &Value::Float(0.5)).as_deref(),
            Ok("1/2")
        );
        assert_eq!(check(Kind::Boolean, &"no".into()).as_deref(), Ok("False"));
        assert!(check(Kind::Integer, &"x".into()).is_err());
        assert_eq!(crate::number::rationalize(0.333333333, u32::MAX), (1, 3));
    }

    #[test]
    fn paths_sort_with_type_first() {
        let mut paths = vec!["a:b/a:z", "a:b/rdf:type", "a:b/a:c"];
        paths.sort_by(|a, b| sort_paths(a, b));
        assert_eq!(paths, ["a:b/rdf:type", "a:b/a:c", "a:b/a:z"]);
    }

    #[test]
    fn creates_a_packet() {
        let title = Edit::set(TagSelector::named("Title"), "T");
        let list = Value::List(vec!["a".into(), "b&c".into()]);
        let subject = Edit::set(TagSelector::named("Subject"), list);
        let (packet, applied) = apply(
            None,
            &[&title, &subject],
            &[],
            "tk",
            Carrier::Segment(65504),
            &mut Vec::new(),
        )
        .unwrap();
        let text = String::from_utf8(packet.unwrap().packet).unwrap();
        assert!(text.contains("<rdf:li>b&amp;c</rdf:li>"), "{text}");
        assert!(text.contains("<rdf:li xml:lang='x-default'>T</rdf:li>"));
        assert_eq!(applied, [true, true]);
    }
}
