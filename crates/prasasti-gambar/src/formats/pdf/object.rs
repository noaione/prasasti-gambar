//! PDF objects as the reference's `ExtractObject` returns them: scalars are
//! kept as written (a literal string keeps its brackets and escapes), so an
//! object written again by `WriteObject` keeps its original tokens.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::sync::LazyLock;

use regex::bytes::Regex;

/// A source the reference reads with `ReadLine` and `Read`.
pub(super) trait Source: Read + Seek {}
impl<T: Read + Seek> Source for T {}

/// The reference's `File::RandomAccess` with `$/` set to the file's newline.
pub(super) struct Raf<'a> {
    inner: BufReader<&'a mut dyn Source>,
    pub(super) newline: Vec<u8>,
}

impl<'a> Raf<'a> {
    pub(super) fn new(input: &'a mut dyn Source) -> Self {
        Self {
            inner: BufReader::new(input),
            newline: b"\n".to_vec(),
        }
    }

    pub(super) fn seek(&mut self, pos: u64) -> bool {
        self.inner.seek(SeekFrom::Start(pos)).is_ok()
    }

    pub(super) fn tell(&mut self) -> u64 {
        self.inner.stream_position().unwrap_or(0)
    }

    pub(super) fn len(&mut self) -> u64 {
        let here = self.tell();
        let len = self.inner.seek(SeekFrom::End(0)).unwrap_or(0);
        self.seek(here);
        len
    }

    /// Reads up to `count` bytes, as many as the file holds.
    pub(super) fn read(&mut self, count: u64, out: &mut Vec<u8>) -> usize {
        out.clear();
        let _ = (&mut self.inner).take(count).read_to_end(out);
        out.len()
    }

    /// The next line, ending with the newline (or the end of the file).
    pub(super) fn read_line(&mut self, out: &mut Vec<u8>) -> bool {
        out.clear();
        let last = *self.newline.last().expect("a newline");
        loop {
            match self.inner.read_until(last, out) {
                Ok(0) | Err(_) => return !out.is_empty(),
                Ok(_) if out.ends_with(&self.newline) || out.last() != Some(&last) => {
                    return true;
                }
                Ok(_) => {}
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Object {
    /// An undefined value, such as an empty nested dictionary.
    Undef,
    /// A number, name, boolean, null, literal or hex string, as written.
    Raw(Vec<u8>),
    /// An indirect reference such as `12 0 R`.
    Ref(String),
    Array(Vec<Object>),
    Dict(Box<Dict>),
}

impl Object {
    /// Perl truth: an undefined value, an empty string and `0` are false.
    pub(super) fn truthy(&self) -> bool {
        match self {
            Self::Undef => false,
            Self::Raw(raw) => truthy(raw),
            _ => true,
        }
    }

    pub(super) fn raw(&self) -> Option<&[u8]> {
        match self {
            Self::Raw(raw) => Some(raw),
            _ => None,
        }
    }

    pub(super) fn dict(&self) -> Option<&Dict> {
        match self {
            Self::Dict(dict) => Some(dict),
            _ => None,
        }
    }

    /// The number Perl reads from a scalar; a reference counts as huge,
    /// as its address does.
    pub(super) fn number(&self) -> f64 {
        match self {
            Self::Raw(raw) => number(raw),
            Self::Undef => 0.0,
            _ => f64::MAX,
        }
    }

    /// The text Perl prints for a scalar.
    pub(super) fn text(&self) -> String {
        match self {
            Self::Raw(raw) => latin1(raw),
            Self::Ref(text) => format!("SCALAR({text})"),
            Self::Array(_) => "ARRAY".into(),
            Self::Dict(_) => "HASH".into(),
            Self::Undef => String::new(),
        }
    }
}

pub(super) fn truthy(raw: &[u8]) -> bool {
    !raw.is_empty() && raw != b"0"
}

/// Perl's numeric value of a string: its leading decimal number, or 0.
pub(super) fn number(raw: &[u8]) -> f64 {
    static NUMBER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?-u)^\s*([+-]?(?:\d+\.?\d*(?:[eE][+-]?\d+)?|\.\d+(?:[eE][+-]?\d+)?))")
            .expect("valid regex")
    });
    NUMBER
        .captures(raw)
        .and_then(|caps| std::str::from_utf8(&caps[1]).ok()?.parse().ok())
        .unwrap_or(0.0)
}

pub(super) fn latin1(raw: &[u8]) -> String {
    raw.iter().map(|&byte| char::from(byte)).collect()
}

pub(super) fn unlatin1(text: &str) -> Vec<u8> {
    text.chars().map(|ch| ch as u32 as u8).collect()
}

/// A dictionary with the reference's bookkeeping entries.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Dict {
    /// `_tags`: the entries in their original order.
    pub(super) order: Vec<String>,
    pub(super) entries: BTreeMap<String, Object>,
    pub(super) stream: Option<Vec<u8>>,
    /// `_decrypted`: undefined, 0 or 1.
    pub(super) decrypted: Option<bool>,
    pub(super) filtered: bool,
    /// `_needCrypt`: entries to encrypt again; `*` covers the rest.
    pub(super) need_crypt: Option<BTreeMap<String, bool>>,
    /// `_entry_size` of an xref stream.
    pub(super) entry_size: usize,
}

impl Dict {
    pub(super) fn get(&self, key: &str) -> Option<&Object> {
        self.entries.get(key)
    }

    pub(super) fn truthy(&self, key: &str) -> bool {
        self.get(key).is_some_and(Object::truthy)
    }

    pub(super) fn raw(&self, key: &str) -> Option<&[u8]> {
        self.get(key).and_then(Object::raw)
    }

    pub(super) fn raw_is(&self, key: &str, value: &[u8]) -> bool {
        self.raw(key) == Some(value)
    }

    pub(super) fn number(&self, key: &str) -> f64 {
        self.get(key).map_or(0.0, Object::number)
    }

    pub(super) fn stream_truthy(&self) -> bool {
        self.stream.as_deref().is_some_and(truthy)
    }

    /// Adds an entry with a new key after the existing ones.
    pub(super) fn insert(&mut self, key: &str, value: Object) {
        self.entries.insert(key.to_owned(), value);
    }
}

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid regex")
}

static NESTED: LazyLock<Regex> =
    LazyLock::new(|| regex(r"(?s-u)(\\*)(\(|\)|<{1,2}|>{1,2}|\[|\]|%)"));
static OPENING: LazyLock<Regex> = LazyLock::new(|| regex(r"(?s-u)^\s*(<{1,2}|\[|\()"));
static TOKEN: LazyLock<Regex> = LazyLock::new(|| regex(r"(?s-u)^\s*(\S[^\[(/<>\s]*)\s*"));
static REF_TAIL: LazyLock<Regex> = LazyLock::new(|| regex(r"(?s-u)^(\d+)\s+R"));
static ARRAY_BODY: LazyLock<Regex> = LazyLock::new(|| regex(r"(?s-u)^.*?\[(.*)\]"));
static ITEM: LazyLock<Regex> = LazyLock::new(|| regex(r"(?s-u)\s*(\S[^\[(/<>\s]*)"));
static ITEM_REF: LazyLock<Regex> = LazyLock::new(|| regex(r"(?s-u)^\s+(\d+)\s+R"));
static ENTRY: LazyLock<Regex> =
    LazyLock::new(|| regex(r"(?s-u)(\s*)/([^/\[\]()<>{}\s]+)\s*(\S[^\[(/<>\s]*)"));
static OPENS: LazyLock<Regex> = LazyLock::new(|| regex(r"(?-u)^(<{1,2}|\[|\()"));
static DIGITS: LazyLock<Regex> = LazyLock::new(|| regex(r"(?-u)^\d+$"));

fn closing(open: &[u8]) -> Option<&'static [u8]> {
    match open {
        b"(" => Some(b")"),
        b"[" => Some(b"]"),
        b"<" => Some(b">"),
        b"<<" => Some(b">>"),
        _ => None,
    }
}

/// Port of `ReadToNested`: the data up to and including the delimiter that
/// closes the first one, leaving the rest in `data`. Comments are removed.
pub(super) fn read_to_nested(data: &mut Vec<u8>, mut raf: Option<&mut Raf<'_>>) -> Option<Vec<u8>> {
    let mut delims: Vec<&'static [u8]> = vec![b""];
    let mut pos = 0;
    let mut line = Vec::new();
    loop {
        let Some(caps) = NESTED.captures_at(data, pos) else {
            let raf = raf.as_deref_mut()?;
            if !raf.read_line(&mut line) {
                return None;
            }
            pos = data.len();
            data.extend_from_slice(&line);
            continue;
        };
        let whole = caps.get(0).expect("match");
        pos = whole.end();
        let escapes = caps[1].len();
        let found = caps.get(2).expect("delimiter");
        let token = &data[found.range()];
        if delims[0] == b")" {
            if escapes % 2 == 1 || (token != b"(" && token != b")") {
                continue;
            }
        } else if token == b"%" {
            // removes the comment up to its LF
            let start = pos - 1;
            let end = data[pos..]
                .iter()
                .position(|&byte| byte == b'\n')
                .map_or(data.len(), |at| pos + at);
            data.drain(start..end);
            pos = start;
            continue;
        }
        if let Some(close) = closing(token) {
            delims.insert(0, close);
            continue;
        }
        if token != delims[0] {
            // ">>>" closes a hex string, then the dictionary
            if !(token == b">>" && delims[0] == b">") {
                continue;
            }
            pos -= 1;
        }
        delims.remove(0);
        if !delims[0].is_empty() {
            continue;
        }
        let rest = data.split_off(pos);
        return Some(std::mem::replace(data, rest));
    }
}

/// Port of `ExtractObject`. With `file`, more lines are read from the file
/// as needed and a dictionary's stream is read after it.
pub(super) fn extract<'a>(
    context: &mut dyn ExtractContext<'a>,
    data: &mut Vec<u8>,
    file: bool,
) -> Option<Object> {
    let mut line = Vec::new();
    let (delim, object) = loop {
        if let Some(caps) = OPENING.captures(data) {
            let delim = caps[1].to_vec();
            let start = data
                .iter()
                .position(|&byte| !is_space(byte))
                .unwrap_or(data.len());
            data.drain(..start);
            let raf = if file { Some(context.raf()) } else { None };
            let object = read_to_nested(data, raf)?;
            break (delim, object);
        }
        if let Some(caps) = TOKEN.captures(data) {
            let end = caps.get(0).expect("match").end();
            let mut token = caps[1].to_vec();
            data.drain(..end);
            if DIGITS.is_match(&token)
                && let Some(caps) = REF_TAIL.captures(data)
            {
                // (the reference joins these without a space)
                token.extend_from_slice(&caps[1]);
                token.extend_from_slice(b" R");
                let end = caps.get(0).expect("match").end();
                data.drain(..end);
                return Some(Object::Ref(latin1(&token)));
            }
            return Some(Object::Raw(token));
        }
        if !file || !context.raf().read_line(&mut line) {
            return None;
        }
        data.extend_from_slice(&line);
    };
    match delim.as_slice() {
        b"(" | b"<" => Some(Object::Raw(object)),
        b"[" => Some(array(context, &object)),
        _ => {
            let mut dict = dictionary(context, object, file)?;
            if file {
                stream(context, &mut dict, data);
            }
            Some(Object::Dict(Box::new(dict)))
        }
    }
}

/// The reader services `ExtractObject` uses.
pub(super) trait ExtractContext<'a> {
    fn warn(&mut self, message: String);
    fn raf(&mut self) -> &mut Raf<'a>;
    /// The value of an indirect stream Length, located and checked like
    /// the reference's `LocateObject` and `CheckObject`; `None` when the
    /// stream is left unread.
    fn stream_length(&mut self, reference: &str) -> Option<f64>;
}

fn array<'a>(context: &mut dyn ExtractContext<'a>, object: &[u8]) -> Object {
    let Some(caps) = ARRAY_BODY.captures(object) else {
        return Object::Undef;
    };
    let data = caps[1].to_vec();
    let mut list = Vec::new();
    let mut pos = 0;
    while let Some(caps) = ITEM.captures_at(&data, pos) {
        let found = caps.get(1).expect("item");
        pos = caps.get(0).expect("match").end();
        let value = found.as_bytes();
        if OPENS.is_match(value) {
            let start = found.start();
            let mut buffer = data[start..].to_vec();
            let Some(nested) = read_to_nested(&mut buffer, None) else {
                break;
            };
            pos = start + nested.len();
            let mut nested = nested;
            list.push(extract(context, &mut nested, false).unwrap_or(Object::Undef));
        } else if value[0].is_ascii_digit()
            && let Some(caps) = ITEM_REF.captures(&data[pos..])
        {
            pos += caps.get(0).expect("match").end();
            list.push(Object::Ref(format!(
                "{} {} R",
                latin1(value),
                latin1(&caps[1])
            )));
        } else {
            list.push(Object::Raw(value.to_vec()));
        }
    }
    Object::Array(list)
}

fn dictionary<'a>(
    context: &mut dyn ExtractContext<'a>,
    mut object: Vec<u8>,
    file: bool,
) -> Option<Dict> {
    let mut dict = Dict::default();
    let mut pos = 0;
    while let Some(caps) = ENTRY.captures_at(&object, pos) {
        let tag = latin1(&caps[2]);
        let found = caps.get(3).expect("value");
        pos = caps.get(0).expect("match").end();
        let value = found.as_bytes();
        let value = if OPENS.is_match(value) {
            let start = found.start();
            object.drain(..start);
            let raf = if file { Some(context.raf()) } else { None };
            let Some(mut nested) = read_to_nested(&mut object, raf) else {
                break;
            };
            pos = 0;
            extract(context, &mut nested, false).unwrap_or(Object::Undef)
        } else if value[0].is_ascii_digit()
            && let Some(caps) = ITEM_REF.captures(&object[pos..])
        {
            let text = format!("{} {} R", latin1(value), latin1(&caps[1]));
            pos += caps.get(0).expect("match").end();
            Object::Ref(text)
        } else {
            Object::Raw(value.to_vec())
        };
        if dict.truthy(&tag) {
            context.warn(format!("Duplicate '{tag}' entry in dictionary (ignored)"));
        } else {
            dict.order.push(tag.clone());
            dict.entries.insert(tag, value);
        }
    }
    (!dict.order.is_empty()).then_some(dict)
}

/// Reads the stream that follows a dictionary in the file.
fn stream<'a>(context: &mut dyn ExtractContext<'a>, dict: &mut Dict, data: &mut Vec<u8>) {
    let Some(length) = dict.get("Length").filter(|length| length.truthy()).cloned() else {
        return;
    };
    let length = match length {
        Object::Ref(reference) => {
            let Some(length) = context.stream_length(&reference) else {
                return;
            };
            length
        }
        other => other.number(),
    };
    let mut line = Vec::new();
    loop {
        if let Some(start) = data.iter().position(|byte| !is_space(*byte)) {
            let end = data[start..]
                .iter()
                .position(|byte| is_space(*byte))
                .map_or(data.len(), |at| start + at);
            if &data[start..end] != b"stream" {
                return;
            }
            if context.raf().read_line(&mut line) {
                data.extend_from_slice(&line);
            }
            // the newline after the stream keyword
            if end < data.len() && data[end] == b'\n' {
                data.drain(..end + 1);
            } else if data[end..].starts_with(b"\r\n") {
                data.drain(..end + 2);
            }
            let have = data.len() as f64;
            let more = length - have;
            if more > 0.0 {
                let mut rest = Vec::new();
                let more = more as u64;
                if context.raf().read(more, &mut rest) as u64 != more {
                    context.warn("Error reading stream data".into());
                    data.clear();
                    return;
                }
                let mut stream = std::mem::take(data);
                stream.extend_from_slice(&rest);
                dict.stream = Some(stream);
            } else if more < 0.0 {
                let keep = if length > 0.0 { length as usize } else { 0 };
                let rest = data.split_off(keep.min(data.len()));
                dict.stream = Some(std::mem::replace(data, rest));
            } else {
                dict.stream = Some(std::mem::take(data));
            }
            return;
        }
        if !context.raf().read_line(&mut line) {
            return;
        }
        data.extend_from_slice(&line);
    }
}

/// Perl's `\s`.
pub(super) fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

/// Port of `ReadPDFValue` for a scalar: decodes a literal or hex string
/// (decrypting it with `crypt`) and strips a name's slash.
pub(super) fn read_value(raw: &[u8], version: f64, crypt: &mut dyn FnMut(&mut Vec<u8>)) -> Vec<u8> {
    match raw.first() {
        Some(b'(') => {
            let mut text = literal_body(raw).to_vec();
            text = unescape_literal(&text);
            crypt(&mut text);
            text
        }
        Some(b'<') => {
            let digits: Vec<u8> = raw.iter().copied().filter(u8::is_ascii_hexdigit).collect();
            let mut text = pack_hex(&digits);
            crypt(&mut text);
            text
        }
        Some(b'/') => {
            let name = &raw[1..];
            if version >= 1.2 {
                unescape_name(name)
            } else {
                name.to_vec()
            }
        }
        _ => raw.to_vec(),
    }
}

/// `/^.*?\((.*)\)/s`: from the first opening bracket to the last closing one.
fn literal_body(raw: &[u8]) -> &[u8] {
    let Some(open) = raw.iter().position(|&byte| byte == b'(') else {
        return raw;
    };
    match raw.iter().rposition(|&byte| byte == b')') {
        Some(close) if close > open => &raw[open + 1..close],
        _ => raw,
    }
}

fn unescape_literal(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        let byte = text[at];
        if byte != b'\\' || at + 1 >= text.len() {
            out.push(byte);
            at += 1;
            continue;
        }
        let next = text[at + 1];
        at += 2;
        match next {
            b'0'..=b'7' => {
                let mut value = u32::from(next - b'0');
                for _ in 0..2 {
                    match text.get(at) {
                        Some(&digit @ b'0'..=b'7') => {
                            value = value * 8 + u32::from(digit - b'0');
                            at += 1;
                        }
                        _ => break,
                    }
                }
                out.push((value & 0xff) as u8);
            }
            b'\r' => {
                if text.get(at) == Some(&b'\n') {
                    at += 1;
                }
            }
            b'\n' => {}
            b'n' => out.push(b'\n'),
            b'r' => out.push(b'\r'),
            b't' => out.push(b'\t'),
            b'b' => out.push(0x08),
            b'f' => out.push(0x0c),
            other => out.push(other),
        }
    }
    out
}

fn unescape_name(name: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(name.len());
    let mut at = 0;
    while at < name.len() {
        if name[at] == b'#'
            && let Some(hex) = name.get(at + 1..at + 3)
            && hex.iter().all(u8::is_ascii_hexdigit)
        {
            let text = std::str::from_utf8(hex).expect("hex digits");
            out.push(u8::from_str_radix(text, 16).expect("hex digits"));
            at += 3;
        } else {
            out.push(name[at]);
            at += 1;
        }
    }
    out
}

/// Perl's `pack('H*', ...)`, which reads any character as a nibble.
pub(super) fn pack_hex(digits: &[u8]) -> Vec<u8> {
    let nibble = |ch: u8| {
        if ch.is_ascii_alphabetic() {
            (ch.wrapping_add(9)) & 0x0f
        } else {
            ch & 0x0f
        }
    };
    digits
        .chunks(2)
        .map(|pair| (nibble(pair[0]) << 4) | pair.get(1).map_or(0, |&ch| nibble(ch)))
        .collect()
}

/// Port of `EncodeString` after encryption: hex for control characters,
/// otherwise a literal string with its brackets and backslashes escaped.
pub(super) fn encode_string(value: &[u8], newline: &[u8]) -> Vec<u8> {
    let control = value
        .iter()
        .any(|&byte| byte <= 0x08 || (0x0a..=0x1f).contains(&byte) || byte == 0x7f || byte == 0xff);
    let mut out = Vec::new();
    if control {
        out.push(b'<');
        for (index, chunk) in value.chunks(40).enumerate() {
            if index > 0 {
                out.extend_from_slice(newline);
            }
            for byte in chunk {
                out.extend_from_slice(format!("{byte:02x}").as_bytes());
            }
        }
        out.push(b'>');
    } else {
        out.push(b'(');
        for &byte in value {
            if matches!(byte, b'(' | b')' | b'\\') {
                out.push(b'\\');
            }
            out.push(byte);
        }
        out.push(b')');
    }
    out
}

/// Port of `WriteObject`: whitespace before each object, none after.
pub(super) fn write(out: &mut Vec<u8>, object: &Object, newline: &[u8]) {
    match object {
        Object::Ref(text) => {
            out.push(b' ');
            out.extend_from_slice(text.as_bytes());
        }
        Object::Array(items) => {
            if items.len() > 10 {
                out.extend_from_slice(newline);
            } else {
                out.push(b' ');
            }
            out.push(b'[');
            for item in items {
                write(out, item, newline);
            }
            out.extend_from_slice(b" ]");
        }
        Object::Dict(dict) => write_dict(out, dict, newline),
        Object::Raw(raw) => {
            out.push(b' ');
            out.extend_from_slice(raw);
        }
        Object::Undef => out.push(b' '),
    }
}

/// Writes a dictionary whose stream is already encrypted as needed.
pub(super) fn write_dict(out: &mut Vec<u8>, dict: &Dict, newline: &[u8]) {
    out.extend_from_slice(newline);
    out.extend_from_slice(b"<<");
    let mut wrote = std::collections::BTreeSet::new();
    for tag in dict.order.iter().chain(dict.entries.keys()) {
        let Some(value) = dict.entries.get(tag) else {
            continue;
        };
        if matches!(value, Object::Undef) || !wrote.insert(tag.as_str()) {
            continue;
        }
        out.extend_from_slice(newline);
        out.push(b'/');
        out.extend_from_slice(&unlatin1(tag));
        write(out, value, newline);
    }
    out.extend_from_slice(newline);
    out.extend_from_slice(b">>");
    if let Some(stream) = dict.stream.as_deref().filter(|stream| truthy(stream)) {
        // a lone CR may not follow the stream keyword
        out.extend_from_slice(newline);
        out.extend_from_slice(b"stream\r\n");
        out.extend_from_slice(stream);
        out.extend_from_slice(newline);
        out.extend_from_slice(b"endstream");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_to_the_matching_delimiter() {
        let mut data = b"<< /A (x)y\\)) /B <ab> >> tail".to_vec();
        let found = read_to_nested(&mut data, None).unwrap();
        assert_eq!(found, b"<< /A (x)y\\)) /B <ab> >>");
        assert_eq!(data, b" tail");
        let mut data = b"<</A<00>>> rest".to_vec();
        assert_eq!(read_to_nested(&mut data, None).unwrap(), b"<</A<00>>>");
        let mut data = b"[1 % note\n 2]".to_vec();
        assert_eq!(read_to_nested(&mut data, None).unwrap(), b"[1 \n 2]");
    }

    #[test]
    fn decodes_strings_like_the_reference() {
        let mut none = |_: &mut Vec<u8>| {};
        assert_eq!(read_value(b"(a\\(b\\051\\\nc)", 1.4, &mut none), b"a(b)c");
        assert_eq!(read_value(b"<41 42 4>", 1.4, &mut none), b"AB@");
        assert_eq!(read_value(b"/A#20B", 1.4, &mut none), b"A B");
        assert_eq!(read_value(b"/A#20B", 1.1, &mut none), b"A#20B");
        assert_eq!(encode_string(b"a(b)", b"\n"), b"(a\\(b\\))");
        assert_eq!(encode_string(b"\xfe\xff\x00A", b"\n"), b"<feff0041>");
    }
}
