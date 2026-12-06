//! PostScript and EPS files, including DOS EPS binaries, as the reference's
//! `ProcessPS` and `WritePS` read and write them: DSC comments, and the
//! XMP, Photoshop and ICC blocks embedded between begin and end tokens.

use std::io::{Read, Seek, SeekFrom, Write};

use crate::{
    Diagnostic, Edit, EditOutcome, Error, Group, Metadata, ReadOptions, Tag, Value, WriteOptions,
    WriteReport, icc, iptc, photoshop, xmp,
};

const DOS_MAGIC: &[u8] = b"\xc5\xd0\xd3\xc6";

pub(crate) fn detect(head: &[u8]) -> bool {
    head.starts_with(DOS_MAGIC)
        || head.starts_with(b"%!Adobe-PS")
        || (head.starts_with(b"%!PS") && !is_font(head))
}

/// PostScript fonts are the reference's PFA type, not a document.
fn is_font(head: &[u8]) -> bool {
    [
        b"%!PS-AdobeFont-".as_slice(),
        b"%!PS-Bitstream ",
        b"%!FontType1-",
    ]
    .iter()
    .any(|prefix| head.starts_with(prefix))
}

/// A DSC comment the reference reads: its tag id, name and print
/// conversion.
/// A print conversion: the label of a stored value.
type Print = fn(&str) -> Option<&'static str>;

fn comment(id: &str) -> Option<(&'static str, Option<Print>)> {
    Some(match id {
        "Author" => ("Author", None),
        "BoundingBox" => ("BoundingBox", None),
        "Copyright" => ("Copyright", None),
        "CreationDate" => ("CreateDate", None),
        "Creator" => ("Creator", None),
        "ImageData" => ("ImageData", None),
        "For" => ("For", None),
        "Keywords" => ("Keywords", None),
        "ModDate" => ("ModifyDate", None),
        "Pages" => ("Pages", None),
        "Routing" => ("Routing", None),
        "Subject" => ("Subject", None),
        "Title" => ("Title", None),
        "Version" => ("Version", None),
        "AI9_ColorModel" => (
            "AIColorModel",
            Some(|value| match value {
                "1" => Some("RGB"),
                "2" => Some("CMYK"),
                _ => None,
            }),
        ),
        "AI3_ColorUsage" => ("AIColorUsage", None),
        "AI5_RulerUnits" => (
            "AIRulerUnits",
            Some(|value| match value {
                "0" => Some("Inches"),
                "1" => Some("Millimeters"),
                "2" => Some("Points"),
                "3" => Some("Picas"),
                "4" => Some("Centimeters"),
                "6" => Some("Pixels"),
                _ => None,
            }),
        ),
        "AI5_TargetResolution" => ("AITargetResolution", None),
        "AI5_NumLayers" => ("AINumLayers", None),
        "AI5_FileFormat" => ("AIFileFormat", None),
        "AI8_CreatorVersion" => ("AICreatorVersion", None),
        "AI12_BuildNumber" => ("AIBuildNumber", None),
        _ => return None,
    })
}

/// The tags the reference writes as DSC comments, by tag id.
fn writable(name: &str) -> Option<&'static str> {
    Some(match name.to_ascii_lowercase().as_str() {
        "author" => "Author",
        "copyright" => "Copyright",
        "createdate" => "CreationDate",
        "creator" => "Creator",
        "for" => "For",
        "keywords" => "Keywords",
        "modifydate" => "ModDate",
        "routing" => "Routing",
        "subject" => "Subject",
        "title" => "Title",
        "version" => "Version",
        _ => return None,
    })
}

fn find(data: &[u8], needle: &[u8]) -> Option<usize> {
    data.windows(needle.len())
        .position(|window| window == needle)
}

/// The reference's `GetInputRecordSeparator` over the 256 bytes at `data`.
fn separator(data: &[u8]) -> Option<&'static [u8]> {
    let data = &data[..data.len().min(256)];
    let lf = data
        .iter()
        .position(|byte| *byte == b'\n')
        .map_or(999, |at| at as i64 + 1);
    let cr = data
        .iter()
        .position(|byte| *byte == b'\r')
        .map_or(999, |at| at as i64 + 1);
    match lf - cr {
        1 => Some(b"\r\n"),
        -1 => Some(b"\n\r"),
        diff if diff > 0 => Some(b"\r"),
        diff if diff < 0 => Some(b"\n"),
        _ => None,
    }
}

/// Lines read like Perl's `ReadLine` with `$/` set to `separator`.
struct Reader<'a> {
    data: &'a [u8],
    at: usize,
    separator: &'a [u8],
}

impl<'a> Reader<'a> {
    fn read_line(&mut self) -> Option<&'a [u8]> {
        let rest = &self.data[self.at..];
        if rest.is_empty() {
            return None;
        }
        let len = find(rest, self.separator).map_or(rest.len(), |at| at + self.separator.len());
        self.at += len;
        Some(&rest[..len])
    }

    /// The reference's `GetNextLine`: a line split after each CR, LF or
    /// CR+LF when it holds the other newline character.
    fn next_lines(&mut self, lines: &mut std::collections::VecDeque<Vec<u8>>) -> bool {
        let Some(line) = self.read_line() else {
            return false;
        };
        let other = if self.separator == b"\r" {
            b'\n'
        } else {
            b'\r'
        };
        if line.contains(&other) {
            split_line(line, lines);
        } else {
            lines.push_back(line.to_vec());
        }
        true
    }
}

/// The reference's `SplitLine`.
fn split_line(mut data: &[u8], lines: &mut std::collections::VecDeque<Vec<u8>>) {
    loop {
        let lf = data.iter().position(|byte| *byte == b'\n').map(|at| at + 1);
        let cr = data.iter().position(|byte| *byte == b'\r').map(|at| at + 1);
        let end = match (lf, cr) {
            (Some(lf), Some(cr)) if cr < lf - 1 => cr,
            (Some(lf), _) => lf,
            (None, Some(cr)) => cr,
            (None, None) => {
                lines.push_back(data.to_vec());
                return;
            }
        };
        if end == data.len() {
            lines.push_back(data.to_vec());
            return;
        }
        lines.push_back(data[..end].to_vec());
        data = &data[end..];
    }
}

/// Strips the trailing CRs and LFs the reference's `s/\x0d*\x0a*$//`
/// removes.
fn trim_newline(mut value: &[u8]) -> &[u8] {
    while let [rest @ .., b'\n'] = value {
        value = rest;
    }
    while let [rest @ .., b'\r'] = value {
        value = rest;
    }
    value
}

/// Text as the reference leaves it: UTF-8 when it is, else ISO 8859-1.
fn text(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(_) => bytes.iter().map(|byte| char::from(*byte)).collect(),
    }
}

/// The reference's `DecodeComment`: continuation lines joined, then the
/// bracketed strings unescaped. Several strings make a list.
fn decode_comment(
    value: &[u8],
    reader: &mut Reader<'_>,
    lines: &mut std::collections::VecDeque<Vec<u8>>,
    mut raw: Option<&mut Vec<u8>>,
) -> Vec<Vec<u8>> {
    let mut value = trim_newline(value).to_vec();
    loop {
        if lines.is_empty() && !reader.next_lines(lines) {
            break;
        }
        if !lines[0].starts_with(b"%%+") {
            break;
        }
        let line = lines.pop_front().expect("checked above");
        if let Some(raw) = raw.as_deref_mut() {
            raw.extend_from_slice(&line);
        }
        value.extend_from_slice(&trim_newline(&line)[3..]);
    }
    let Some(inner) = value
        .strip_prefix(b"(")
        .and_then(|value| value.strip_suffix(b")"))
    else {
        return vec![value];
    };
    let mut values = Vec::new();
    let mut value = inner.to_vec();
    let mut nesting = 1;
    let mut at = 0;
    while at < value.len() {
        let byte = value[at];
        at += 1;
        if byte != b'(' && byte != b')' {
            continue;
        }
        let backslashes = value[..at - 1]
            .iter()
            .rev()
            .take_while(|byte| **byte == b'\\')
            .count();
        // the reference stops counting at the string's first byte
        let backslashes = if backslashes == at - 1 {
            backslashes.saturating_sub(1)
        } else {
            backslashes
        };
        if backslashes & 1 == 1 {
            continue;
        }
        if byte == b'(' {
            nesting += 1;
        } else {
            nesting -= 1;
            if nesting == 0 {
                values.push(value[..at - 1].to_vec());
                value = value[at..].to_vec();
                at = 0;
                // the reference's unanchored s/\s*\(//: the first bracket and
                // the whitespace right before it
                if let Some(open) = value.iter().position(|byte| *byte == b'(') {
                    let space = value[..open]
                        .iter()
                        .rev()
                        .take_while(|byte| byte.is_ascii_whitespace())
                        .count();
                    value.drain(open - space..=open);
                    nesting += 1;
                }
            }
        }
    }
    values.push(value);
    values
        .into_iter()
        .map(|value| unescape(&value, false))
        .collect()
}

/// The reference's PostScript string unescaping; `newlines` drops an
/// escaped line break as `UnescapePostScript` does.
fn unescape(value: &[u8], newlines: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(value.len());
    let mut at = 0;
    while at < value.len() {
        if value[at] != b'\\' || at + 1 >= value.len() {
            out.push(value[at]);
            at += 1;
            continue;
        }
        let c = value[at + 1];
        at += 2;
        match c {
            b'0'..=b'7' => {
                let mut code = u32::from(c - b'0');
                for _ in 0..2 {
                    match value.get(at) {
                        Some(digit @ b'0'..=b'7') => {
                            code = code * 8 + u32::from(digit - b'0');
                            at += 1;
                        }
                        _ => break,
                    }
                }
                out.push((code & 0xff) as u8);
            }
            b'\r' if newlines => {
                if value.get(at) == Some(&b'\n') {
                    at += 1;
                }
            }
            b'\n' if newlines => {}
            b'n' => out.push(b'\n'),
            b'r' => out.push(b'\r'),
            b't' => out.push(b'\t'),
            b'b' => out.push(8),
            b'f' => out.push(12),
            other => out.push(other),
        }
    }
    out
}

/// Hex digits of a line, as `pack('H*')` reads them: an odd one pads.
fn unhex(line: &[u8], out: &mut Vec<u8>) {
    let digits: Vec<u8> = line
        .iter()
        .filter_map(|byte| (*byte as char).to_digit(16).map(|digit| digit as u8))
        .collect();
    for pair in digits.chunks(2) {
        out.push(pair[0] << 4 | pair.get(1).copied().unwrap_or(0));
    }
}

fn le32(data: &[u8], at: usize) -> usize {
    u32::from_le_bytes(data[at..at + 4].try_into().expect("four bytes")) as usize
}

fn contents(input: &mut (impl Read + Seek), limit: u64) -> Result<Vec<u8>, Error> {
    let len = input.seek(SeekFrom::End(0))?;
    if len > limit {
        return Err(Error::LimitExceeded("PostScript file bytes"));
    }
    input.rewind()?;
    let mut data = Vec::with_capacity(len as usize);
    input.read_to_end(&mut data)?;
    Ok(data)
}

/// The block a begin token opens.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Xmp,
    Photoshop,
    Icc,
    Document,
}

impl Mode {
    fn name(self) -> &'static str {
        match self {
            Self::Xmp => "XMP",
            Self::Photoshop => "Photoshop",
            Self::Icc => "ICC_Profile",
            Self::Document => "Document",
        }
    }
}

/// A `%%Begin` or `%Begin` line the reader follows: the begin token as
/// written (for its end token) and the block it opens. `None` for a
/// binary block or one the reader does not follow.
fn begin(line: &[u8]) -> Option<(Vec<u8>, Option<Mode>)> {
    let percents = line.iter().take_while(|byte| **byte == b'%').count();
    if !(1..=2).contains(&percents) {
        return None;
    }
    let rest = &line[percents..];
    let word = rest.get(..5)?;
    if !word.eq_ignore_ascii_case(b"begin") {
        return None;
    }
    let after = &rest[5..];
    for (name, mode) in [
        (b"_xml_packet".as_slice(), Some(Mode::Xmp)),
        (b"photoshop", Some(Mode::Photoshop)),
        (b"iccprofile", Some(Mode::Icc)),
        (b"document", Some(Mode::Document)),
        (b"binary", None),
    ] {
        if after.len() >= name.len() && after[..name.len()].eq_ignore_ascii_case(name) {
            let token = line[..percents + 5 + name.len()].to_vec();
            return Some((token, mode));
        }
    }
    None
}

/// The end token the reference expects for a begin token: `begin` becomes
/// `end`, any other spelling `End`.
fn end_token(begin: &[u8]) -> Vec<u8> {
    let percents = begin.iter().take_while(|byte| **byte == b'%').count();
    let word = &begin[percents..percents + 5];
    let mut token = begin[..percents].to_vec();
    token.extend_from_slice(if word == b"begin" { b"end" } else { b"End" });
    token.extend_from_slice(&begin[percents + 5..]);
    token
}

fn starts_with_ignore_case(line: &[u8], prefix: &[u8]) -> bool {
    line.len() >= prefix.len() && line[..prefix.len()].eq_ignore_ascii_case(prefix)
}

/// Whether a line holds the end of an XMP packet: `<?xpacket end=` then
/// `w` or `r` in quotes and `?>`, before a newline or the end.
fn xpacket_end(line: &[u8]) -> bool {
    let needle = b"<?xpacket end=";
    let mut from = 0;
    while let Some(at) = find(&line[from..], needle) {
        let at = from + at + needle.len();
        if let Some(tail) = line.get(at..at + 5)
            && matches!(tail[1], b'w' | b'r')
            && &tail[3..5] == b"?>"
            && line
                .get(at + 5)
                .is_none_or(|byte| matches!(byte, b'\n' | b'\r'))
        {
            return true;
        }
        from = at;
    }
    false
}

/// Whether a line starts an XMP packet the reference recognizes.
fn xpacket_begin(line: &[u8]) -> bool {
    line.starts_with(b"<?xpacket begin=")
        && (7..=13)
            .any(|gap| line.get(16 + gap..16 + gap + 24) == Some(b"W5M0MpCehiHzreSzNTczkc9d"))
}

/// The PostScript part of a file: the whole file, or the section a DOS
/// EPS header points at. `Err` holds the reference's message.
fn section(data: &[u8]) -> Result<(usize, usize), &'static str> {
    if !data.starts_with(DOS_MAGIC) {
        return Ok((0, data.len()));
    }
    if data.len() < 30 {
        return Err("invalid header");
    }
    let start = le32(data, 4);
    let end = start.saturating_add(le32(data, 8)).min(data.len());
    if data.get(start..start + 4) != Some(b"%!PS") {
        return Err("invalid header");
    }
    Ok((start, end))
}

/// The file type from the first two lines.
fn kind(ps: &[u8], separator: &[u8]) -> &'static str {
    let mut reader = Reader {
        data: ps,
        at: 0,
        separator,
    };
    let first = reader.read_line().unwrap_or_default();
    if find(first, b"EPSF").is_some() {
        "EPS"
    } else if reader
        .read_line()
        .is_some_and(|line| line.starts_with(b"%%Creator: Adobe Illustrator"))
    {
        "AI"
    } else {
        "PS"
    }
}

fn mime(kind: &str) -> &'static str {
    if kind == "AI" {
        "application/vnd.adobe.illustrator"
    } else {
        "application/postscript"
    }
}

pub(crate) fn read(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
) -> Result<Metadata, Error> {
    let data = contents(input, options.max_metadata_bytes)?;
    let warn = |output: &mut Metadata, message: String| {
        output.diagnostics.push(Diagnostic {
            location: None,
            offset: 0,
            message,
        });
    };
    let (start, end) = match section(&data) {
        Ok(found) => found,
        Err(message) => {
            let mut output = super::blocks::file("PS", "PS", mime("PS"));
            warn(&mut output, format!("PostScript format error ({message})"));
            return Ok(output);
        }
    };
    let ps = &data[start..end];
    let Some(found) = separator(ps) else {
        let mut output = super::blocks::file("PS", "PS", mime("PS"));
        warn(
            &mut output,
            "PostScript format error (invalid PS data)".into(),
        );
        return Ok(output);
    };
    let kind = kind(ps, found);
    let mut output = super::blocks::file(kind, kind, mime(kind));
    if data.starts_with(DOS_MAGIC) {
        tiff_preview(&data, &mut output, options);
    }
    walk(ps, found, &mut output, options);
    composites(&mut output);
    crate::exif::composites(&mut output);
    crate::iptc::composites(&mut output);
    Ok(output)
}

/// Reads the PostScript of another file's stream, as the reference's
/// `ProcessPS` does with a data reference; false when it is not PostScript.
pub(crate) fn extract(data: &[u8], output: &mut Metadata, options: &ReadOptions) -> bool {
    let magic = data.get(..4).unwrap_or_default();
    if !(magic == b"%!PS" || magic == b"%!Ad" || magic == b"%!Fo" || magic == DOS_MAGIC)
        || (magic == b"%!Ad" && data.get(4..10) != Some(b"obe-PS"))
    {
        return false;
    }
    let Ok((start, end)) = section(data) else {
        return false;
    };
    let ps = &data[start..end];
    let Some(found) = separator(ps) else {
        output.diagnostics.push(Diagnostic {
            location: None,
            offset: 0,
            message: "PostScript format error (invalid PS data)".into(),
        });
        return true;
    };
    walk(ps, found, output, options);
    true
}

/// The reference's `ProcessPS` loop over the lines of `ps`.
fn walk(ps: &[u8], found: &[u8], output: &mut Metadata, options: &ReadOptions) {
    let warn = |output: &mut Metadata, message: String| {
        output.diagnostics.push(Diagnostic {
            location: None,
            offset: 0,
            message,
        });
    };
    // lines end at any LF, or at CR when that is the file's separator
    let separator: &[u8] = if found == b"\r" { b"\r" } else { b"\n" };
    let other = if found == b"\r" { b'\n' } else { b'\r' };
    let mut reader = Reader {
        data: ps,
        at: 0,
        separator,
    };
    let mut lines = std::collections::VecDeque::new();
    let mut mode: Option<Mode> = None;
    let mut end: Option<Vec<u8>> = None;
    let mut buffer = Vec::new();
    let mut nesting = 0usize;
    loop {
        let line = match lines.pop_front() {
            Some(line) => line,
            None => {
                let Some(line) = reader.read_line() else {
                    break;
                };
                if line.contains(&other) {
                    let mut parts = line.split(|byte| *byte == other).map(<[u8]>::to_vec);
                    let mut first = parts.next().expect("split yields one part");
                    lines.extend(parts);
                    if lines.len() == 1 && lines[0] == separator {
                        first.extend(lines.pop_front().expect("one line"));
                    }
                    first
                } else {
                    line.to_vec()
                }
            }
        };
        if let Some(current) = mode {
            match &end {
                None => {
                    buffer.extend_from_slice(&line);
                    if !xpacket_end(&line) {
                        continue;
                    }
                }
                Some(token) if !starts_with_ignore_case(&line, token) => {
                    match current {
                        Mode::Xmp => buffer.extend_from_slice(&line),
                        Mode::Document => {
                            if begin(&line).is_some_and(|(_, mode)| mode == Some(Mode::Document)) {
                                nesting += 1;
                            }
                        }
                        Mode::Photoshop | Mode::Icc => unhex(&line, &mut buffer),
                    }
                    continue;
                }
                Some(_) if current == Mode::Document => {
                    nesting -= 1;
                    if nesting == 0 {
                        mode = None;
                    }
                    continue;
                }
                Some(_) => {}
            }
        } else if let Some((token, found_mode)) = begin(&line) {
            let Some(found_mode) = found_mode else {
                // the reference skips the bytes a binary block names
                if lines.is_empty()
                    && let Some(count) = binary_count(&line)
                {
                    reader.at = reader.at.saturating_add(count).min(ps.len());
                }
                continue;
            };
            buffer.clear();
            end = Some(end_token(&token));
            mode = Some(found_mode);
            if found_mode == Mode::Document {
                // embedded documents are skipped, as without ExtractEmbedded
                nesting = 1;
            }
            continue;
        } else if xpacket_begin(&line) {
            mode = Some(Mode::Xmp);
            buffer = line.clone();
            end = None;
            if !xpacket_end(&line) {
                continue;
            }
        } else {
            if let Some((id, value)) = dsc(&line)
                && let Some((name, print)) = comment(id)
                && (line.starts_with(b"%%") || ai_prefix(&line) || id == "ImageData")
            {
                let values = decode_comment(value, &mut reader, &mut lines, None);
                let mut tag = if values.len() > 1 {
                    let mut tag = Tag::new(
                        Group::PostScript,
                        name,
                        Value::List(
                            values
                                .iter()
                                .map(|value| Value::Text(text(value)))
                                .collect(),
                        ),
                    );
                    tag.list = true;
                    tag
                } else {
                    let value = text(&values[0]);
                    let display = print.and_then(|print| print(&value)).map(str::to_owned);
                    let mut tag = Tag::new(Group::PostScript, name, Value::Text(value));
                    tag.display = display;
                    tag
                };
                tag.priority = 0;
                output.tags.push(tag);
            }
            continue;
        }
        let Some(done) = mode.take() else {
            continue;
        };
        let messages = match done {
            Mode::Xmp => xmp::extract(&buffer, output),
            Mode::Photoshop => photoshop::extract(&buffer, true, output, options),
            Mode::Icc => icc::extract(&buffer, output, options.unknown_tags),
            Mode::Document => Vec::new(),
        };
        for message in messages {
            warn(output, message);
        }
        buffer.clear();
    }
    if let Some(mode) = mode {
        warn(
            output,
            format!(
                "PostScript format error (unterminated {} data)",
                mode.name()
            ),
        );
    }
}

/// The count of a `%%BeginBinary: N` line.
fn binary_count(line: &[u8]) -> Option<usize> {
    let at = find(&line.to_ascii_lowercase(), b"beginbinary:")? + 12;
    let rest = &line[at..];
    let rest = &rest[rest
        .iter()
        .take_while(|byte| byte.is_ascii_whitespace())
        .count()..];
    let digits = rest.iter().take_while(|byte| byte.is_ascii_digit()).count();
    std::str::from_utf8(&rest[..digits]).ok()?.parse().ok()
}

fn ai_prefix(line: &[u8]) -> bool {
    line.strip_prefix(b"%AI").is_some_and(|rest| {
        let digits = rest.iter().take_while(|byte| byte.is_ascii_digit()).count();
        digits > 0 && rest.get(digits) == Some(&b'_')
    })
}

/// A `%%Tag: value` or `%Tag: value` comment: its tag id and the value
/// after the colon and one optional space.
fn dsc(line: &[u8]) -> Option<(&str, &[u8])> {
    let rest = line.strip_prefix(b"%")?;
    let rest = rest.strip_prefix(b"%").unwrap_or(rest);
    let len = rest
        .iter()
        .take_while(|byte| byte.is_ascii_alphanumeric() || **byte == b'_')
        .count();
    if len == 0 || rest.get(len) != Some(&b':') {
        return None;
    }
    let id = std::str::from_utf8(&rest[..len]).ok()?;
    let value = &rest[len + 1..];
    Some((id, value.strip_prefix(b" ").unwrap_or(value)))
}

/// The PostScript `ImageWidth` and `ImageHeight` composites, from
/// `ImageData` or else `BoundingBox`.
pub(crate) fn composites(output: &mut Metadata) {
    let get = |name: &str| {
        output
            .tags
            .iter()
            .find(|tag| tag.group == Group::PostScript && tag.name() == name)
            .map(|tag| tag.value().to_string())
    };
    let numbers = |text: &str, count: usize| -> Option<Vec<i64>> {
        let parts: Vec<&str> = text.split(' ').take(count).collect();
        let values: Vec<i64> = parts
            .iter()
            .map(|part| {
                let digits = part.bytes().take_while(u8::is_ascii_digit).count();
                if digits == part.len() && digits > 0 {
                    part.parse().ok()
                } else {
                    None
                }
            })
            .collect::<Option<_>>()?;
        (values.len() == count).then_some(values)
    };
    let size = get("ImageData")
        .and_then(|data| numbers(&data, 2))
        .map(|values| (values[0], values[1]))
        .or_else(|| {
            get("BoundingBox")
                .and_then(|data| numbers(&data, 4))
                .map(|values| (values[2] - values[0], values[3] - values[1]))
        });
    if let Some((width, height)) = size {
        output.tags.push(Tag::new(
            Group::Composite,
            "ImageHeight",
            Value::Signed(height),
        ));
        output.tags.push(Tag::new(
            Group::Composite,
            "ImageWidth",
            Value::Signed(width),
        ));
    }
}

/// The TIFF preview of a DOS EPS file, and its TIFF tags.
fn tiff_preview(data: &[u8], output: &mut Metadata, options: &ReadOptions) {
    let base = le32(data, 20);
    if base == 0 {
        return;
    }
    let len = le32(data, 24);
    let Some(preview) = data.get(base..base.saturating_add(len)) else {
        output.diagnostics.push(Diagnostic {
            location: None,
            offset: 0,
            message: "Bad TIFF preview image".into(),
        });
        return;
    };
    if preview.starts_with(b"MM\0\x2a") || preview.starts_with(b"II\x2a\0") {
        output.tags.push(Tag::new(
            Group::PostScript,
            "TIFFPreview",
            Value::Bytes(preview.to_vec()),
        ));
        super::blocks::Family::Exif.extract(preview, base as u64, output, options);
    } else {
        output.diagnostics.push(Diagnostic {
            location: None,
            offset: 0,
            message: "Bad TIFF preview image".into(),
        });
    }
}

/// The PostScript comment edits of a write: the last edit of each tag id.
fn comment_edits(edits: &[Edit]) -> Vec<(&'static str, usize)> {
    let mut found: Vec<(&'static str, usize)> = Vec::new();
    for (index, edit) in edits.iter().enumerate() {
        let (Edit::Set(selector, _) | Edit::Remove(selector)) = edit else {
            continue;
        };
        if selector
            .group
            .is_some_and(|group| group != Group::PostScript)
        {
            continue;
        }
        if let Some(id) = writable(&selector.name) {
            found.retain(|(other, _)| *other != id);
            found.push((id, index));
        }
    }
    found.sort_by_key(|(id, _)| *id);
    found
}

/// The reference's `EncodeTag`: a bracketed, escaped string unless the
/// value is a whole number, split into 254-byte continuation lines.
fn encode_tag(id: &str, value: &str, separator: &[u8]) -> Vec<u8> {
    let mut encoded = Vec::new();
    if !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()) {
        encoded.extend_from_slice(value.as_bytes());
    } else {
        encoded.push(b'(');
        for byte in value.bytes() {
            match byte {
                b'(' | b')' | b'\\' => encoded.extend([b'\\', byte]),
                b'\n' => encoded.extend_from_slice(b"\\n"),
                b'\r' => encoded.extend_from_slice(b"\\r"),
                b'\t' => encoded.extend_from_slice(b"\\t"),
                0..=0x1f | 0x7f | 0xff => {
                    encoded.extend_from_slice(format!("\\{byte:03o}").as_bytes());
                }
                _ => encoded.push(byte),
            }
        }
        encoded.push(b')');
    }
    let mut line = format!("%%{id}: ").into_bytes();
    line.extend(encoded);
    let mut n = 254;
    while line.len() > n {
        let mut insert = separator.to_vec();
        insert.extend_from_slice(b"%%+");
        line.splice(n..n, insert);
        n += 254 + separator.len();
    }
    line.extend_from_slice(separator);
    line
}

fn value_text(value: &Value) -> String {
    match value {
        Value::List(items) => items
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", "),
        other => other.to_string(),
    }
}

/// A block written as hex lines, as `WritePSDirectory` writes Photoshop
/// and ICC data.
fn hex_block(start: &[u8], data: &[u8], end: &[u8], separator: &[u8], out: &mut Vec<u8>) {
    out.extend_from_slice(start);
    out.extend_from_slice(separator);
    for chunk in data.chunks(32) {
        out.extend_from_slice(b"% ");
        for byte in chunk {
            out.extend_from_slice(format!("{byte:02X}").as_bytes());
        }
        out.extend_from_slice(separator);
    }
    out.extend_from_slice(end);
    out.extend_from_slice(separator);
}

/// The XMP of a `%begin_xml_code` block or bare packet: the text before
/// the packet, the packet and the text after it. `None` without a whole
/// packet.
fn split_packet(data: &[u8]) -> Option<(&[u8], &[u8], &[u8])> {
    let start = (0..data.len())
        .rev()
        .find(|&at| xpacket_begin(&data[at..]))?;
    let needle = b"<?xpacket end=";
    let end = find(&data[start..], needle).map(|at| start + at)?;
    let close = data.get(end + needle.len()..end + needle.len() + 5)?;
    if !matches!(close[1], b'w' | b'r') || &close[3..] != b"?>" {
        return None;
    }
    let end = end + needle.len() + 5;
    Some((&data[..start], &data[start..end], &data[end..]))
}

/// What a write does to each kind of block.
struct Plan<'e> {
    comments: Vec<(&'static str, usize)>,
    xmp: Vec<&'e Edit>,
    xmp_only: Vec<bool>,
    xmp_indices: Vec<usize>,
    icc: Vec<(usize, &'e crate::TagSelector, Option<&'e Value>)>,
    irb: Vec<Edit>,
    irb_secondary: Vec<bool>,
    irb_indices: Vec<usize>,
    clear: Option<usize>,
    edit_xmp: bool,
    add_xmp: bool,
    edit_photoshop: bool,
    add_photoshop: bool,
    edit_icc: bool,
    add_icc: bool,
}

fn plan(edits: &[Edit]) -> Plan<'_> {
    let clear = edits.iter().rposition(Edit::is_clear_all);
    let from = clear.map_or(0, |pos| pos + 1);
    let comments = comment_edits(edits)
        .into_iter()
        .filter(|(_, index)| *index >= from)
        .collect();
    let mut plan = Plan {
        comments,
        xmp: Vec::new(),
        xmp_only: Vec::new(),
        xmp_indices: Vec::new(),
        icc: Vec::new(),
        irb: Vec::new(),
        irb_secondary: Vec::new(),
        irb_indices: Vec::new(),
        clear,
        edit_xmp: clear.is_some(),
        add_xmp: false,
        edit_photoshop: clear.is_some(),
        add_photoshop: false,
        edit_icc: clear.is_some(),
        add_icc: false,
    };
    for (index, edit) in edits.iter().enumerate().skip(from) {
        let Some(selector) = edit.selector() else {
            continue;
        };
        if selector.group == Some(Group::PostScript) {
            continue;
        }
        let set = matches!(edit, Edit::Set(..) | Edit::AddItems(..));
        // a name PostScript writes is created there; elsewhere it only
        // changes tags that exist
        let secondary = selector.group.is_none() && writable(&selector.name).is_some();
        let routed_xmp = xmp::writes(selector) && !crate::exif::writes(selector);
        if routed_xmp {
            plan.xmp.push(edit);
            plan.xmp_only.push(secondary);
            plan.xmp_indices.push(index);
            plan.edit_xmp = true;
            plan.add_xmp |= set && !secondary;
        }
        let irb = crate::exif::writes(selector)
            || iptc::writes(selector)
            || photoshop::writes_resource(selector);
        if irb || routed_xmp {
            plan.irb.push(edit.clone());
            plan.irb_secondary.push(secondary);
            plan.irb_indices.push(index);
        }
        plan.edit_photoshop |= irb || secondary;
        plan.add_photoshop |= irb && set && !secondary;
        if icc::writes(selector) {
            match edit {
                Edit::Set(selector, value) => plan.icc.push((index, selector, Some(value))),
                Edit::Remove(selector) => plan.icc.push((index, selector, None)),
                _ => continue,
            }
            plan.edit_icc = true;
            plan.add_icc |= set;
        }
    }
    plan
}

/// The state of a write: the plan, the outcomes and what is written.
struct Writer<'a, 'e> {
    plan: Plan<'e>,
    edits: &'e [Edit],
    options: &'a WriteOptions,
    separator: &'a [u8],
    report: WriteReport,
    eps: bool,
    trailer: Option<Vec<u8>>,
    wrote_begin: bool,
    toolkit: String,
}

impl Writer<'_, '_> {
    fn applied(&mut self, index: usize) {
        self.report.outcomes[index] = EditOutcome::Applied;
    }

    /// The reference's `WriteNewTags`: the comments not written yet.
    fn new_tags(
        &mut self,
        pending: &mut Vec<(&'static str, usize)>,
        hint: &mut Option<bool>,
        out: &mut Vec<u8>,
    ) {
        for (id, index) in std::mem::take(pending) {
            let Edit::Set(_, value) = &self.edits[index] else {
                continue;
            };
            out.extend(encode_tag(id, &value_text(value), self.separator));
            self.applied(index);
        }
        if *hint == Some(true) {
            out.extend_from_slice(b"%ADO_ContainsXMP: MainFirst");
            out.extend_from_slice(self.separator);
        }
        *hint = None;
    }

    /// The reference's `WritePSDirectory` for XMP. `data` is the block's
    /// text, `None` to create one.
    fn xmp(&mut self, data: Option<&[u8]>, out: &mut Vec<u8>) -> Result<(), Error> {
        let wrap = |out: &mut Vec<u8>, wrote_begin: bool, parts: &[&[u8]], separator: &[u8]| {
            if !wrote_begin {
                out.extend_from_slice(b"%begin_xml_code");
                out.extend_from_slice(separator);
            }
            for part in parts {
                out.extend_from_slice(part);
            }
            if !wrote_begin {
                out.extend_from_slice(b"%end_xml_code");
                out.extend_from_slice(separator);
            }
        };
        let (before, packet, after, reported) = match data {
            Some(data) => {
                let Some((before, packet, after)) = split_packet(data) else {
                    let message = if (0..data.len()).any(|at| xpacket_begin(&data[at..])) {
                        "No XMP packet end"
                    } else {
                        "No XMP packet start"
                    };
                    self.report.warnings.push(message.into());
                    wrap(out, self.wrote_begin, &[data], self.separator);
                    return Ok(());
                };
                (
                    before.to_vec(),
                    Some(packet),
                    after.to_vec(),
                    reported_len(before),
                )
            }
            None => (Vec::new(), None, Vec::new(), None),
        };
        let carrier = match (packet, reported) {
            (Some(packet), None) => xmp::Carrier::InPlace(packet.len()),
            _ => xmp::Carrier::Embedded,
        };
        let base = if self.plan.clear.is_some() {
            None
        } else {
            packet
        };
        let (rewritten, applied) = xmp::apply(
            base,
            &self.plan.xmp,
            &self.plan.xmp_only,
            &self.toolkit,
            carrier,
            &mut self.report.warnings,
        )?;
        for (slot, applied) in self.plan.xmp_indices.clone().into_iter().zip(applied) {
            if applied {
                self.applied(slot);
            }
        }
        let new = match rewritten {
            // the reference's EMPTY_XMP, when the packet would go
            Some(rewritten) if rewritten.packet.is_empty() => ps_empty(&self.toolkit),
            Some(rewritten) => rewritten.packet,
            None if self.plan.clear.is_some() && packet.is_some() => match carrier {
                xmp::Carrier::InPlace(target) => xmp::empty_in_place(&self.toolkit, target)
                    .unwrap_or_else(|| ps_empty(&self.toolkit)),
                _ => ps_empty(&self.toolkit),
            },
            None => {
                if let Some(data) = data {
                    wrap(out, self.wrote_begin, &[data], self.separator);
                }
                return Ok(());
            }
        };
        if let Some(pos) = self.plan.clear {
            self.applied(pos);
        }
        if packet.is_none() {
            let len = new.len();
            let mut header = format!(
                "/pdfmark where {{pop true}} {{false}} ifelse\n/currentdistillerparams where {{pop currentdistillerparams\n/CoreDistVersion get 5000 ge }} {{false}} ifelse\nand not {{userdict /pdfmark /cleartomark load put}} if\n[/NamespacePush pdfmark\n[/_objdef {{exiftool_metadata_stream}} /type /stream /OBJ pdfmark\n[{{exiftool_metadata_stream}} 2 dict begin /Type /Metadata def\n  /Subtype /XML def currentdict end /PUT pdfmark\n/MetadataString {len} string def % exact length of metadata\n/TempString 100 string def\n/ConsumeMetadata {{\ncurrentfile TempString readline pop pop\ncurrentfile MetadataString readstring pop pop\n}} bind def\nConsumeMetadata\n%begin_xml_packet: {len}\n"
            );
            let mut footer =
                "\n%end_xml_packet\n[{exiftool_metadata_stream} MetadataString /PUT pdfmark\n"
                    .to_owned();
            if self.eps {
                footer.push_str("[/Document 1 dict begin\n  /Metadata {exiftool_metadata_stream} def currentdict end /BDC pdfmark\n[/NamespacePop pdfmark\n");
                let mut trailer = b"[/EMC pdfmark".to_vec();
                trailer.extend_from_slice(self.separator);
                self.trailer = Some(trailer);
            } else {
                footer.push_str("[{Catalog} {exiftool_metadata_stream} /Metadata pdfmark\n[/NamespacePop pdfmark\n");
            }
            let separator = String::from_utf8_lossy(self.separator).into_owned();
            header = header.replace('\n', &separator);
            footer = footer.replace('\n', &separator);
            wrap(
                out,
                self.wrote_begin,
                &[header.as_bytes(), &new, footer.as_bytes()],
                self.separator,
            );
        } else {
            let mut before = before;
            if let Some(old) = reported {
                before = replace_number(&before, old, new.len());
            }
            wrap(
                out,
                self.wrote_begin,
                &[&before, &new, &after],
                self.separator,
            );
        }
        Ok(())
    }
}

/// The packet `WritePSDirectory` writes when the XMP would be empty.
fn ps_empty(toolkit: &str) -> Vec<u8> {
    let mut out = format!(
        "<?xpacket begin='\u{feff}' id='W5M0MpCehiHzreSzNTczkc9d'?>\n<x:xmpmeta xmlns:x='adobe:ns:meta/' x:xmptk='{toolkit}'>\n</x:xmpmeta>\n"
    );
    for _ in 0..24 {
        out.push_str(&" ".repeat(100));
        out.push('\n');
    }
    out.push_str("<?xpacket end='w'?>");
    out.into_bytes()
}

impl Writer<'_, '_> {
    /// The Photoshop block: its IRB edited as a whole, written as hex.
    fn photoshop(&mut self, data: Option<&[u8]>, out: &mut Vec<u8>) -> Result<(), Error> {
        let base = if self.plan.clear.is_some() {
            &[][..]
        } else {
            data.unwrap_or_default()
        };
        // XMP in the IRB is edited where it exists, never created there
        let mut families = vec![super::blocks::Family::Exif, super::blocks::Family::Iptc];
        if photoshop::resources(base)
            .0
            .iter()
            .any(|item| item.kind == b"8BIM" && item.id == photoshop::XMP_RESOURCE)
        {
            families.push(super::blocks::Family::Xmp);
        }
        let (irb, report) = super::psd::edit_irb(
            base,
            &self.plan.irb,
            &self.plan.irb_secondary,
            &families,
            self.options,
        )?;
        self.report
            .warnings
            .extend(report.warnings().iter().cloned());
        for (index, outcome) in self
            .plan
            .irb_indices
            .clone()
            .into_iter()
            .zip(report.outcomes())
        {
            if *outcome == EditOutcome::Applied {
                self.applied(index);
            }
        }
        if let Some(pos) = self.plan.clear
            && data.is_some()
        {
            self.applied(pos);
        }
        if irb.is_empty() {
            return Ok(());
        }
        let start = format!("%BeginPhotoshop: {}", irb.len());
        hex_block(
            start.as_bytes(),
            &irb,
            b"%EndPhotoshop",
            self.separator,
            out,
        );
        Ok(())
    }

    /// The ICC block, written as hex.
    fn icc(&mut self, data: Option<&[u8]>, out: &mut Vec<u8>) -> Result<(), Error> {
        let present = data.is_some() && self.plan.clear.is_none();
        let pairs: Vec<_> = self
            .plan
            .icc
            .iter()
            .map(|(_, selector, value)| (*selector, *value))
            .collect();
        let (replacement, applied) = icc::apply(present, pairs)?;
        let indices: Vec<usize> = self.plan.icc.iter().map(|(index, ..)| *index).collect();
        for (index, applied) in indices.into_iter().zip(applied) {
            if applied {
                self.applied(index);
            }
        }
        if let Some(pos) = self.plan.clear
            && data.is_some()
        {
            self.applied(pos);
        }
        let profile = match replacement {
            Some(profile) => profile.map(<[u8]>::to_vec),
            None if self.plan.clear.is_some() => None,
            None => data.map(<[u8]>::to_vec),
        };
        if let Some(profile) = profile.filter(|profile| !profile.is_empty()) {
            hex_block(
                b"%%BeginICCProfile: (Photoshop Profile) -1 Hex",
                &profile,
                b"%%EndICCProfile",
                self.separator,
                out,
            );
        }
        Ok(())
    }
}

/// The length a `%begin_xml_packet: N` line reports, when the number
/// appears exactly twice before the packet (there and in its string).
fn reported_len(before: &[u8]) -> Option<usize> {
    let at = find(before, b"%begin_xml_packet: ")? + 19;
    let digits = before[at..]
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    let number = std::str::from_utf8(&before[at..at + digits]).ok()?;
    let count = words(before)
        .filter(|word| *word == number.as_bytes())
        .count();
    (digits > 0 && count == 2)
        .then(|| number.parse().ok())
        .flatten()
}

/// Runs of word characters, as `\b...\b` bounds them.
fn words(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    data.split(|byte| !(byte.is_ascii_alphanumeric() || *byte == b'_'))
        .filter(|word| !word.is_empty())
}

/// Replaces each whole-word `old` number with `new`.
fn replace_number(data: &[u8], old: usize, new: usize) -> Vec<u8> {
    let old = old.to_string();
    let new = new.to_string();
    let mut out = Vec::with_capacity(data.len());
    let mut at = 0;
    while at < data.len() {
        let is_word = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
        if data[at..].starts_with(old.as_bytes())
            && (at == 0 || !is_word(data[at - 1]))
            && data.get(at + old.len()).is_none_or(|byte| !is_word(*byte))
        {
            out.extend_from_slice(new.as_bytes());
            at += old.len();
        } else {
            out.push(data[at]);
            at += 1;
        }
    }
    out
}

pub(crate) fn rewrite(
    input: &mut (impl Read + Seek),
    output: &mut impl Write,
    edits: &[Edit],
    options: &WriteOptions,
) -> Result<WriteReport, Error> {
    let data = contents(input, ReadOptions::default().max_metadata_bytes)?;
    let dos = data.starts_with(DOS_MAGIC);
    let (start, end) = section(&data).map_err(|_| Error::UnsafeRewrite("Invalid PS header"))?;
    let ps = &data[start..end];
    let magic = if ps.starts_with(b"%!Adobe-PS") { 10 } else { 4 };
    let separator =
        separator(&ps[magic..]).ok_or(Error::UnsafeRewrite("Invalid PostScript data"))?;
    let mut reader = Reader {
        data: ps,
        at: magic,
        separator,
    };
    let rest = reader
        .read_line()
        .ok_or(Error::UnsafeRewrite("Invalid PostScript data"))?;
    let first = [&ps[..magic], rest].concat();
    let conforms = first.strip_prefix(b"%!PS-Adobe-3.").is_some_and(|rest| {
        let digits = rest.iter().take_while(|byte| byte.is_ascii_digit()).count();
        digits > 0
            && rest
                .get(digits)
                .is_none_or(|byte| !(byte.is_ascii_alphanumeric() || *byte == b'_'))
            && std::str::from_utf8(&rest[..digits])
                .ok()
                .and_then(|n| n.parse::<u32>().ok())
                .is_some_and(|n| n < 2)
    });
    if !conforms {
        return Err(Error::UnsafeRewrite(
            "Document does not conform to DSC spec. Metadata may be unreadable by other apps",
        ));
    }
    let plan = plan(edits);
    let mut writer = Writer {
        eps: find(&first, b"EPSF").is_some(),
        plan,
        edits,
        options,
        separator,
        report: WriteReport {
            outcomes: vec![EditOutcome::Absent; edits.len()],
            warnings: Vec::new(),
        },
        trailer: None,
        wrote_begin: false,
        toolkit: xmp::toolkit(options),
    };
    let mut out = Vec::with_capacity(ps.len());
    out.extend_from_slice(&first);
    let mut pending = writer.plan.comments.clone();
    let deletes_xmp = writer.plan.clear.is_some();
    let mut hint = if writer.plan.add_xmp {
        Some(true)
    } else if deletes_xmp {
        Some(false)
    } else {
        None
    };
    let mut lines = std::collections::VecDeque::new();
    let mut end_token: Option<Vec<u8>> = None;
    let mut mode: Option<Mode> = None;
    let mut buffer = Vec::new();
    let (mut done_xmp, mut done_photoshop, mut done_icc) = (false, false, false);
    loop {
        if lines.is_empty() && !reader.next_lines(&mut lines) {
            break;
        }
        let mut line = lines.pop_front().expect("a line was read");
        if let Some(token) = &end_token {
            let trimmed = trim_newline(&line);
            let trimmed = &trimmed[..trimmed.len()
                - trimmed
                    .iter()
                    .rev()
                    .take_while(|byte| byte.is_ascii_whitespace())
                    .count()];
            if trimmed.eq_ignore_ascii_case(token) {
                end_token = None;
                if let Some(current) = mode.take() {
                    match current {
                        Mode::Xmp => {
                            if done_xmp {
                                return Err(Error::UnsafeRewrite("Multiple XMP directories"));
                            }
                            done_xmp = true;
                            let block = std::mem::take(&mut buffer);
                            writer.xmp(Some(&block), &mut out)?;
                        }
                        Mode::Photoshop => {
                            if done_photoshop {
                                return Err(Error::UnsafeRewrite("Multiple Photoshop directories"));
                            }
                            done_photoshop = true;
                            let block = std::mem::take(&mut buffer);
                            writer.photoshop(Some(&block), &mut out)?;
                        }
                        Mode::Icc => {
                            if done_icc {
                                return Err(Error::UnsafeRewrite(
                                    "Multiple ICC_Profile directories",
                                ));
                            }
                            done_icc = true;
                            let block = std::mem::take(&mut buffer);
                            writer.icc(Some(&block), &mut out)?;
                        }
                        Mode::Document => {}
                    }
                    if writer.wrote_begin {
                        out.extend_from_slice(&line);
                    }
                } else {
                    out.extend_from_slice(&line);
                }
            } else {
                match mode {
                    None => {
                        if xpacket_begin(&line) && writer.plan.edit_xmp {
                            buffer = line;
                            mode = Some(Mode::Xmp);
                        } else {
                            out.extend_from_slice(&line);
                        }
                    }
                    Some(Mode::Xmp) => buffer.extend_from_slice(&line),
                    Some(_) => unhex(&line, &mut buffer),
                }
            }
            continue;
        }
        if let Some(name) = begin_token(&line) {
            if !pending.is_empty() || hint == Some(true) {
                writer.new_tags(&mut pending, &mut hint, &mut out);
            }
            hint = None;
            let percents = line.iter().take_while(|byte| **byte == b'%').count();
            let mut token = line[..percents].to_vec();
            token.extend_from_slice(if &line[percents..percents + 5] == b"begin" {
                b"end"
            } else {
                b"End"
            });
            token.extend_from_slice(&name);
            end_token = Some(token);
            mode = match name.to_ascii_lowercase().as_slice() {
                b"_xml_code" if writer.plan.edit_xmp => Some(Mode::Xmp),
                b"photoshop" if writer.plan.edit_photoshop => Some(Mode::Photoshop),
                b"iccprofile" if writer.plan.edit_icc => Some(Mode::Icc),
                _ => None,
            };
            if mode.is_some() {
                buffer.clear();
                writer.wrote_begin = false;
            } else {
                out.extend_from_slice(&line);
                writer.wrote_begin = true;
            }
            continue;
        }
        let parsed = comment_line(&line).map(|(id, value)| (id.to_owned(), value.to_vec()));
        if let Some((id, value)) = parsed {
            let id = id.as_str();
            if id == "Creator" && value.starts_with(b"Adobe Illustrator") {
                if writer.plan.edit_xmp {
                    writer
                        .report
                        .warnings
                        .push("Can't write XMP to PostScript-format Illustrator files".into());
                    done_xmp = true;
                }
                if let Some(at) = pending.iter().position(|(other, _)| *other == "Creator") {
                    writer
                        .report
                        .warnings
                        .push("Can't change Postscript:Creator of Illustrator files".into());
                    pending.remove(at);
                }
            }
            if let Some(at) = pending.iter().position(|(other, _)| *other == id) {
                let (_, index) = pending.remove(at);
                let mut raw = line.clone();
                decode_comment(&value, &mut reader, &mut lines, Some(&mut raw));
                writer.applied(index);
                match &edits[index] {
                    Edit::Set(_, new) => line = encode_tag(id, &value_text(new), separator),
                    // a removed comment goes with its continuation lines
                    _ => continue,
                }
            }
        } else if hint.is_some() && line.starts_with(b"%ADO_ContainsXMP") {
            let value = trim_newline(&line[16..]);
            let value = value.strip_prefix(b":").unwrap_or(value);
            let value = value.strip_prefix(b" ").unwrap_or(value);
            if hint == Some(true) {
                if value == b"NoMain" {
                    line = [b"%ADO_ContainsXMP: MainFirst".as_slice(), separator].concat();
                }
            } else {
                line = [b"%ADO_ContainsXMP: NoMain".as_slice(), separator].concat();
            }
            hint = None;
        } else {
            let body_marker = |line: &[u8]| {
                line.starts_with(b"%%Page:")
                    || line.starts_with(b"%%PlateFile:")
                    || line.starts_with(b"%%BeginObject:")
                    || (line.starts_with(b"%") && find(trim_newline(line), b"BeginLayer").is_some())
            };
            let is_comment = line.starts_with(b"%")
                && line.get(1).is_some_and(|byte| !byte.is_ascii_whitespace());
            if (!pending.is_empty() || hint == Some(true))
                && (!is_comment || line.starts_with(b"%%EndComments") || body_marker(&line))
            {
                writer.new_tags(&mut pending, &mut hint, &mut out);
            }
            let blank = line.starts_with(b"%") || line.iter().all(u8::is_ascii_whitespace);
            if body_marker(&line) || !blank {
                let plate = line.starts_with(b"%%PlateFile:");
                for (block, edit, add, done) in [
                    (
                        Mode::Photoshop,
                        writer.plan.edit_photoshop,
                        writer.plan.add_photoshop,
                        done_photoshop,
                    ),
                    (
                        Mode::Icc,
                        writer.plan.edit_icc,
                        writer.plan.add_icc,
                        done_icc,
                    ),
                    (Mode::Xmp, writer.plan.edit_xmp, true, done_xmp),
                ] {
                    if !edit || done {
                        continue;
                    }
                    if plate {
                        writer
                            .report
                            .warnings
                            .push("Can only edit PostScript information DCS Plate files".into());
                        break;
                    }
                    if !add {
                        continue;
                    }
                    writer.wrote_begin = false;
                    match block {
                        Mode::Photoshop => {
                            writer.photoshop(None, &mut out)?;
                            done_photoshop = true;
                        }
                        Mode::Icc => {
                            writer.icc(None, &mut out)?;
                            done_icc = true;
                        }
                        _ => {
                            writer.xmp(None, &mut out)?;
                            done_xmp = true;
                        }
                    }
                }
                let mut tail = Some(line);
                if let Some(trailer) = writer.trailer.clone() {
                    loop {
                        out.extend_from_slice(tail.as_deref().unwrap_or_default());
                        tail = match lines.pop_front() {
                            Some(next) => Some(next),
                            None => match reader.read_line() {
                                Some(next) => {
                                    if let Some(at) = eof_at(next) {
                                        lines.push_back(next[at..].to_vec());
                                        Some(next[..at].to_vec())
                                    } else {
                                        Some(next.to_vec())
                                    }
                                }
                                None => None,
                            },
                        };
                        match &tail {
                            Some(next) if !eof_line(next) => {}
                            _ => break,
                        }
                    }
                    out.extend_from_slice(&trailer);
                }
                if let Some(tail) = tail {
                    out.extend_from_slice(&tail);
                    for rest in lines.drain(..) {
                        out.extend_from_slice(&rest);
                    }
                    out.extend_from_slice(&ps[reader.at..]);
                }
                break;
            }
        }
        out.extend_from_slice(&line);
    }
    if end_token.is_some() {
        return Err(Error::UnsafeRewrite("File missing end token"));
    }
    let mut not_done = Vec::new();
    if !pending.is_empty() {
        not_done.push("PostScript");
    }
    for (name, edit, done) in [
        ("Photoshop", writer.plan.edit_photoshop, done_photoshop),
        ("ICC_Profile", writer.plan.edit_icc, done_icc),
        ("XMP", writer.plan.edit_xmp, done_xmp),
    ] {
        if edit && !done && writer.plan.clear.is_none() {
            not_done.push(name);
        }
    }
    if !not_done.is_empty() {
        writer
            .report
            .warnings
            .push(format!("Couldn't write {} information", not_done.join("/")));
    }
    let mut report = writer.report;
    if !report.changed() && !dos {
        output.write_all(&data)?;
        return Ok(report);
    }
    if dos {
        let mut header = data[..30].to_vec();
        header[28..30].copy_from_slice(&[0xff, 0xff]);
        let rewritten;
        let (preview, kind) = if le32(&data, 20) != 0 {
            let base = le32(&data, 20);
            let old = data.get(base..base + le32(&data, 24)).unwrap_or_default();
            // the reference writes the TIFF preview again, with the EXIF edits
            let exif: Vec<usize> = (0..edits.len())
                .filter(|&index| edits[index].selector().is_some_and(crate::exif::writes))
                .collect();
            let exif_edits: Vec<Edit> = exif.iter().map(|&index| edits[index].clone()).collect();
            let mut buffer = Vec::new();
            match super::tiff::rewrite_forced(
                &mut std::io::Cursor::new(old),
                &mut buffer,
                &exif_edits,
                options,
                true,
            ) {
                Ok(preview_report) => {
                    for (index, outcome) in exif.iter().zip(preview_report.outcomes()) {
                        if *outcome == EditOutcome::Applied {
                            report.outcomes[*index] = EditOutcome::Applied;
                        }
                    }
                    // WriteTIFF ends the TIFF on an even offset
                    if buffer.len() % 2 == 1 {
                        buffer.push(0);
                    }
                    rewritten = buffer;
                }
                Err(_) => {
                    report.warnings.push("Bad embedded TIFF".into());
                    rewritten = old.to_vec();
                }
            }
            (rewritten.as_slice(), 20)
        } else if le32(&data, 12) != 0 {
            let base = le32(&data, 12);
            (
                data.get(base..base + le32(&data, 16)).unwrap_or_default(),
                12,
            )
        } else {
            (&[][..], 0)
        };
        if kind == 20 {
            header[12..20].copy_from_slice(&[0; 8]);
            header[20..24].copy_from_slice(&30u32.to_le_bytes());
            header[24..28].copy_from_slice(&(preview.len() as u32).to_le_bytes());
        } else if kind == 12 {
            header[12..16].copy_from_slice(&30u32.to_le_bytes());
        }
        let ps_start = (30 + preview.len()) as u32;
        header[4..8].copy_from_slice(&ps_start.to_le_bytes());
        header[8..12].copy_from_slice(&(out.len() as u32).to_le_bytes());
        output.write_all(&header)?;
        output.write_all(preview)?;
    }
    output.write_all(&out)?;
    Ok(report)
}

/// Where `%%EOF` starts after a newline in a line read whole.
fn eof_at(line: &[u8]) -> Option<usize> {
    (1..line.len()).find(|&at| matches!(line[at - 1], b'\r' | b'\n') && eof_line(&line[at..]))
}

fn eof_line(line: &[u8]) -> bool {
    line.starts_with(b"%%EOF")
        && line
            .get(5)
            .is_none_or(|byte| !(byte.is_ascii_alphanumeric() || *byte == b'_'))
}

/// The name after `%Begin` or `%%Begin` of a line the writer treats as a
/// block start (not `BeginObject:`), up to a colon or newline.
fn begin_token(line: &[u8]) -> Option<Vec<u8>> {
    let percents = line.iter().take_while(|byte| **byte == b'%').count();
    if !(1..=2).contains(&percents) {
        return None;
    }
    let rest = &line[percents..];
    if rest.len() < 5 || !rest[..5].eq_ignore_ascii_case(b"begin") {
        return None;
    }
    let after = &rest[5..];
    if starts_with_ignore_case(after, b"object:") {
        return None;
    }
    let end = after
        .iter()
        .position(|byte| matches!(byte, b':' | b'\r' | b'\n'))?;
    Some(after[..end].to_vec())
}

/// A `%%Tag: value` comment the writer may replace (not a page, plate or
/// object comment).
fn comment_line(line: &[u8]) -> Option<(&str, &[u8])> {
    let rest = line.strip_prefix(b"%%")?;
    if [b"Page:".as_slice(), b"PlateFile:", b"BeginObject:"]
        .iter()
        .any(|prefix| rest.starts_with(prefix))
    {
        return None;
    }
    let len = rest
        .iter()
        .take_while(|byte| byte.is_ascii_alphanumeric() || **byte == b'_')
        .count();
    if len == 0 || rest.get(len) != Some(&b':') {
        return None;
    }
    let id = std::str::from_utf8(&rest[..len]).ok()?;
    let value = &rest[len + 1..];
    Some((id, value.strip_prefix(b" ").unwrap_or(value)))
}
