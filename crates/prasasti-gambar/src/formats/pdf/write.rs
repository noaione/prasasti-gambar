//! Port of the reference's `WritePDF`: the Info dictionary and the XMP
//! metadata stream are written in an incremental update appended to the
//! file, between `%BeginExifToolUpdate` and `%EndExifToolUpdate`, so the
//! update can be reverted (`PDF-update:All`).

use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::sync::LazyLock;

use regex::bytes::Regex;

use super::object::{self, Dict, Object, encode_string};
use super::{Capture, XRef, XVal};
use crate::{
    Edit, EditOutcome, Error, Group, Metadata, ReadOptions, TagSelector, Value, WriteOptions,
    WriteReport, xmp,
};

const BEGIN: &[u8] = b"%BeginExifToolUpdate";
const END: &[u8] = b"%EndExifToolUpdate ";

/// An Info entry the reference writes: its key, name and format.
#[derive(Clone, Copy, PartialEq)]
enum Format {
    String,
    Date,
}

#[derive(Clone, Copy, PartialEq)]
enum ListKind {
    None,
    /// One string, comma separated.
    String,
    Array,
}

struct InfoTag {
    id: &'static str,
    name: &'static str,
    format: Format,
    list: ListKind,
}

const INFO: [InfoTag; 11] = [
    info(
        "AAPL:Keywords",
        "AppleKeywords",
        Format::String,
        ListKind::Array,
    ),
    info("Author", "Author", Format::String, ListKind::None),
    info("CreationDate", "CreateDate", Format::Date, ListKind::None),
    info("Creator", "Creator", Format::String, ListKind::None),
    info("Keywords", "Keywords", Format::String, ListKind::String),
    info("ModDate", "ModifyDate", Format::Date, ListKind::None),
    info("Producer", "Producer", Format::String, ListKind::None),
    info(
        "SourceModified",
        "SourceModified",
        Format::Date,
        ListKind::None,
    ),
    info("Subject", "Subject", Format::String, ListKind::None),
    info("Title", "Title", Format::String, ListKind::None),
    info("Trapped", "Trapped", Format::String, ListKind::None),
];

const fn info(id: &'static str, name: &'static str, format: Format, list: ListKind) -> InfoTag {
    InfoTag {
        id,
        name,
        format,
        list,
    }
}

fn info_tag(selector: &TagSelector) -> Option<&'static InfoTag> {
    if !matches!(selector.group, None | Some(Group::Pdf)) {
        return None;
    }
    INFO.iter()
        .find(|tag| tag.name.eq_ignore_ascii_case(&selector.name))
}

fn group_all(edit: &Edit, group: Group) -> bool {
    matches!(edit, Edit::Remove(selector)
        if selector.group == Some(group) && selector.name.eq_ignore_ascii_case("All"))
}

/// What the edits of one Info tag ask for, merged as the reference's new
/// value hash merges them.
#[derive(Default)]
struct NewValue {
    indices: Vec<usize>,
    /// Every old value goes (`-TAG=` or `-TAG=VALUE`).
    overwrite: bool,
    /// Old values that go (`-TAG-=VALUE`).
    delete: Vec<String>,
    values: Vec<String>,
    /// A date shift (`-TAG+=`/`-TAG-=` on a date).
    shift: Option<String>,
}

impl NewValue {
    fn overwrites(&self, old: &str) -> bool {
        self.overwrite || self.delete.iter().any(|value| value == old)
    }
}

/// Port of `InverseDateTime` without a date format or time zone flag.
fn inverse_date_time(value: &str) -> Option<String> {
    static ZONE: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?i)([-+])(\d{1,2}):?(\d{2})\s*(DST)?$").expect("regex")
    });
    let mut value = value.to_owned();
    let zone = if let Some(caps) = ZONE.captures(&value) {
        let zone = format!(
            "{}{:02}:{}",
            &caps[1],
            caps[2].parse::<u32>().ok()?,
            &caps[3]
        );
        let start = caps.get(0).expect("match").start();
        value.truncate(start);
        zone
    } else if value.ends_with(['Z', 'z']) {
        value.pop();
        "Z".into()
    } else {
        String::new()
    };
    static YEAR: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"\d{4}").expect("regex"));
    static PART: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"\d{1,2}").expect("regex"));
    static FRACTION: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"(\.\d+)\s*$").expect("regex"));
    let year = YEAR.find(&value)?;
    let mut parts: Vec<String> = PART
        .find_iter(&value[year.end()..])
        .map(|part| format!("{:0>2}", part.as_str()))
        .collect();
    if parts.len() < 3 {
        return None;
    }
    let seconds = parts.get(4).cloned();
    while parts.len() < 5 {
        parts.push("00".into());
    }
    let fraction = if parts.len() > 5 {
        FRACTION
            .captures(&value)
            .map_or_else(String::new, |caps| caps[1].to_owned())
    } else {
        String::new()
    };
    let seconds = match seconds {
        Some(seconds) if seconds.parse::<u32>().is_ok_and(|seconds| seconds < 60) => {
            format!(":{seconds}")
        }
        _ => ":00".into(),
    };
    let number = |text: &str| text.parse::<u32>().unwrap_or(0);
    if !(1..=12).contains(&number(&parts[0]))
        || !(1..=31).contains(&number(&parts[1]))
        || number(&parts[2]) > 24
        || number(&parts[3]) > 59
    {
        return None;
    }
    Some(format!(
        "{}:{}:{} {}:{}{seconds}{fraction}{zone}",
        year.as_str(),
        parts[0],
        parts[1],
        parts[2],
        parts[3]
    ))
}

/// Port of `WritePDFValue` before `EncodeString`: the bytes of the string.
fn pdf_value(value: &str, format: Format) -> Vec<u8> {
    match format {
        Format::String if !value.is_ascii() => {
            let mut out = b"\xfe\xff".to_vec();
            for ch in value.chars() {
                // pack('n') keeps the low 16 bits
                out.extend_from_slice(&(ch as u32 as u16).to_be_bytes());
            }
            out
        }
        Format::String => value.as_bytes().to_vec(),
        Format::Date => {
            static FRACTION: LazyLock<regex::Regex> =
                LazyLock::new(|| regex::Regex::new(r"(:\d{2})\.\d*").expect("regex"));
            static ZONE: LazyLock<regex::Regex> =
                LazyLock::new(|| regex::Regex::new(r"([-+]\d{2}):(\d{2})").expect("regex"));
            let value = FRACTION.replace(value, "$1");
            let value = ZONE.replace(&value, "${1}'${2}'");
            let value: String = value
                .chars()
                .filter(|ch| !matches!(ch, ' ' | ':'))
                .collect();
            format!("D:{value}").into_bytes()
        }
    }
}

/// The values the reading pass found for a PDF tag, newest Info first.
fn old_values(metadata: &Metadata, name: &str) -> Option<Vec<String>> {
    let tag = metadata
        .tags
        .iter()
        .find(|tag| tag.group == Group::Pdf && tag.name() == name)?;
    Some(match tag.value() {
        Value::List(items) => items.iter().map(ToString::to_string).collect(),
        value => vec![value.to_string()],
    })
}

struct Writer<'c> {
    crypt: Option<&'c mut super::crypt::Crypt>,
    newline: Vec<u8>,
}

impl Writer<'_> {
    /// Port of `EncodeString`, encrypting with the object's key.
    fn string(&mut self, value: &[u8], extension: &str) -> Vec<u8> {
        let mut value = value.to_vec();
        if let Some(crypt) = self.crypt.as_deref_mut() {
            crypt.apply(&mut value, extension, true);
        }
        encode_string(&value, &self.newline)
    }

    /// Port of `CryptObject`: encrypts the strings again.
    fn crypt_object(&mut self, object: &mut Object, extension: &str) {
        match object {
            Object::Raw(raw) if matches!(raw.first(), Some(b'(' | b'<')) => {
                let mut none = |_: &mut Vec<u8>| {};
                let value = object::read_value(raw, 0.0, &mut none);
                *raw = self.string(&value, extension);
            }
            Object::Dict(dict) => self.crypt_dict(dict, extension),
            Object::Array(items) => {
                for item in items {
                    self.crypt_object(item, extension);
                }
            }
            _ => {}
        }
    }

    fn crypt_dict(&mut self, dict: &mut Dict, extension: &str) {
        let need = dict.need_crypt.take();
        for (key, value) in &mut dict.entries {
            if let Some(need) = &need {
                let flag = need
                    .get(key)
                    .or_else(|| need.get("*"))
                    .copied()
                    .unwrap_or(false);
                if !flag {
                    continue;
                }
            }
            self.crypt_object(value, extension);
        }
    }

    /// Port of `WriteObject` for a top-level object with its stream.
    fn object(
        &mut self,
        out: &mut Vec<u8>,
        object: &mut Object,
        extension: &str,
        crypt_stream: bool,
    ) {
        if let Object::Dict(dict) = object
            && dict.stream_truthy()
        {
            if dict.decrypted == Some(true) {
                self.crypt_stream(dict, extension, crypt_stream);
            }
            let len = dict.stream.as_ref().map_or(0, Vec::len);
            dict.insert("Length", Object::Raw(len.to_string().into_bytes()));
            dict.order.push("Length".into());
            for key in ["Filter", "DecodeParms", "DL"] {
                dict.entries.remove(key);
            }
        }
        object::write(out, object, &self.newline);
    }

    /// Port of `CryptStream` when writing.
    fn crypt_stream(&mut self, dict: &mut Dict, extension: &str, crypt_stream: bool) {
        if !crypt_stream {
            return;
        }
        let kind = dict.raw("Type").unwrap_or_default().to_vec();
        match self.crypt.as_deref_mut() {
            Some(crypt) if kind != b"/XRef" && (crypt.meta || kind != b"/Metadata") => {
                let encrypt = dict.decrypted == Some(true);
                let stream = dict.stream.get_or_insert_with(Vec::new);
                crypt.apply(stream, extension, encrypt);
                dict.decrypted = if encrypt { None } else { Some(true) };
            }
            _ => dict.decrypted = Some(false),
        }
    }
}

/// `GetFreeEntries`: the free entries of the xref stream an earlier update
/// wrote.
fn free_entries(dict: &Dict) -> BTreeMap<u64, (u64, u64)> {
    let mut free = BTreeMap::new();
    let Some(Object::Array(widths)) = dict.get("W") else {
        return free;
    };
    let widths: Vec<String> = widths.iter().map(Object::text).collect();
    let wide = match widths.join(" ").as_str() {
        "1 4 2" => false,
        "1 8 2" => true,
        _ => return free,
    };
    let Some(Object::Array(index)) = dict.get("Index") else {
        return free;
    };
    let index: Vec<u64> = index.iter().map(|item| item.number() as u64).collect();
    let stream = dict.stream.as_deref().unwrap_or_default();
    let size = dict.entry_size;
    let mut pos = 0;
    for pair in index.chunks(2) {
        let (start, count) = (pair[0], pair.get(1).copied().unwrap_or(0));
        for offset in 0..count {
            if pos + size > stream.len() {
                break;
            }
            let entry = &stream[pos..pos + size];
            let be = |bytes: &[u8]| {
                bytes
                    .iter()
                    .fold(0u64, |acc, &byte| (acc << 8) | u64::from(byte))
            };
            let (kind, next, generation) = if wide {
                (entry[0], be(&entry[1..9]), be(&entry[9..11]))
            } else {
                (entry[0], be(&entry[1..5]), be(&entry[5..7]))
            };
            if kind == 0 {
                free.insert(start + offset, (next, generation));
            }
            pos += size;
        }
    }
    free
}

/// The object number and generation of `N G R`.
fn numbers(reference: &str) -> Option<(u64, u64)> {
    let mut parts = reference.split(' ');
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

fn reference_of(object: Option<&Object>) -> Option<String> {
    match object {
        Some(Object::Ref(reference)) => Some(reference.clone()),
        _ => None,
    }
}

pub(super) fn rewrite(
    input: &mut (impl Read + Seek),
    output: &mut impl Write,
    edits: &[Edit],
    options: &WriteOptions,
) -> Result<WriteReport, Error> {
    let mut report = WriteReport {
        outcomes: vec![EditOutcome::Absent; edits.len()],
        warnings: Vec::new(),
    };
    input.seek(SeekFrom::Start(0))?;
    let mut head = Vec::new();
    (&mut *input).take(1024).read_to_end(&mut head)?;
    let Some(caps) = super::HEADER.captures(&head) else {
        return Err(Error::UnsupportedFormat);
    };
    let base = caps[1].len() as u64;
    let (metadata, mut capture, version, mut crypt, xref) =
        super::capture(&mut *input, &ReadOptions::default());
    if version > 2.0 {
        return Err(Error::UnsafeRewrite(
            "Writing PDF newer than 2.0 is untested",
        ));
    }
    if let Some(message) = capture.error.take() {
        return Err(Error::UnsafeRewrite(leak(message)));
    }
    let warning = metadata
        .diagnostics
        .first()
        .map(|found| found.message.clone());
    if capture.main.is_none() || capture.root.is_none() || !capture.has_xref {
        let missing = if capture.main.is_none() {
            "Can't find Main object"
        } else if capture.root.is_none() {
            "Can't find Root object"
        } else {
            "Can't find xref object"
        };
        return Err(Error::UnsafeRewrite(warning.map_or(missing, leak)));
    }

    // the file up to a previous update of ours, or all of it
    let len = input.seek(SeekFrom::End(0))?;
    let tail_at = len.saturating_sub(64);
    input.seek(SeekFrom::Start(tail_at))?;
    let mut tail = Vec::new();
    input.read_to_end(&mut tail)?;
    static PREVIOUS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?s-u)%EndExifToolUpdate (\d+)\s+(startxref\s+\d+\s+%%EOF\s+)?\n?\z")
            .expect("regex")
    });
    let previous = PREVIOUS
        .captures(&tail)
        .map(|caps| object::number(&caps[1]) as u64);
    let revert = edits
        .iter()
        .position(|edit| group_all(edit, Group::PdfUpdate));
    let mut out = Vec::new();
    let copy_len = match previous {
        Some(at) => at + base,
        None => len,
    };
    if let Some(at) = previous {
        input.seek(SeekFrom::Start(at + base))?;
        let mut begin = Vec::new();
        (&mut *input)
            .take(BEGIN.len() as u64)
            .read_to_end(&mut begin)?;
        if begin != BEGIN {
            return Err(Error::UnsafeRewrite(
                "Previous ExifTool update is corrupted",
            ));
        }
        if let Some(index) = revert {
            copy(input, output, copy_len)?;
            report.outcomes[index] = EditOutcome::Applied;
            return Ok(report);
        }
    } else if revert.is_some() {
        return Err(Error::UnsafeRewrite(
            "File contains no previous ExifTool update",
        ));
    }

    let newline = capture.newline.clone();
    let mut main = capture.main.clone().expect("checked above");
    let mut root = capture.root.clone().expect("checked above");
    let mut meta_ref = reference_of(root.get("Metadata"));
    let (previous_info, mut next_object) = if previous.is_some() {
        let Some(prev) = &capture.prev else {
            return Err(Error::UnsafeRewrite(
                "Can't locate trailer dictionary prior to last edit",
            ));
        };
        let next = prev.number("Size") as u64;
        if meta_ref
            .as_deref()
            .and_then(numbers)
            .is_some_and(|(number, _)| number >= next)
        {
            meta_ref = None;
        }
        (prev.get("Info").cloned(), next)
    } else {
        (main.get("Info").cloned(), main.number("Size") as u64)
    };

    // the Info dictionary
    let clear_all = edits.iter().rposition(Edit::is_clear_all);
    let clear_pdf = edits
        .iter()
        .rposition(|edit| group_all(edit, Group::Pdf))
        .max(clear_all);
    let clear_xmp = edits
        .iter()
        .rposition(|edit| group_all(edit, Group::Xmp))
        .max(clear_all)
        .filter(|&at| !edits[at].keeps_block(crate::KeepBlock::Xmp));
    let mut info_changed = 0usize;
    let mut old = metadata;
    if let Some(at) = clear_pdf
        && capture.info.is_some()
    {
        capture.info = None;
        old.tags.retain(|tag| tag.group != Group::Pdf);
        info_changed += 1;
        report.outcomes[at] = EditOutcome::Applied;
    }
    let mut info = capture.info.take().unwrap_or_default();
    let info_ref = match &previous_info {
        Some(Object::Ref(reference)) => reference.clone(),
        Some(_) => {
            return Err(Error::UnsafeRewrite(
                "Info dictionary is not an indirect object",
            ));
        }
        None => format!("{next_object} 0 R"),
    };
    let mut writer = Writer {
        crypt: crypt.as_mut(),
        newline: newline.clone(),
    };
    if info.need_crypt.is_some() {
        writer.crypt_dict(&mut info, &info_ref);
    }

    let start = clear_pdf.map_or(0, |at| at + 1);
    let mut new_values: BTreeMap<&'static str, NewValue> = BTreeMap::new();
    for (index, edit) in edits.iter().enumerate().skip(start) {
        let Some(tag) = edit.selector().and_then(info_tag) else {
            continue;
        };
        let entry = new_values.entry(tag.id).or_default();
        entry.indices.push(index);
        match edit {
            Edit::Set(selector, value) => {
                let mut text = value.to_string();
                if tag.format == Format::Date {
                    text = inverse_date_time(&text).ok_or_else(|| Error::InvalidValue {
                        tag: selector.clone(),
                        reason: "Invalid date/time (use YYYY:mm:dd HH:MM:SS[.ss][+/-HH:MM|Z])",
                    })?;
                }
                if tag.id == "Trapped" {
                    text = format!("/{text}");
                }
                if !entry.overwrite || tag.list == ListKind::None {
                    entry.values.clear();
                }
                entry.overwrite = true;
                entry.values.push(text);
            }
            Edit::Remove(_) => {
                entry.overwrite = true;
                entry.values.clear();
            }
            Edit::AddItems(selector, value) => {
                if tag.format == Format::Date {
                    let shift = value.to_string();
                    crate::shift::check_time(&format!("+{shift}")).map_err(|_| {
                        Error::InvalidValue {
                            tag: selector.clone(),
                            reason: "Invalid shift string",
                        }
                    })?;
                    entry.shift = Some(format!("+{shift}"));
                } else {
                    entry.values.push(value.to_string());
                }
            }
            Edit::RemoveItems(selector, value) => {
                if tag.format == Format::Date {
                    let shift = value.to_string();
                    crate::shift::check_time(&format!("-{shift}")).map_err(|_| {
                        Error::InvalidValue {
                            tag: selector.clone(),
                            reason: "Invalid shift string",
                        }
                    })?;
                    entry.shift = Some(format!("-{shift}"));
                } else {
                    entry.delete.push(value.to_string());
                }
            }
            _ => {}
        }
    }
    for tag in &INFO {
        let Some(new) = new_values.get(tag.id) else {
            continue;
        };
        let mut values = Vec::new();
        let mut deleted = false;
        let mut changed = false;
        let mut new_items = new.values.clone();
        if let Some(found) = old_values(&old, tag.name) {
            for value in found {
                if let Some(shift) = &new.shift {
                    // a shifted date replaces its old value
                    if let Ok(shifted) = crate::shift::time(&value, shift) {
                        deleted = true;
                        changed = true;
                        new_items.push(shifted);
                        continue;
                    }
                }
                if new.overwrites(&value) {
                    deleted = true;
                    changed = true;
                } else {
                    values.push(value);
                }
            }
            if values.is_empty() {
                info.entries.remove(tag.id);
            }
        }
        if !(deleted || tag.list != ListKind::None || !info.entries.contains_key(tag.id)) {
            continue;
        }
        if !new_items.is_empty() {
            values.extend(new_items);
            changed = true;
        }
        if values.is_empty() {
            info.entries.remove(tag.id);
        } else {
            let value = match tag.list {
                ListKind::None => {
                    Object::Raw(writer.string(&pdf_value(&values[0], tag.format), &info_ref))
                }
                ListKind::String => Object::Raw(
                    writer.string(&pdf_value(&values.join(", "), tag.format), &info_ref),
                ),
                ListKind::Array => Object::Array(
                    values
                        .iter()
                        .map(|value| {
                            Object::Raw(writer.string(&pdf_value(value, tag.format), &info_ref))
                        })
                        .collect(),
                ),
            };
            if !info.entries.contains_key(tag.id) && !info.order.iter().any(|id| id == tag.id) {
                // a new key is written after the old ones, in key order
            }
            info.entries.insert(tag.id.to_owned(), value);
            changed = true;
        }
        if changed {
            info_changed += 1;
            for &index in &new.indices {
                report.outcomes[index] = EditOutcome::Applied;
            }
        }
    }
    if info_changed == 0
        && let Some(at) = previous
        && let Some(XVal::Offset(found)) = locate(&xref, &info_ref)
        && found > at
    {
        info_changed = 1;
    }

    let mut new_objects: BTreeMap<String, Option<Object>> = BTreeMap::new();
    let mut changes = info_changed;
    if info_changed > 0 {
        if info.entries.is_empty() {
            main.entries.remove("Info");
            if previous_info.is_some() {
                new_objects.insert(info_ref.clone(), None);
            }
        } else {
            new_objects.insert(info_ref.clone(), Some(Object::Dict(Box::new(info))));
            main.insert("Info", Object::Ref(info_ref.clone()));
            if previous_info.is_none() {
                next_object += 1;
            }
        }
    }

    // the XMP metadata stream
    let old_xmp = capture.xmp.last().cloned();
    let toolkit = xmp::toolkit(options);
    let xmp_from = clear_xmp.map_or(0, |at| at + 1);
    let takes = |edit: &Edit| {
        edit.selector()
            .is_some_and(|selector| xmp::writes(selector) && selector.group != Some(Group::Pdf))
    };
    let active: Vec<&Edit> = edits[xmp_from..]
        .iter()
        .filter(|edit| takes(edit))
        .collect();
    let base_packet = if clear_xmp.is_some() {
        None
    } else {
        old_xmp.as_deref()
    };
    // an item edit the Info dictionary also takes only shifts what XMP
    // holds; a value XMP cannot shift is skipped there, as in the reference
    let edit_only: Vec<bool> = active
        .iter()
        .map(|edit| {
            matches!(edit, Edit::AddItems(..) | Edit::RemoveItems(..))
                && edit.selector().and_then(info_tag).is_some()
        })
        .collect();
    let (rewritten, applied) = if active.is_empty() {
        (None, Vec::new())
    } else {
        xmp::apply(
            base_packet,
            &active,
            &edit_only,
            &toolkit,
            xmp::Carrier::Embedded,
            &mut report.warnings,
        )?
    };
    let mut applied = applied.into_iter();
    for (slot, edit) in report.outcomes[xmp_from..]
        .iter_mut()
        .zip(&edits[xmp_from..])
    {
        if takes(edit) && applied.next() == Some(true) {
            *slot = EditOutcome::Applied;
        }
    }
    let new_xmp = match (rewritten, clear_xmp) {
        (Some(rewritten), _) => Some(rewritten.packet),
        // the whole block goes, when there was one
        (None, Some(at)) if old_xmp.is_some() => {
            report.outcomes[at] = EditOutcome::Applied;
            Some(Vec::new())
        }
        _ => None,
    };
    let mut meta_changed = new_xmp.is_some();
    if !meta_changed
        && let Some(at) = previous
        && let Some(reference) = reference_of(root.get("Metadata"))
        && let Some(XVal::Offset(found)) = locate(&xref, &reference)
        && found > at
    {
        meta_changed = true;
    }
    let mut root_changed = false;
    if meta_changed {
        changes += usize::from(new_xmp.is_some());
        let packet = new_xmp.or_else(|| old_xmp.clone()).unwrap_or_default();
        if !packet.is_empty() {
            let reference = match meta_ref {
                Some(reference) => reference,
                None => {
                    let reference = format!("{next_object} 0 R");
                    next_object += 1;
                    root.insert("Metadata", Object::Ref(reference.clone()));
                    root_changed = true;
                    reference
                }
            };
            let mut dict = Dict {
                order: vec!["Type".into(), "Subtype".into()],
                ..Dict::default()
            };
            dict.insert("Type", Object::Raw(b"/Metadata".to_vec()));
            dict.insert("Subtype", Object::Raw(b"/XML".to_vec()));
            dict.stream = Some(packet);
            dict.decrypted = Some(true);
            new_objects.insert(reference, Some(Object::Dict(Box::new(dict))));
        } else if let Some(reference) = reference_of(root.get("Metadata")) {
            new_objects.insert(reference, None);
            root.entries.remove("Metadata");
            root_changed = true;
        }
    }
    let Some(root_ref) = reference_of(main.get("Root")) else {
        return Err(Error::UnsafeRewrite("Can't find Root dictionary"));
    };
    if !root_changed
        && let Some(at) = previous
        && let Some(XVal::Offset(found)) = locate(&xref, &root_ref)
        && found > at
    {
        root_changed = true;
    }
    if root_changed {
        new_objects.insert(root_ref, Some(Object::Dict(Box::new(root))));
    }

    copy(input, output, copy_len)?;
    if changes == 0 && new_objects.is_empty() {
        if previous.is_some() {
            input.seek(SeekFrom::Start(copy_len))?;
            std::io::copy(input, output)?;
        }
        return Ok(report);
    }

    // the incremental update
    let nl = newline.as_slice();
    let position = |out: &Vec<u8>| copy_len + out.len() as u64 - base;
    let old_eof = position(&out);
    out.extend_from_slice(BEGIN);
    let mut xref_entries: BTreeMap<u64, (u64, u64, bool)> = BTreeMap::new();
    let crypt_stream = crypt_streams(&capture, writer.crypt.is_some());
    for (reference, object) in &mut new_objects {
        let Some((number, mut generation)) = numbers(reference) else {
            break;
        };
        let Some(object) = object else {
            if generation < 65535 {
                generation += 1;
            }
            xref_entries.insert(number, (0, generation, true));
            continue;
        };
        xref_entries.insert(
            number,
            (position(&out) + nl.len() as u64, generation, false),
        );
        let extension = format!("{number} {generation} obj");
        out.extend_from_slice(nl);
        out.extend_from_slice(extension.as_bytes());
        writer.object(&mut out, object, &extension, crypt_stream);
        out.extend_from_slice(nl);
        out.extend_from_slice(b"endobj");
    }
    if previous.is_none() {
        main.insert("Prev", Object::Raw(capture.startxref.clone()));
    }
    xref_entries.insert(0, (0, 65535, true));
    if previous.is_some() {
        let free = if main.raw_is("Type", b"/XRef") {
            xref.dicts.first().map(free_entries).unwrap_or_default()
        } else {
            capture.main_free.clone()
        };
        for (number, (next, generation)) in free {
            xref_entries
                .entry(number)
                .or_insert((next, generation, true));
        }
    }
    let mut previous_free = 0;
    let numbers_desc: Vec<u64> = xref_entries.keys().rev().copied().collect();
    for number in numbers_desc {
        if !xref_entries[&number].2 {
            continue;
        }
        if number >= next_object {
            xref_entries.remove(&number);
            continue;
        }
        xref_entries.get_mut(&number).expect("present").0 = previous_free;
        previous_free = number;
    }
    main.insert("Size", Object::Raw(next_object.to_string().into_bytes()));
    if let Some(Object::Array(ids)) = main.entries.get_mut("ID")
        && ids.len() > 1
        && let Object::Raw(id) = &mut ids[1]
    {
        bump_id(id);
    }
    let startxref = position(&out) + nl.len() as u64;
    if main.raw_is("Type", b"/XRef") {
        xref_entries.insert(next_object, (position(&out) + nl.len() as u64, 0, false));
        next_object += 1;
        main.insert("Size", Object::Raw(next_object.to_string().into_bytes()));
        let wide = xref_entries.values().any(|entry| entry.0 > 0xffff_ffff);
        let mut stream = Vec::new();
        let mut index = Vec::new();
        let ids: Vec<u64> = xref_entries.keys().copied().collect();
        let mut last = 0;
        let mut at = 0;
        while at < ids.len() {
            let first = ids[at];
            loop {
                let id = ids[at];
                last = id;
                let (offset, generation, free) = xref_entries[&id];
                stream.push(u8::from(!free));
                if wide {
                    stream.extend_from_slice(&((offset >> 32) as u32).to_be_bytes());
                    stream.extend_from_slice(&(offset as u32).to_be_bytes());
                } else {
                    stream.extend_from_slice(&(offset as u32).to_be_bytes());
                }
                stream.extend_from_slice(&(generation as u16).to_be_bytes());
                at += 1;
                if at >= ids.len() || ids[at] != id + 1 {
                    break;
                }
            }
            index.push(Object::Raw(first.to_string().into_bytes()));
            index.push(Object::Raw((last - first + 1).to_string().into_bytes()));
        }
        let width = if wide { "8" } else { "4" };
        main.insert(
            "W",
            Object::Array(vec![
                Object::Raw(b"1".to_vec()),
                Object::Raw(width.as_bytes().to_vec()),
                Object::Raw(b"2".to_vec()),
            ]),
        );
        main.insert("Index", Object::Array(index));
        main.stream = Some(stream);
        main.decrypted = None;
        let extension = format!("{last} 0 obj");
        out.extend_from_slice(nl);
        out.extend_from_slice(extension.as_bytes());
        let mut object = Object::Dict(Box::new(main));
        writer.object(&mut out, &mut object, &extension, crypt_stream);
        out.extend_from_slice(nl);
        out.extend_from_slice(b"endobj");
    } else {
        out.extend_from_slice(nl);
        out.extend_from_slice(b"xref");
        out.extend_from_slice(nl);
        let mut end = Vec::new();
        if nl.len() == 1 {
            end.push(b' ');
        }
        end.extend_from_slice(nl);
        let ids: Vec<u64> = xref_entries.keys().copied().collect();
        let mut at = 0;
        while at < ids.len() {
            let first = ids[at];
            let mut section = Vec::new();
            let mut last;
            loop {
                let id = ids[at];
                last = id;
                let (offset, generation, free) = xref_entries[&id];
                let kind = if free { 'f' } else { 'n' };
                section
                    .extend_from_slice(format!("{offset:010} {generation:05} {kind}").as_bytes());
                section.extend_from_slice(&end);
                at += 1;
                if at >= ids.len() || ids[at] != id + 1 {
                    break;
                }
            }
            out.extend_from_slice(format!("{first} {}", last - first + 1).as_bytes());
            out.extend_from_slice(nl);
            out.extend_from_slice(&section);
        }
        out.extend_from_slice(b"trailer");
        object::write(&mut out, &Object::Dict(Box::new(main)), nl);
    }
    out.extend_from_slice(nl);
    out.extend_from_slice(END);
    out.extend_from_slice(old_eof.to_string().as_bytes());
    out.extend_from_slice(nl);
    out.extend_from_slice(b"startxref");
    out.extend_from_slice(nl);
    out.extend_from_slice(startxref.to_string().as_bytes());
    out.extend_from_slice(nl);
    out.extend_from_slice(b"%%EOF");
    out.extend_from_slice(nl);
    output.write_all(&out)?;
    if clear_pdf.is_some() || clear_xmp.is_some() {
        report.warnings.push(
            "[minor] ExifTool PDF edits are reversible. Deleted tags may be recovered!".into(),
        );
    }
    Ok(report)
}

/// Whether streams are encrypted: the reader's `$cryptStream`.
fn crypt_streams(_capture: &Capture, has_crypt: bool) -> bool {
    has_crypt
}

fn locate(xref: &XRef, reference: &str) -> Option<XVal> {
    xref.entries.get(reference).cloned().flatten()
}

/// Changes the first byte of the second document ID, as the reference does.
fn bump_id(id: &mut Vec<u8>) {
    if id.first() == Some(&b'<')
        && let Some(hex) = id.get(1..3)
        && hex.iter().all(u8::is_ascii_hexdigit)
    {
        let text = std::str::from_utf8(hex).expect("hex digits");
        let value = (u8::from_str_radix(text, 16).expect("hex digits")).wrapping_add(1);
        id.splice(1..3, format!("{value:02x}").into_bytes());
    } else if id.first() == Some(&b'(')
        && let Some(&ch) = id.get(1)
        && !matches!(ch, b'\\' | b')' | b'(')
    {
        let mut next = ch.wrapping_add(1);
        if matches!(next, b'(' | b')' | b'\\' | 0x00..=0x08 | 0x0a..=0x1f | 0x7f | 0xff) {
            next = b'a';
        }
        id[1] = next;
    }
}

fn copy(input: &mut (impl Read + Seek), output: &mut impl Write, len: u64) -> Result<(), Error> {
    input.seek(SeekFrom::Start(0))?;
    std::io::copy(&mut (&mut *input).take(len), output)?;
    Ok(())
}

/// A reference error message, kept for the life of the program as the
/// crate's errors hold static text.
fn leak(message: String) -> &'static str {
    Box::leak(message.into_boxed_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inverts_dates_like_the_reference() {
        assert_eq!(
            inverse_date_time("2020:01:02 03:04:05+04:00").as_deref(),
            Some("2020:01:02 03:04:05+04:00")
        );
        // the reference needs a month, a day and an hour after the year
        assert_eq!(inverse_date_time("2020:1:2"), None);
        assert_eq!(inverse_date_time("2020:13:02 00:00").as_deref(), None);
        assert_eq!(
            pdf_value("2020:01:02 03:04:05.5+04:00", Format::Date),
            b"D:20200102030405+04'00'"
        );
    }

    #[test]
    fn bumps_document_ids() {
        let mut id = b"<ff00>".to_vec();
        bump_id(&mut id);
        assert_eq!(id, b"<0000>");
        let mut id = b"(')".to_vec();
        bump_id(&mut id);
        assert_eq!(id, b"(a)");
    }
}
