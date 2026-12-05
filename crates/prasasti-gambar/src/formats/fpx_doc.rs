//! The compound-document parts of the FPX reader that are not FlashPix
//! property sets: Word's FIB and document table, the `Contents` stream of
//! FLA and Scene7 VNT files, Revit's `BasicFileInfo`, and the embedded
//! document numbers the reference derives from the directory tree.

use std::collections::HashMap;
use std::ops::Range;

use crate::{ByteOrder, Diagnostic, Group, Metadata, Tag, TagSelector, Value};

const FREE: u32 = 0xffff_ffff;

fn push(output: &mut Metadata, tag: Tag) {
    output.tags.push(tag);
}

fn tag(name: &str, value: Value, display: Option<String>) -> Tag {
    let mut tag = Tag::new(Group::FlashPix, name, value);
    tag.display = display;
    tag
}

fn ms_doc(name: &str, value: Value, display: Option<String>) -> Tag {
    let mut tag = tag(name, value, display);
    tag.location = Some("MS-DOC".into());
    tag
}

fn warn(output: &mut Metadata, message: &str) {
    output.diagnostics.push(Diagnostic {
        location: None,
        offset: 0,
        message: message.into(),
    });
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

/// A file type set while streams are read, which wins over the one named
/// after the writing application.
pub(super) struct FileType {
    pub(super) name: String,
    pub(super) mime: String,
}

impl FileType {
    fn new(name: &str, mime: &str) -> Self {
        Self {
            name: name.into(),
            mime: mime.into(),
        }
    }
}

/// One directory entry's links, as the reference's object hierarchy.
#[derive(Clone, Copy, Default)]
struct Node {
    left: Option<usize>,
    right: Option<usize>,
    child: Option<usize>,
}

/// A WordDocument stream waiting for its document table.
struct Word {
    entry: usize,
    flags: u16,
    offsets: Vec<u32>,
}

#[derive(Default)]
pub(super) struct Document {
    nodes: HashMap<usize, Node>,
    /// The tags each directory entry produced.
    found: Vec<(usize, Range<usize>)>,
    words: Vec<Word>,
    tables: Vec<(usize, bool, Vec<u8>)>,
    images: HashMap<u32, String>,
    classes: HashMap<u32, String>,
    documents: usize,
    pub(super) file_type: Option<FileType>,
}

impl Document {
    pub(super) fn entry(&mut self, index: usize, entry: &[u8], order: ByteOrder) {
        let link = |at: usize| {
            let value = order.u32(&entry[at..]);
            (value != FREE).then_some(value as usize)
        };
        let node = self.nodes.entry(index).or_default();
        node.left = link(0x44);
        node.right = link(0x48);
        node.child = link(0x4c);
        if let Some(child) = node.child {
            self.nodes.entry(child).or_default();
        }
    }

    /// Notes the tags one entry produced, for its document number.
    pub(super) fn found(&mut self, entry: usize, tags: Range<usize>) {
        if !tags.is_empty() {
            self.found.push((entry, tags));
        }
    }

    /// The streams this module reads; returns whether `key` was one.
    pub(super) fn stream(
        &mut self,
        entry: usize,
        name: &str,
        key: &str,
        data: &[u8],
        order: ByteOrder,
        output: &mut Metadata,
    ) -> bool {
        match key {
            "WordDocument" => self.word(entry, data, order, output),
            "0Table" | "1Table" => self.tables.push((entry, key == "1Table", data.to_vec())),
            "Contents" => self.contents(data, output),
            "BasicFileInfo" => {
                let text: Vec<u8> = data.iter().copied().filter(|byte| *byte != 0).collect();
                // Revit files name their own type in the stored path
                let found = ["rfa", "rft", "rte", "rvt"].into_iter().find(|ext| {
                    text.windows(4)
                        .any(|window| window[0] == b'.' && &window[1..] == ext.as_bytes())
                });
                if let Some(ext) = found {
                    let mime = format!("application/{ext}");
                    self.file_type = Some(FileType::new(&ext.to_ascii_uppercase(), &mime));
                }
                push(output, tag("BasicFileInfo", Value::Bytes(text), None));
            }
            "IeImg" => self.embedded_image(name, data, output),
            _ => return false,
        }
        true
    }

    fn embedded_image(&mut self, name: &str, data: &[u8], output: &mut Metadata) {
        let number = name
            .strip_prefix("IeImg_")
            .and_then(|digits| digits.parse::<u32>().ok());
        self.documents += 1;
        let document: Box<[usize]> = Box::new([self.documents]);
        let mut image = tag("EmbeddedImage", Value::Bytes(data.to_vec()), None);
        image.document = Some(document.clone());
        push(output, image);
        let Some(number) = number else {
            return;
        };
        if let Some(rect) = self.images.remove(&number) {
            let mut item = tag("EmbeddedImageRectangle", Value::Text(rect), None);
            item.document = Some(document.clone());
            push(output, item);
            if let Some(class) = self.classes.remove(&number) {
                let mut item = tag("EmbeddedImageClass", Value::Text(class), None);
                item.document = Some(document);
                push(output, item);
            }
        }
    }

    /// The FIB of a WordDocument stream; the document table waits until
    /// every stream is read.
    fn word(&mut self, entry: usize, data: &[u8], order: ByteOrder, output: &mut Metadata) {
        if data.len() <= 2 || order.u16(data) != 0xa5ec {
            warn(output, "[minor] Invalid FIB signature");
            return;
        }
        let word = |at: usize| data.get(at..at + 2).map(|bytes| order.u16(bytes));
        if let Some(ident) = word(0) {
            let display = lookup(IDENTIFICATION, ident);
            push(
                output,
                tag(
                    "Identification",
                    Value::Unsigned(ident.into()),
                    Some(display),
                ),
            );
        }
        if let Some(language) = word(6) {
            let display = lookup(LANGUAGES, language);
            push(
                output,
                tag(
                    "LanguageCode",
                    Value::Unsigned(language.into()),
                    Some(display),
                ),
            );
        }
        let mut flags = 0;
        if let Some(raw) = word(10) {
            // the incremental save count is masked out
            flags = raw & 0xff0f;
            let display = bits(flags);
            push(
                output,
                tag("DocFlags", Value::Unsigned(flags.into()), Some(display)),
            );
        }
        if let Some(raw) = word(18) {
            let system = raw & 1;
            let display = if system == 0 { "Windows" } else { "Macintosh" };
            push(
                output,
                tag(
                    "System",
                    Value::Unsigned(system.into()),
                    Some(display.into()),
                ),
            );
            let word97 = (raw & 0x10) >> 4;
            let display = if word97 == 0 { "No" } else { "Yes" };
            push(
                output,
                tag(
                    "Word97",
                    Value::Unsigned(word97.into()),
                    Some(display.into()),
                ),
            );
        }
        // walk to the FibRgFcLcb blob
        let Some(words) = word(32) else {
            return;
        };
        let at = 34 + usize::from(words) * 2;
        let Some(longs) = word(at) else {
            return;
        };
        let at = at + 2 + usize::from(longs) * 4;
        let Some(pairs) = word(at) else {
            return;
        };
        let blob = at + 2;
        let size = usize::from(pairs) * 8;
        if blob + size > data.len() {
            return;
        }
        let mut offsets = Vec::new();
        for place in [0xf8, 0x120, 0x238] {
            if place + 8 > size {
                break;
            }
            offsets.push(order.u32(&data[blob + place..]));
            offsets.push(order.u32(&data[blob + place + 4..]));
        }
        if let Some(bytes) = data.get(blob + 0x2b8..blob + 0x2c0) {
            let (low, high) = match order {
                ByteOrder::Little => (order.u32(bytes), order.u32(&bytes[4..])),
                ByteOrder::Big => (order.u32(&bytes[4..]), order.u32(bytes)),
            };
            let ticks = (u64::from(high) << 32 | u64::from(low)) as f64;
            let seconds = ticks * 1e-7 - 11_644_473_600.0;
            if seconds > 0.0 {
                let mut item = ms_doc("ModifyDate", crate::number::unix_time(seconds).into(), None);
                item.priority = 0;
                push(output, item);
            }
        }
        self.words.push(Word {
            entry,
            flags,
            offsets,
        });
    }

    /// FLA and Scene7 VNT `Contents`: the VNT layout, then a UTF-16 XMP scan.
    fn contents(&mut self, data: &[u8], output: &mut Metadata) {
        let mut fla = fla_signature(data);
        if !fla {
            self.vignette(data, output);
        }
        if let Some((start, end)) = utf16_packet(data) {
            for message in crate::xmp::extract(&data[start..end], output) {
                warn(output, &message);
            }
            // the XMP format can name an FLA file without its signature
            let format = output
                .get(&TagSelector::named("Format"))
                .map(|tag| tag.value().to_string());
            fla |= format.as_deref() == Some("application/vnd.adobe.fla");
        }
        if fla {
            self.file_type = Some(FileType::new("FLA", "application/vnd.adobe.fla"));
        }
    }

    fn vignette(&mut self, data: &[u8], output: &mut Metadata) {
        // ^\0{4}.(.{1,255})\x60\xa1\x3f\x22\0{5}(.{8})
        const MARK: &[u8] = b"\x60\xa1\x3f\x22\0\0\0\0\0";
        if !data.starts_with(&[0; 4]) || data.len() < 6 {
            return;
        }
        // the name is greedy, so take the last marker within reach
        let window = &data[5..data.len().min(5 + 255 + MARK.len() + 8)];
        let Some(name_len) = (1..=255).rev().find(|len| {
            window
                .get(*len..*len + MARK.len() + 8)
                .is_some_and(|rest| rest.starts_with(MARK))
        }) else {
            return;
        };
        let size = &window[name_len + MARK.len()..name_len + MARK.len() + 8];
        let mut at = 5 + name_len + MARK.len() + 8;
        self.file_type = Some(FileType::new("VNT", "image/x-vignette"));
        let (width, height) = (
            ByteOrder::Little.u32(size),
            ByteOrder::Little.u32(&size[4..]),
        );
        push(
            output,
            Tag::new(Group::File, "ImageWidth", Value::Unsigned(width.into())),
        );
        push(
            output,
            Tag::new(Group::File, "ImageHeight", Value::Unsigned(height.into())),
        );
        // the name before the marker is the hidden OriginalFileName, not listed
        if data.get(at..at + 5) != Some(b"\x01\0\0\0\0") || at + 17 > data.len() {
            return;
        }
        let icc = ByteOrder::Little.u32(&data[at + 13..]) as usize;
        at += 17;
        if icc != 0 && at + icc < data.len() {
            push(
                output,
                Tag::new(
                    Group::IccProfile,
                    "ICC_Profile",
                    Value::Bytes(data[at..at + icc].to_vec()),
                ),
            );
            at += icc;
        }
        self.images.clear();
        self.classes.clear();
        // \x0bTargetRole1(?:.\x80|\xff\xff.\0.\0Vn(\w+))\0\0\x01.{4}(.{24})
        const ROLE: &[u8] = b"\x0bTargetRole1";
        let mut pos = at;
        while let Some(found) = find(&data[pos..], ROLE) {
            let start = pos + found + ROLE.len();
            pos = start;
            let rest = &data[start..];
            let (class, after) = if rest.len() >= 2 && rest[1] == 0x80 {
                (None, 2)
            } else if rest.starts_with(b"\xff\xff")
                && rest.get(3) == Some(&0)
                && rest.get(5) == Some(&0)
                && rest[6..].starts_with(b"Vn")
            {
                let word = rest[8..]
                    .iter()
                    .take_while(|byte| byte.is_ascii_alphanumeric() || **byte == b'_')
                    .count();
                if word == 0 {
                    continue;
                }
                (
                    Some(String::from_utf8_lossy(&rest[8..8 + word]).into_owned()),
                    8 + word,
                )
            } else {
                continue;
            };
            let Some(entry) = rest
                .get(after..after + 3 + 4 + 24)
                .filter(|entry| entry.starts_with(b"\0\0\x01"))
            else {
                continue;
            };
            pos = start + after + entry.len();
            let values = &entry[7..];
            let index = ByteOrder::Little.u32(values);
            if index == FREE {
                continue;
            }
            let coords: Vec<String> = (0..4)
                .map(|item| ByteOrder::Little.u32(&values[8 + item * 4..]).to_string())
                .collect();
            if self.images.insert(index, coords.join(" ")).is_some() {
                warn(output, "Duplicate image index");
            }
            if let Some(class) = class {
                self.classes.insert(index, class);
            }
        }
    }

    /// Sets document numbers, then reads each Word document table.
    /// Returns the file type a stream named, if any.
    pub(super) fn finish(mut self, order: ByteOrder, output: &mut Metadata) -> Option<FileType> {
        let mut numbers = HashMap::new();
        let mut used = Vec::new();
        number(&self.nodes, 0, None, &mut used, false, &mut numbers);
        let path = |entry: usize| -> Option<Box<[usize]>> {
            numbers
                .get(&entry)
                .and_then(|path: &Option<Vec<usize>>| path.as_ref())
                .filter(|path| !path.is_empty())
                .map(|path| path.clone().into_boxed_slice())
        };
        for (entry, tags) in &self.found {
            if let Some(document) = path(*entry) {
                for tag in &mut output.tags[tags.clone()] {
                    tag.document = Some(document.clone());
                }
            }
        }
        for word in std::mem::take(&mut self.words) {
            let document = path(word.entry);
            let wanted = word.flags & 0x200 != 0;
            let Some((_, _, table)) = self
                .tables
                .iter()
                .find(|(entry, one, _)| *one == wanted && path(*entry) == document)
            else {
                continue;
            };
            let start = output.tags.len();
            for (part, pair) in word.offsets.chunks(2).enumerate() {
                let [offset, length] =
                    [pair[0] as usize, pair.get(1).copied().unwrap_or(0) as usize];
                if length == 0 || offset + length > table.len() {
                    continue;
                }
                let block = &table[offset..offset + length];
                match part {
                    0 => dop(block, output),
                    1 => comments(block, order, output),
                    _ => saved_by(block, order, output),
                }
            }
            for tag in &mut output.tags[start..] {
                tag.document = document.clone();
            }
        }
        if !self.images.is_empty() {
            warn(output, "Image positions exist without corresponding images");
        }
        self.file_type
    }
}

/// The reference's `SetDocNum`: a sub-document level is added for every
/// second generation of storages below the root.
fn number(
    nodes: &HashMap<usize, Node>,
    index: usize,
    document: Option<&[usize]>,
    used: &mut Vec<usize>,
    meta: bool,
    numbers: &mut HashMap<usize, Option<Vec<usize>>>,
) {
    let Some(node) = nodes.get(&index) else {
        return;
    };
    if numbers.contains_key(&index) {
        return;
    }
    numbers.insert(index, document.map(<[usize]>::to_vec));
    if let Some(left) = node.left.filter(|left| *left != 0) {
        number(nodes, left, document, used, meta, numbers);
    }
    if let Some(right) = node.right.filter(|right| *right != 0) {
        number(nodes, right, document, used, meta, numbers);
    }
    if let Some(child) = node.child {
        let mut sub: Vec<usize> = document.map(<[usize]>::to_vec).unwrap_or_default();
        if meta {
            let level = sub.len();
            if used.len() <= level {
                used.resize(level + 1, 0);
            }
            sub.push(used[level]);
        } else if let Some(last) = sub.len().checked_sub(1) {
            if used.len() <= last {
                used.resize(last + 1, 0);
            }
            used[last] += 1;
            sub[last] = used[last];
        }
        number(nodes, child, Some(&sub), used, !meta, numbers);
    }
}

fn fla_signature(data: &[u8]) -> bool {
    // ^..\0+\xff\xff\x01\0\x0d\0CDocumentPage
    let Some(rest) = data.get(2..) else {
        return false;
    };
    let zeros = rest.iter().take_while(|byte| **byte == 0).count();
    zeros > 0 && rest[zeros..].starts_with(b"\xff\xff\x01\0\x0d\0CDocumentPage")
}

/// The extent of a UTF-16 XMP packet, from `<?xpacket begin=` with a byte
/// order mark to the end of `<?xpacket end=...?>`.
fn utf16_packet(data: &[u8]) -> Option<(usize, usize)> {
    let begin: Vec<u8> = "<?xpacket begin="
        .bytes()
        .flat_map(|byte| [byte, 0])
        .collect();
    let mut from = 0;
    let start = loop {
        let at = from + find(&data[from..], &begin)?;
        let after = &data[at + begin.len()..];
        if after.len() >= 4
            && matches!(after[0], b'\'' | b'"')
            && (after[1..].starts_with(b"\0\xff\xfe") || after[1..].starts_with(b"\xfe\xff"))
        {
            break at;
        }
        from = at + 1;
    };
    let mut from = start;
    loop {
        let end: Vec<u8> = "<?xpacket end="
            .bytes()
            .flat_map(|byte| [byte, 0])
            .collect();
        let at = from + find(&data[from..], &end)?;
        let rest = &data[at + end.len()..];
        if rest.len() >= 7
            && matches!(rest[0], b'\'' | b'"')
            && rest[1] == 0
            && matches!(rest[2], b'w' | b'r')
            && rest[3] == 0
            && matches!(rest[4], b'\'' | b'"')
            && rest[5] == 0
            && rest[6..].starts_with(b"?\0>")
        {
            let mut stop = at + end.len() + 9;
            if data.get(stop) == Some(&0) {
                stop += 1;
            }
            return Some((start, stop));
        }
        from = at + 1;
    }
}

fn find(data: &[u8], needle: &[u8]) -> Option<usize> {
    data.windows(needle.len())
        .position(|window| window == needle)
}

/// Word's DTTM packed date, which the reference prints without a zone.
fn dttm(value: u32) -> String {
    let year = (value >> 20) & 0x1ff;
    let year = if value != 0 { year + 1900 } else { year };
    format!(
        "{year:04}:{:02}:{:02} {:02}:{:02}:00",
        (value >> 16) & 0x0f,
        (value >> 11) & 0x1f,
        (value >> 6) & 0x1f,
        value & 0x3f
    )
}

/// The document properties: dates, revision and counts.
fn dop(block: &[u8], output: &mut Metadata) {
    let long = |at: usize| {
        block
            .get(at..at + 4)
            .map(|bytes| ByteOrder::Little.u32(bytes))
    };
    let short = |at: usize| {
        block
            .get(at..at + 2)
            .map(|bytes| ByteOrder::Little.u16(bytes))
    };
    for (at, name, priority) in [
        (20, "CreateDate", 0),
        (24, "ModifyDate", 0),
        (28, "LastPrinted", 1),
    ] {
        if let Some(value) = long(at) {
            let mut item = ms_doc(name, dttm(value).into(), None);
            item.priority = priority;
            push(output, item);
        }
    }
    if let Some(value) = short(32) {
        push(
            output,
            ms_doc("RevisionNumber", Value::Unsigned(value.into()), None),
        );
    }
    if let Some(minutes) = long(34) {
        let display = super::fpx::time_span(f64::from(minutes) * 60.0);
        push(
            output,
            ms_doc(
                "TotalEditTime",
                Value::Unsigned(minutes.into()),
                Some(display),
            ),
        );
    }
    for (at, name, wide) in [
        (38, "Words", true),
        (42, "Characters", true),
        (46, "Pages", false),
        (48, "Paragraphs", true),
        (56, "Lines", true),
    ] {
        let value = if wide {
            long(at)
        } else {
            short(at).map(u32::from)
        };
        if let Some(value) = value {
            push(output, ms_doc(name, Value::Unsigned(value.into()), None));
        }
    }
}

/// The comment authors: counted UTF-16 strings.
fn comments(block: &[u8], order: ByteOrder, output: &mut Metadata) {
    let mut pos = 0;
    while pos + 2 < block.len() {
        let length = usize::from(order.u16(&block[pos..])) * 2;
        pos += 2;
        let Some(text) = block.get(pos..pos + length) else {
            break;
        };
        pos += length;
        push(output, ms_doc("CommentBy", utf16(text, order).into(), None));
    }
}

/// The save history: author and path pairs.
fn saved_by(block: &[u8], order: ByteOrder, output: &mut Metadata) {
    if block.len() < 6 {
        return;
    }
    let mut count = order.u16(&block[2..]);
    let mut pos = 6;
    let next = |pos: &mut usize| -> Option<String> {
        let length = usize::from(order.u16(block.get(*pos..*pos + 2)?)) * 2;
        *pos += 2;
        let text = block.get(*pos..*pos + length)?;
        *pos += length;
        Some(utf16(text, order))
    };
    while count >= 2 {
        let Some(author) = next(&mut pos) else {
            break;
        };
        let Some(path) = next(&mut pos) else {
            break;
        };
        push(
            output,
            ms_doc("LastSavedBy", format!("{author} ({path})").into(), None),
        );
        count -= 2;
    }
}

fn lookup(table: &[(u16, &str)], value: u16) -> String {
    table
        .iter()
        .find_map(|(key, name)| (*key == value).then(|| (*name).to_owned()))
        .unwrap_or_else(|| format!("Unknown (0x{value:x})"))
}

fn bits(value: u16) -> String {
    const NAMES: &[(u16, &str)] = &[
        (0, "Template"),
        (1, "AutoText only"),
        (2, "Complex"),
        (3, "Has picture"),
        (8, "Encrypted"),
        (9, "1Table"),
        (10, "Read only"),
        (11, "Passworded"),
        (12, "ExtChar"),
        (13, "Load override"),
        (14, "Far east"),
        (15, "Obfuscated"),
    ];
    if value == 0 {
        return "(none)".into();
    }
    (0..16)
        .filter(|bit| value & (1 << bit) != 0)
        .map(|bit| {
            NAMES
                .iter()
                .find_map(|(key, name)| (*key == bit).then(|| (*name).to_owned()))
                .unwrap_or_else(|| format!("[{bit}]"))
        })
        .collect::<Vec<_>>()
        .join(", ")
}

const IDENTIFICATION: &[(u16, &str)] = &[
    (0x6a62, "MS Word 97"),
    (0x626a, "Word 98 Mac"),
    (0xa5dc, "Word 6.0/7.0"),
    (0xa5ec, "Word 8.0"),
];

const LANGUAGES: &[(u16, &str)] = &[
    (0x0400, "None"),
    (0x0401, "Arabic"),
    (0x0402, "Bulgarian"),
    (0x0403, "Catalan"),
    (0x0404, "Traditional Chinese"),
    (0x0804, "Simplified Chinese"),
    (0x0405, "Czech"),
    (0x0406, "Danish"),
    (0x0407, "German"),
    (0x0807, "German (Swiss)"),
    (0x0408, "Greek"),
    (0x0409, "English (US)"),
    (0x0809, "English (British)"),
    (0x0c09, "English (Australian)"),
    (0x040a, "Spanish (Castilian)"),
    (0x080a, "Spanish (Mexican)"),
    (0x040b, "Finnish"),
    (0x040c, "French"),
    (0x080c, "French (Belgian)"),
    (0x0c0c, "French (Canadian)"),
    (0x100c, "French (Swiss)"),
    (0x040d, "Hebrew"),
    (0x040e, "Hungarian"),
    (0x040f, "Icelandic"),
    (0x0410, "Italian"),
    (0x0810, "Italian (Swiss)"),
    (0x0411, "Japanese"),
    (0x0412, "Korean"),
    (0x0413, "Dutch"),
    (0x0813, "Dutch (Belgian)"),
    (0x0414, "Norwegian (Bokmal)"),
    (0x0814, "Norwegian (Nynorsk)"),
    (0x0415, "Polish"),
    (0x0416, "Portuguese (Brazilian)"),
    (0x0816, "Portuguese"),
    (0x0417, "Rhaeto-Romanic"),
    (0x0418, "Romanian"),
    (0x0419, "Russian"),
    (0x041a, "Croato-Serbian (Latin)"),
    (0x081a, "Serbo-Croatian (Cyrillic)"),
    (0x041b, "Slovak"),
    (0x041c, "Albanian"),
    (0x041d, "Swedish"),
    (0x041e, "Thai"),
    (0x041f, "Turkish"),
    (0x0420, "Urdu"),
    (0x0421, "Bahasa"),
    (0x0422, "Ukrainian"),
    (0x0423, "Byelorussian"),
    (0x0424, "Slovenian"),
    (0x0425, "Estonian"),
    (0x0426, "Latvian"),
    (0x0427, "Lithuanian"),
    (0x0429, "Farsi"),
    (0x042d, "Basque"),
    (0x042f, "Macedonian"),
    (0x0436, "Afrikaans"),
    (0x043e, "Malaysian"),
];
