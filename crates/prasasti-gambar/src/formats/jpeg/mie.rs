//! An MIE trailer rewritten the way the reference's `WriteMIEGroup` does:
//! MIE tags set, edited and removed in every group, and the EXIF, ICC,
//! IPTC and XMP of its `Meta` group. `formats::mie` reads it.

use std::borrow::Cow;
use std::cell::Cell;
use std::ops::Range;

use crate::formats::blocks::{compress, decompress};
use crate::formats::mie::{self as tables, Table, Target, Writable};
use crate::jpeg::Density;
use crate::{Edit, Error, Group, TagSelector, Value, WriteOptions, exif, iptc, xmp};

/// The blocks of the `Meta` group the writer edits or creates, in the
/// sorted order of MIE elements.
const BLOCKS: [&[u8]; 4] = [b"EXIF", b"ICCProfile", b"IPTC", b"XMP"];

/// The EXIF, ICC and XMP edits of a write, which the reference applies to
/// the `Meta` group as well as to the file's own blocks.
pub(in crate::formats) struct MetaEdits<'a> {
    pub icc: crate::icc::Replacement<'a>,
    pub exif: &'a [Edit],
    pub options: &'a WriteOptions,
    pub density: Option<Density>,
    pub xmp: &'a [&'a Edit],
    pub xmp_edit_only: &'a [bool],
    pub toolkit: &'a str,
    /// The file type the MIE document trails, `None` for a MIE file. XMP is
    /// not at its standard place in a trailer, so the reference leaves it.
    pub trailing: Option<&'static str>,
}

#[derive(Clone)]
enum Shift {
    Time(String),
    Number(f64),
}

/// The edits of one MIE tag folded like the reference's new-value hash.
struct NewValue {
    target: Target,
    name: String,
    /// The values to write, converted to their stored form.
    values: Vec<Vec<u8>>,
    /// Values whose existing tag or item goes (`-=`); `None` replaces
    /// whatever is there, an empty list keeps every item (`+=`).
    del: Option<Vec<String>>,
    shift: Option<Shift>,
    /// Whether the tag is written where it does not exist yet. Every MIE
    /// table is preferred, so even an unqualified name creates its tag.
    creating: bool,
    edits: Vec<usize>,
    applied: Cell<bool>,
}

/// The MIE edits of a write, in the order the reference sorts new tags.
#[derive(Default)]
pub(in crate::formats) struct Plan {
    values: Vec<NewValue>,
    /// `MIE:All` removals, which drop the trailer.
    delete: Vec<usize>,
    removed: Cell<bool>,
    count: usize,
    /// Edits that create an MIE tag. The reference then creates no EXIF,
    /// IPTC or XMP block in `Meta` for them, but still edits one there.
    creating: Vec<Edit>,
}

impl Plan {
    pub(in crate::formats) fn is_empty(&self) -> bool {
        self.values.is_empty() && self.delete.is_empty()
    }

    /// Whether each planned edit changed a trailer.
    pub(in crate::formats) fn applied(&self) -> Vec<bool> {
        let mut applied = vec![false; self.count];
        for value in self.values.iter().filter(|value| value.applied.get()) {
            for index in &value.edits {
                applied[*index] = true;
            }
        }
        if self.removed.get() {
            for index in &self.delete {
                applied[*index] = true;
            }
        }
        applied
    }

    fn deletes(&self) -> bool {
        !self.delete.is_empty()
    }

    fn creates(&self, edit: &Edit) -> bool {
        self.creating.contains(edit)
    }
}

/// Whether the selector names an MIE tag, or all of MIE for removal.
pub(in crate::formats) fn writes(selector: &TagSelector) -> bool {
    selector.group.is_none_or(|group| group == Group::Mie)
        && tables::targets(&selector.name).is_ok_and(|found| !found.is_empty())
}

/// Whether an edit goes to MIE trailers: an MIE tag, or `MIE:All`
/// removal.
pub(in crate::formats) fn takes(edit: &Edit) -> bool {
    edit.selector().is_some_and(|selector| {
        writes(selector)
            || matches!(edit, Edit::Remove(_))
                && selector.group == Some(Group::Mie)
                && selector.name.eq_ignore_ascii_case("All")
    })
}

fn invalid_value(selector: &TagSelector, reason: &'static str) -> Error {
    Error::InvalidValue {
        tag: selector.clone(),
        reason,
    }
}

/// The reference's `IsInt`.
pub(super) fn is_int(text: &str) -> bool {
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
}

/// The reference's `IsHex`.
pub(super) fn hex(text: &str) -> Option<u64> {
    let digits = text.strip_prefix("0x").unwrap_or(text);
    (1..=8)
        .contains(&digits.len())
        .then(|| u64::from_str_radix(digits, 16).ok())
        .flatten()
}

fn is_rational(text: &str) -> Option<(i64, i64)> {
    let (numerator, denominator) = text.split_once('/')?;
    let denominator = denominator.parse().ok().filter(|_| {
        !denominator.is_empty() && denominator.bytes().all(|byte| byte.is_ascii_digit())
    })?;
    is_int(numerator).then(|| Some((numerator.parse().ok()?, denominator)))?
}

fn int_range(format: &str) -> (i128, i128) {
    match format {
        "int8u" => (0, 0xff),
        "int8s" => (-0x80, 0x7f),
        "int16u" => (0, 0xffff),
        "int16s" => (-0x8000, 0x7fff),
        "int32u" => (0, 0xffff_ffff),
        "int32s" => (-0x8000_0000, 0x7fff_ffff),
        _ => (i128::MIN, i128::MAX),
    }
}

/// The reference's `CheckValue`, returning the value as it would store it.
pub(super) fn check_value(text: &str, format: &str, count: i32) -> Result<String, &'static str> {
    if matches!(format, "string" | "undef") {
        return Ok(text.to_owned());
    }
    let values: Vec<&str> = if count != 1 {
        text.split_whitespace().collect()
    } else {
        vec![text]
    };
    let wanted = if count < 0 {
        if values.is_empty() {
            return Ok(text.to_owned());
        }
        values.len()
    } else {
        count as usize
    };
    if values.len() > wanted {
        return Err("Too many values specified");
    }
    if values.len() < wanted {
        return Err("Not enough values specified");
    }
    let mut whole = text.to_owned();
    for value in values {
        if format.starts_with("int") {
            let number: i128 = if is_int(value) {
                value.parse().map_err(|_| "Not an integer")?
            } else if let Some(number) = hex(value) {
                whole = number.to_string();
                i128::from(number)
            } else if crate::number::is_float(value) && count == 1 {
                let number: f64 = value.parse().map_err(|_| "Not an integer")?;
                let rounded = (number + if number < 0.0 { -0.5 } else { 0.5 }).trunc() as i128;
                whole = rounded.to_string();
                rounded
            } else {
                return Err("Not an integer");
            };
            let (low, high) = int_range(format);
            if number < low {
                return Err("Value below the format minimum");
            }
            if number > high {
                return Err("Value above the format maximum");
            }
        } else if crate::number::is_float(value) {
            if format.ends_with('u') && value.parse::<f64>().is_ok_and(|number| number < 0.0) {
                return Err("Must be a positive number");
            }
        } else if value == "inf" || value == "undef" {
        } else if let Some((numerator, _)) = is_rational(value) {
            if numerator < 0 && format.ends_with('u') {
                return Err("Must be an unsigned rational");
            }
        } else {
            return Err("Not a floating point number");
        }
    }
    Ok(whole)
}

/// The value split from units in parentheses at its end.
fn split_units(text: &str) -> Option<(&str, &str)> {
    let body = text.strip_suffix(')')?;
    let open = body.find('(')?;
    Some((&body[..open], &body[open + 1..]))
}

/// The reference's `CheckMIE`: units must be ones the tag allows.
fn check(selector: &TagSelector, text: &str, info: &Writable) -> Result<String, Error> {
    let fail = |reason| invalid_value(selector, reason);
    if !info.units.is_empty()
        && let Some((value, units)) = split_units(text)
    {
        let units = info
            .units
            .iter()
            .find(|allowed| allowed.eq_ignore_ascii_case(units))
            .ok_or_else(|| fail("units the tag does not allow"))?;
        let value = check_value(value, info.format, info.count).map_err(fail)?;
        return Ok(format!("{value}({units})"));
    }
    if !matches!(info.format, "string" | "undef") && text.ends_with(')') {
        return Err(fail("Units not supported"));
    }
    check_value(text, info.format, info.count).map_err(fail)
}

/// The reference's `ToDMS($val, 3)`: signed degrees, minutes and seconds.
fn to_dms_signed(value: f64) -> String {
    let parts = exif::to_dms(value);
    if value >= 0.0 {
        return parts;
    }
    parts
        .split(' ')
        .map(|part| crate::number::perl(-part.parse::<f64>().unwrap_or(0.0)))
        .collect::<Vec<_>>()
        .join(" ")
}

/// One value as the reference stores it, before `CheckMIE`.
fn text(selector: &TagSelector, value: &Value, info: &Writable) -> Result<String, Error> {
    let text = match value {
        Value::Rational(ratio) => format!("{}/{}", ratio.numerator, ratio.denominator),
        Value::List(items) => items
            .iter()
            .map(|item| {
                text(
                    selector,
                    item,
                    &Writable {
                        degrees: false,
                        ..*info
                    },
                )
            })
            .collect::<Result<Vec<_>, _>>()?
            .join(" "),
        Value::Struct(_) => return Err(invalid_value(selector, "MIE has no structures")),
        Value::Bytes(bytes) => String::from_utf8_lossy(bytes).into_owned(),
        _ => value.to_string(),
    };
    if !info.degrees {
        return Ok(text);
    }
    if !crate::number::is_float(&text) {
        return Err(invalid_value(selector, "Not a floating point number"));
    }
    Ok(to_dms_signed(text.parse().unwrap_or(0.0)))
}

/// The stored items of a value: one per list item for a list tag.
fn items(selector: &TagSelector, value: &Value, target: &Target) -> Result<Vec<Vec<u8>>, Error> {
    let info = &target.info;
    if (target.table, target.id.as_str()) == (Table::Main, "zmie") {
        // the reference's ValueConvInv for the signature is always empty
        return Ok(vec![Vec::new()]);
    }
    match value {
        Value::Bytes(bytes) if info.format == "undef" => Ok(vec![bytes.clone()]),
        Value::List(items) if info.list => items
            .iter()
            .map(|item| Ok(check(selector, &text(selector, item, info)?, info)?.into_bytes()))
            .collect(),
        _ => Ok(vec![
            check(selector, &text(selector, value, info)?, info)?.into_bytes(),
        ]),
    }
}

/// One edit of one MIE tag, converted to stored values.
enum Converted {
    Remove,
    Set(Vec<Vec<u8>>),
    Add(Vec<Vec<u8>>),
    Delete(String),
    Shift(Shift),
}

fn convert(edit: &Edit, selector: &TagSelector, target: &Target) -> Result<Converted, Error> {
    let info = target.info;
    Ok(match edit {
        Edit::Remove(_) => Converted::Remove,
        Edit::Set(_, value) => Converted::Set(items(selector, value, target)?),
        Edit::AddItems(_, value) if info.list => Converted::Add(items(selector, value, target)?),
        Edit::AddItems(_, value) | Edit::RemoveItems(_, value) => {
            let subtract = matches!(edit, Edit::RemoveItems(..));
            let amount = text(
                selector,
                value,
                &Writable {
                    degrees: false,
                    ..info
                },
            )?;
            if info.list || (subtract && !info.time) {
                Converted::Delete(text(selector, value, &info)?)
            } else if info.time {
                let shift = format!("{}{amount}", if subtract { '-' } else { '+' });
                crate::shift::check_time(&shift)
                    .map_err(|_| invalid_value(selector, "invalid date/time shift"))?;
                Converted::Shift(Shift::Time(shift))
            } else if crate::number::is_float(&amount) {
                Converted::Shift(Shift::Number(amount.parse().unwrap_or(0.0)))
            } else {
                return Err(invalid_value(selector, "the shift value is not a number"));
            }
        }
        Edit::ClearExif | Edit::ClearAll | Edit::ClearExcept(_) => unreachable!("names no tag"),
    })
}

/// Folds the MIE edits like the reference's `SetNewValue`. A `secondary`
/// edit names a tag another family writes first; a value MIE cannot store
/// skips its MIE copy instead of failing the write.
pub(in crate::formats) fn plan(edits: &[&Edit], secondary: &[bool]) -> Result<Plan, Error> {
    let mut plan = Plan {
        count: edits.len(),
        ..Plan::default()
    };
    for (index, edit) in edits.iter().enumerate() {
        let selector = edit.selector().expect("MIE edits name a tag");
        if matches!(edit, Edit::Remove(_))
            && selector.group == Some(Group::Mie)
            && selector.name.eq_ignore_ascii_case("All")
        {
            plan.delete.push(index);
            continue;
        }
        let targets = tables::targets(&selector.name).map_err(|()| {
            invalid_value(selector, "the tag does not support alternate languages")
        })?;
        if targets.is_empty() {
            return Err(Error::UnsupportedTag(selector.clone()));
        }
        for target in targets {
            let converted = convert(edit, selector, &target);
            let converted = match converted {
                Err(_) if secondary[index] => continue,
                other => other?,
            };
            let at = match plan.values.iter().position(|value| value.target == target) {
                Some(at) => at,
                None => {
                    plan.values.push(NewValue {
                        name: selector.name.clone(),
                        target: target.clone(),
                        values: Vec::new(),
                        del: None,
                        shift: None,
                        creating: false,
                        edits: Vec::new(),
                        applied: Cell::new(false),
                    });
                    plan.values.len() - 1
                }
            };
            if matches!(converted, Converted::Set(_) | Converted::Add(_))
                && !plan.creating.contains(edit)
            {
                plan.creating.push((*edit).clone());
            }
            let new = &mut plan.values[at];
            new.edits.push(index);
            let list = target.info.list;
            match converted {
                Converted::Remove => {
                    new.values.clear();
                    new.del = None;
                    new.shift = None;
                    new.creating = false;
                }
                Converted::Set(items) => {
                    if list && new.del.is_some() {
                        new.values.extend(items);
                    } else {
                        new.values = items;
                    }
                    new.creating = true;
                }
                Converted::Add(items) => {
                    new.del.get_or_insert_default();
                    new.values.extend(items);
                    new.creating = true;
                }
                Converted::Delete(gone) => new.del.get_or_insert_default().push(gone),
                Converted::Shift(shift) => {
                    new.del.get_or_insert_default();
                    new.shift = Some(shift);
                }
            }
        }
    }
    // the reference creates a tag unless it shifts or deletes values
    for new in &mut plan.values {
        if !new.target.info.list {
            new.creating = new.shift.is_none()
                && new
                    .del
                    .as_ref()
                    .is_none_or(|del| del.is_empty() || del.iter().any(String::is_empty));
        }
    }
    plan.values.sort_by(|a, b| a.target.id.cmp(&b.target.id));
    Ok(plan)
}

/// The reference's `IsUTF8`: 0 for ASCII, 1 for UTF-8, 2 when a character
/// needs more than 16 bits, -1 for anything else.
fn utf8_kind(bytes: &[u8]) -> i8 {
    if bytes.is_ascii() {
        return 0;
    }
    match std::str::from_utf8(bytes) {
        Ok(text) if text.chars().any(|c| matches!(c, '\u{fffe}' | '\u{ffff}')) => -1,
        Ok(text) if text.chars().any(|c| u32::from(c) > 0xffff) => 2,
        Ok(_) => 1,
        Err(_) => -1,
    }
}

/// The reference's `WriteValue` for a numeric format.
fn write_value(text: &str, format: &str, count: i32, big: bool) -> Option<Vec<u8>> {
    let values: Vec<&str> = text.split_whitespace().collect();
    let count = if count < 0 {
        values.len()
    } else {
        count.max(1) as usize
    };
    if values.len() < count {
        return None;
    }
    let mut out = Vec::new();
    let mut put = |value: u64, width: usize| {
        let bytes = value.to_be_bytes();
        let mut bytes = bytes[8 - width..].to_vec();
        if !big {
            bytes.reverse();
        }
        out.extend(bytes);
    };
    for value in &values[..count] {
        if let Some(width) = match format {
            "int8u" | "int8s" => Some(1),
            "int16u" | "int16s" => Some(2),
            "int32u" | "int32s" => Some(4),
            _ => None,
        } {
            let number: i128 = if is_int(value) {
                value.parse().ok()?
            } else if let Some(number) = hex(value) {
                i128::from(number)
            } else if crate::number::is_float(value) {
                let number: f64 = value.parse().ok()?;
                (number + if number < 0.0 { -0.5 } else { 0.5 }).trunc() as i128
            } else {
                return None;
            };
            put(number as u64, width);
            continue;
        }
        let (max, width) = match format {
            "rational64u" => (u32::MAX, 4),
            "rational64s" => (i32::MAX as u32, 4),
            "rational32u" => (0xffff, 2),
            _ => (0x7fff, 2),
        };
        let (numerator, denominator) = match *value {
            "inf" => (1, 0),
            "undef" => (0, 0),
            _ => match is_rational(value) {
                Some(ratio) => ratio,
                None if crate::number::is_float(value) => {
                    crate::number::rationalize(value.parse().ok()?, max)
                }
                None => return None,
            },
        };
        put(numerator as u64, width);
        put(denominator as u64, width);
    }
    Some(out)
}

/// One MIE element: `start` is its `~` sync byte and `value` its data. For an
/// uncompressed group, `value` runs from its contents to its terminator.
struct Element<'a> {
    format: u8,
    tag: &'a [u8],
    start: usize,
    value: Range<usize>,
}

const MAX_DEPTH: u8 = 16;

fn invalid() -> Error {
    Error::UnsafeRewrite("a malformed MIE trailer")
}

fn is_group(format: u8) -> bool {
    format & 0xf3 == 0x10
}

fn is_compressed(format: u8) -> bool {
    format & 0x04 != 0
}

fn big_endian(format: u8) -> bool {
    format & 0x08 == 0
}

fn group_format(big: bool) -> u8 {
    if big { 0x10 } else { 0x18 }
}

fn element(data: &[u8], at: usize, big: bool, depth: u8) -> Option<Element<'_>> {
    let header = data.get(at..at.checked_add(4)?)?;
    if header[0] != b'~' {
        return None;
    }
    let (format, tag_end) = (header[1], at + 4 + usize::from(header[2]));
    let tag = data.get(at + 4..tag_end)?;
    let (mut len, mut value) = (u64::from(header[3]), tag_end);
    if len > 252 {
        let count = 1 << (256 - len);
        let bytes = data.get(value..value + count)?;
        let fold = |sum: u64, byte: &u8| sum << 8 | u64::from(*byte);
        len = if big {
            bytes.iter().fold(0, fold)
        } else {
            bytes.iter().rev().fold(0, fold)
        };
        value += count;
    }
    let mut end = value.checked_add(usize::try_from(len).ok()?)?;
    data.get(value..end)?;
    // like the reference, an uncompressed group runs to its terminator
    // whatever length its header gives
    if !tag.is_empty() && is_group(format) && !is_compressed(format) {
        end = group(data, value, big_endian(format), depth.checked_sub(1)?)?.2;
    }
    Some(Element {
        format,
        tag,
        start: at,
        value: value..end,
    })
}

/// The elements of the group whose contents start at `at`, then where its
/// terminator starts and ends.
fn group(
    data: &[u8],
    mut at: usize,
    big: bool,
    depth: u8,
) -> Option<(Vec<Element<'_>>, usize, usize)> {
    let mut elements = Vec::new();
    loop {
        let element = element(data, at, big, depth)?;
        if element.tag.is_empty() {
            return Some((elements, at, element.value.end));
        }
        at = element.value.end;
        elements.push(element);
    }
}

/// The `0MIE` header and the elements of the main group.
#[cfg(test)]
fn main(data: &[u8]) -> Option<(Element<'_>, Vec<Element<'_>>, usize)> {
    let format = *data.get(1)?;
    if !data.starts_with(b"~") || !matches!(format, 0x10 | 0x18) {
        return None;
    }
    let big = big_endian(format);
    let header = element(data, 0, big, MAX_DEPTH).filter(|header| header.tag == b"0MIE")?;
    let (elements, _, end) = group(data, header.value.start, big, MAX_DEPTH)?;
    Some((header, elements, end))
}

/// What a group still has to write, in sorted order: a new tag, a child
/// group, or a `Meta` block.
enum Pending<'p> {
    Tag(usize),
    Group(Table, &'static str),
    Block(&'p [u8]),
}

impl Pending<'_> {
    fn key<'k>(&'k self, plan: &'k Plan) -> &'k [u8] {
        match self {
            Self::Tag(index) => plan.values[*index].target.id.as_bytes(),
            Self::Group(_, tag) => tag.as_bytes(),
            Self::Block(tag) => tag,
        }
    }
}

/// Where a group is written: inside compressed data (`packed`), whether
/// it ends with the extended terminator, and where its document or
/// compressed buffer starts in the output.
#[derive(Clone, Copy)]
struct Place {
    packed: bool,
    extended: bool,
    base: usize,
}

struct Writer<'a, 'e> {
    edits: &'a [&'e Edit],
    meta: Option<&'a MetaEdits<'a>>,
    plan: &'a Plan,
    /// Shifted values, by new value.
    shifted: Vec<Option<Vec<u8>>>,
    applied: &'a mut [bool],
    offset_minutes: Option<i16>,
    warnings: &'a mut Vec<String>,
    budget: u64,
}

fn push(out: &mut Vec<u8>, format: u8, tag: &[u8], value: &[u8], big: bool) -> Result<(), Error> {
    let order = |bytes: &[u8]| {
        let mut bytes = bytes.to_vec();
        if !big {
            bytes.reverse();
        }
        bytes
    };
    let (code, extended) = match value.len() {
        len @ 0..253 => (len as u8, Vec::new()),
        len => match u16::try_from(len) {
            Ok(len) => (255, order(&len.to_be_bytes())),
            Err(_) => {
                let len = u32::try_from(len)
                    .ok()
                    .filter(|len| *len <= 0x7fff_ffff)
                    .ok_or(Error::LimitExceeded("MIE element bytes"))?;
                (254, order(&len.to_be_bytes()))
            }
        },
    };
    let tag_len = u8::try_from(tag.len()).map_err(|_| invalid())?;
    out.extend([b'~', format, tag_len, code]);
    out.extend(tag);
    out.extend(extended);
    out.extend(value);
    Ok(())
}

/// Writes a value the reference compressed, compressed again when that
/// is smaller.
fn push_packed(
    out: &mut Vec<u8>,
    format: u8,
    tag: &[u8],
    value: &[u8],
    big: bool,
) -> Result<(), Error> {
    let packed = compress(value)?;
    if packed.len() < value.len() {
        push(out, format | 0x04, tag, &packed, big)
    } else {
        push(out, format, tag, value, big)
    }
}

/// A tag name without the units at its end, as the reference matches it.
fn bare(tag: &[u8]) -> &[u8] {
    match (tag.last(), tag.iter().position(|byte| *byte == b'(')) {
        (Some(b')'), Some(open)) => &tag[..open],
        _ => tag,
    }
}

impl Writer<'_, '_> {
    fn warn(&mut self, message: String) {
        if !self.warnings.contains(&message) {
            self.warnings.push(message);
        }
    }

    /// The edited IPTC block, or `None` when there is none to write.
    fn iptc(&mut self, old: Option<&[u8]>) -> Result<Option<Vec<u8>>, Error> {
        let positions: Vec<usize> = (0..self.edits.len())
            .filter(|index| old.is_some() || !self.plan.creates(self.edits[*index]))
            .collect();
        let edits: Vec<&Edit> = positions.iter().map(|index| self.edits[*index]).collect();
        let (replacement, outcomes) = iptc::apply(old, &edits, self.offset_minutes, self.warnings)?;
        for (index, outcome) in positions.into_iter().zip(outcomes) {
            self.applied[index] |= outcome;
        }
        Ok(replacement
            .or_else(|| old.map(<[u8]>::to_vec))
            .filter(|block| !block.is_empty()))
    }

    /// The edited block of a `Meta` element, `None` when there is none to
    /// write. `compact` XMP sits in compressed data, which the reference
    /// writes without padding.
    fn block(
        &mut self,
        tag: &[u8],
        old: Option<&[u8]>,
        compact: bool,
    ) -> Result<Option<Vec<u8>>, Error> {
        let kept = || old.map(<[u8]>::to_vec);
        let new = match (tag, self.meta) {
            (b"IPTC", _) => return self.iptc(old),
            (b"EXIF", Some(meta)) => {
                let edits: Vec<Edit> = meta
                    .exif
                    .iter()
                    // an edit that creates an MIE tag creates no EXIF directory here
                    .filter(|edit| {
                        !self.plan.creates(edit)
                            || old
                                .zip(edit.selector())
                                .is_some_and(|(old, selector)| exif::has_directory(old, selector))
                    })
                    .cloned()
                    .collect();
                let (replacement, report) = exif::apply(old, &edits, meta.options, meta.density)?;
                for warning in report.warnings() {
                    self.warn(warning.clone());
                }
                if report.changed() {
                    replacement
                } else {
                    kept()
                }
            }
            (b"ICCProfile", Some(meta)) => match meta.icc {
                Some(profile) => profile.map(<[u8]>::to_vec),
                None => kept(),
            },
            (b"XMP", Some(meta)) if !meta.xmp.is_empty() => {
                let carrier = if compact {
                    xmp::Carrier::ReadOnly
                } else {
                    xmp::Carrier::Embedded
                };
                let (edits, edit_only): (Vec<&Edit>, Vec<bool>) = meta
                    .xmp
                    .iter()
                    .zip(meta.xmp_edit_only)
                    .filter(|(edit, _)| old.is_some() || !self.plan.creates(edit))
                    .map(|(edit, only)| (*edit, *only))
                    .unzip();
                let (packet, _) = xmp::apply(
                    old,
                    &edits,
                    &edit_only,
                    meta.toolkit,
                    carrier,
                    self.warnings,
                )?;
                match meta.trailing {
                    // the reference warns when it would open this XMP, or
                    // create one here
                    Some(host) if old.is_some() || packet.is_some() => {
                        self.warn(format!(
                            "Not editing non-standard XMP at {host}-Trailer-MIE-XMP"
                        ));
                        kept()
                    }
                    _ => packet.map(|rewritten| rewritten.packet).or_else(kept),
                }
            }
            _ => kept(),
        };
        Ok(new.filter(|block| !block.is_empty()))
    }

    /// Whether a new value goes somewhere inside `table`.
    fn edits_inside(&self, table: Table) -> bool {
        table == Table::Meta
            || self.plan.values.iter().any(|value| {
                let mut at = Some(value.target.table);
                while let Some(current) = at {
                    if current == table {
                        return true;
                    }
                    at = tables::parent(current).map(|(parent, _)| parent);
                }
                false
            })
    }

    /// The tags and groups a group writes, sorted by tag as the reference
    /// sorts its new tags and directories together.
    fn pending(&self, table: Table) -> Vec<Pending<'static>> {
        let mut pending: Vec<Pending<'static>> = (0..self.plan.values.len())
            .filter(|index| self.plan.values[*index].target.table == table)
            .map(Pending::Tag)
            .collect();
        for child in [
            Table::Meta,
            Table::Doc,
            Table::Geo,
            Table::Gps,
            Table::Utm,
            Table::Image,
            Table::Preview,
            Table::Thumbnail,
            Table::Audio,
            Table::Video,
            Table::Camera,
            Table::Orient,
            Table::Lens,
            Table::Extender,
            Table::Flash,
            Table::MakerNotes,
            Table::Canon,
        ] {
            if let Some((parent, tag)) = tables::parent(child)
                && parent == table
                && self.edits_inside(child)
            {
                pending.push(Pending::Group(child, tag));
            }
        }
        if table == Table::Meta {
            pending.extend(BLOCKS.map(Pending::Block));
        }
        pending.sort_by(|a, b| a.key(self.plan).cmp(b.key(self.plan)));
        pending
    }

    /// The reference's `IsOverwriting`: 1 to replace the old value, 0 to
    /// keep it, -1 when that depends on the value.
    fn overwrites(&mut self, index: usize, old: Option<&str>) -> i8 {
        let new = &self.plan.values[index];
        let Some(del) = &new.del else {
            return 1;
        };
        if del.is_empty() && new.shift.is_none() {
            return 0;
        }
        let Some(old) = old else {
            return -1;
        };
        let Some(shift) = &new.shift else {
            return i8::from(del.iter().any(|gone| gone == old));
        };
        let (name, degrees) = (new.name.clone(), new.target.info.degrees);
        let shifted = match shift {
            Shift::Time(shift) => crate::shift::time(old, shift)
                .map_err(|error| format!("{error} when shifting {name}")),
            Shift::Number(delta) => {
                let number = if crate::number::is_float(old) {
                    old.parse::<f64>().ok()
                } else if degrees {
                    tables::to_degrees(old)
                } else {
                    None
                };
                match number {
                    Some(number) if degrees => Ok(to_dms_signed(number + delta)),
                    Some(number) => Ok(crate::number::perl(number + delta)),
                    None => Err(format!("Can't shift {name} (not a number)")),
                }
            }
        };
        match shifted {
            Ok(shifted) if shifted == old => 0,
            Ok(shifted) => {
                self.shifted[index] = Some(shifted.into_bytes());
                1
            }
            Err(warning) => {
                self.warn(warning);
                0
            }
        }
    }

    /// The element of a new value: its format, its tag with units, and its
    /// stored bytes. `None` when the reference cannot write the value.
    fn encode(
        &mut self,
        index: usize,
        values: Vec<Vec<u8>>,
        big: bool,
    ) -> Option<(u8, Vec<u8>, Vec<u8>)> {
        let new = &self.plan.values[index];
        let info = new.target.info;
        let (format, mut value) = if info.format == "string" {
            let many = values.len() > 1;
            let mut value = values.join(&0u8);
            let kind = utf8_kind(&value);
            let mut format = "string".to_owned();
            if kind > 0 {
                format = "utf8".into();
                let text = String::from_utf8(value.clone()).expect("checked UTF-8");
                let wide: Vec<u8> = if kind > 1 {
                    text.chars()
                        .flat_map(|c| {
                            let unit = u32::from(c);
                            if big {
                                unit.to_be_bytes()
                            } else {
                                unit.to_le_bytes()
                            }
                        })
                        .collect()
                } else {
                    text.encode_utf16()
                        .flat_map(|unit| {
                            if big {
                                unit.to_be_bytes()
                            } else {
                                unit.to_le_bytes()
                            }
                        })
                        .collect()
                };
                if wide.len() < value.len() {
                    value = wide;
                    format = if kind > 1 { "utf32" } else { "utf16" }.into();
                }
            }
            if many {
                format.push_str("_list");
            }
            (format, value)
        } else {
            (info.format.to_owned(), values.into_iter().next()?)
        };
        let code = tables::format_code(&format)?;
        let mut tag = new.target.id.clone().into_bytes();
        if !info.units.is_empty() {
            let text = String::from_utf8_lossy(&value).into_owned();
            let (stripped, units) = split_units(&text)
                .map_or((text.as_str(), info.units[0]), |(value, units)| {
                    (value, units)
                });
            tag.extend(format!("({units})").bytes());
            value = stripped.as_bytes().to_vec();
        }
        if !matches!(format.as_str(), "undef")
            && !format.starts_with("utf")
            && !format.starts_with("string")
        {
            let text = String::from_utf8_lossy(&value).into_owned();
            let Some(bytes) = write_value(&text, &format, info.count, big) else {
                let name = String::from_utf8_lossy(&tag).into_owned();
                self.warn(format!("Error writing {name}"));
                return None;
            };
            value = bytes;
        }
        Some((code, tag, value))
    }

    /// Writes a group after the header the caller put in `out`: the old
    /// group whose contents start at `source.1`, or a new one. Returns where
    /// the old terminator ends and whether anything was written; with
    /// nothing written the caller drops the header, as the reference does.
    /// `extended` groups, which the reference has no directory name for,
    /// end with the size of `out` from `base`.
    fn group(
        &mut self,
        source: Option<(&[u8], usize)>,
        big: bool,
        table: Table,
        place: Place,
        out: &mut Vec<u8>,
    ) -> Result<(usize, bool), Error> {
        let Place {
            packed,
            extended,
            base,
        } = place;
        let start = out.len();
        let mut pending = self.pending(table);
        let mut at = source.map_or(0, |(_, at)| at);
        let (mut name, mut deleted): (Vec<u8>, Vec<u8>) = (Vec::new(), Vec::new());
        'element: loop {
            let previous = std::mem::take(&mut name);
            let element = match source {
                Some((data, _)) => Some(element(data, at, big, MAX_DEPTH).ok_or_else(invalid)?),
                None => None,
            };
            let (tag, format) = element
                .as_ref()
                .map_or((&b""[..], 0), |e| (e.tag, e.format));
            if let Some(element) = &element {
                at = element.value.end;
                if !tag.is_empty() && tag < previous.as_slice() {
                    let shown = String::from_utf8_lossy(tag).into_owned();
                    self.warn(format!("MIE tag '{shown}' out of sequence"));
                }
            }
            name = bare(tag).to_vec();
            // free space goes before anything is placed
            if !tag.is_empty() && format == 0x80 {
                continue;
            }
            let data = source.map_or(&b""[..], |(data, _)| data);
            while let Some(next) = pending.first() {
                if !tag.is_empty() && next.key(self.plan) > name.as_slice() {
                    break;
                }
                let next = pending.remove(0);
                let key = next.key(self.plan).to_vec();
                let exists = key == name;
                match next {
                    Pending::Block(_) if exists => {
                        // the existing block is edited below
                    }
                    Pending::Block(key) => {
                        if let Some(block) = self.block(key, None, packed)? {
                            push(out, 0x00, key, &block, big)?;
                        }
                    }
                    Pending::Group(child, key) => {
                        let element = element.as_ref().filter(|_| exists);
                        if let Some(element) = element {
                            if !is_group(element.format) {
                                let shown = String::from_utf8_lossy(key.as_bytes()).into_owned();
                                self.warn(format!("Tag '{shown}' not expected type"));
                                continue;
                            }
                            if !is_compressed(element.format) {
                                // descended into below
                                break;
                            }
                        }
                        if let Some(element) = element {
                            let contents =
                                decompress(&data[element.value.clone()], &mut self.budget)?;
                            let mut body = Vec::new();
                            let (_, wrote) = self.group(
                                Some((&contents, 0)),
                                big,
                                child,
                                Place {
                                    packed: true,
                                    extended: false,
                                    base: 0,
                                },
                                &mut body,
                            )?;
                            if wrote && body.len() > 4 {
                                if packed {
                                    push(out, group_format(big), key.as_bytes(), &body, big)?;
                                } else {
                                    push_packed(
                                        out,
                                        group_format(big),
                                        key.as_bytes(),
                                        &body,
                                        big,
                                    )?;
                                }
                            }
                            continue 'element;
                        }
                        let mark = out.len();
                        out.extend([b'~', group_format(big), key.len() as u8, 0]);
                        out.extend(key.as_bytes());
                        let place = Place {
                            extended: false,
                            ..place
                        };
                        let (_, wrote) = self.group(None, big, child, place, out)?;
                        if !wrote {
                            out.truncate(mark);
                        }
                    }
                    Pending::Tag(index) => {
                        let new = &self.plan.values[index];
                        let (list, creating) = (new.target.info.list, new.creating);
                        let mut values = Vec::new();
                        if let Some(element) = element.as_ref().filter(|_| exists) {
                            let mut overwrite = if list {
                                -1
                            } else {
                                self.overwrites(index, None)
                            };
                            if overwrite == 0 {
                                break;
                            }
                            let stored = &data[element.value.clone()];
                            if overwrite < 0 {
                                let old = if is_compressed(element.format) {
                                    Cow::Owned(decompress(stored, &mut self.budget)?)
                                } else {
                                    Cow::Borrowed(stored)
                                };
                                let items = tables::raw_value(&old, element.format & 0xfb, big);
                                if list {
                                    for item in items {
                                        if self.overwrites(index, Some(&item)) == 0 {
                                            values.push(item.into_bytes());
                                        }
                                    }
                                } else {
                                    let old = items.join(" ");
                                    overwrite = self.overwrites(index, Some(&old));
                                }
                            }
                            if overwrite == 0 {
                                out.extend(&data[element.start..element.value.end]);
                                continue 'element;
                            }
                            deleted.clone_from(&name);
                            self.plan.values[index].applied.set(true);
                            if values.is_empty() {
                                pending.insert(0, Pending::Tag(index));
                                continue 'element;
                            }
                        } else if !(creating || key == previous && (list || deleted == previous)) {
                            continue;
                        }
                        let new = &self.plan.values[index];
                        match &self.shifted[index] {
                            Some(shifted) => values.push(shifted.clone()),
                            None => values.extend(new.values.iter().cloned()),
                        }
                        if values.is_empty() {
                            continue;
                        }
                        if let Some((code, tag, value)) = self.encode(index, values, big) {
                            push(out, code, &tag, &value, big)?;
                            self.plan.values[index].applied.set(true);
                        }
                        if exists && element.is_some() {
                            continue 'element;
                        }
                    }
                }
            }
            let Some(element) = element.filter(|_| !tag.is_empty()) else {
                // the terminator, written only after something else
                let wrote = out.len() > start;
                if wrote {
                    let size = out.len() + 10 - base;
                    match u32::try_from(size)
                        .ok()
                        .filter(|size| extended && *size <= 0x7fff_ffff)
                    {
                        Some(size) => {
                            out.extend(b"~\0\0\x06");
                            out.extend(if big {
                                size.to_be_bytes()
                            } else {
                                size.to_le_bytes()
                            });
                            out.extend([group_format(big), 4]);
                        }
                        None => out.extend(b"~\0\0\0"),
                    }
                }
                return Ok((at, wrote));
            };
            let value = &data[element.value.clone()];
            if matches!(format, 0x10 | 0x18) {
                let (child, named) = tables::child(table, &name);
                let mark = out.len();
                out.extend([b'~', format, tag.len() as u8, 0]);
                out.extend(tag);
                let place = Place {
                    extended: !named,
                    ..place
                };
                let (_, wrote) = self.group(
                    Some((data, element.value.start)),
                    big_endian(format),
                    child,
                    place,
                    out,
                )?;
                if !wrote {
                    out.truncate(mark);
                }
            } else if table == Table::Meta && BLOCKS.contains(&tag) && !is_group(format) {
                let old = if is_compressed(format) {
                    Cow::Owned(decompress(value, &mut self.budget)?)
                } else {
                    Cow::Borrowed(value)
                };
                let block = self.block(tag, Some(&old), is_compressed(format) || packed)?;
                // blocks other than IPTC that stay the same are copied as they are
                if tag != b"IPTC" && block.as_deref() == Some(&old[..]) {
                    out.extend(&data[element.start..element.value.end]);
                } else if let Some(block) = block {
                    // elements of a compressed group are not compressed again
                    if is_compressed(format) && !packed {
                        push_packed(out, 0x00, tag, &block, big)?;
                    } else {
                        push(out, 0x00, tag, &block, big)?;
                    }
                }
            } else {
                out.extend(&data[element.start..element.value.end]);
            }
        }
    }
}

/// Rewrites the trailer like the reference: every stacked document, its
/// MIE tags and the EXIF, IPTC and XMP of its `Meta` group. Each document
/// ends with its size. `MIE:All` removal drops the trailer.
pub(in crate::formats) fn edit(
    data: &[u8],
    edits: &[&Edit],
    meta: Option<&MetaEdits<'_>>,
    plan: &Plan,
    applied: &mut [bool],
    offset_minutes: Option<i16>,
    warnings: &mut Vec<String>,
) -> Result<Vec<u8>, Error> {
    if plan.deletes() {
        plan.removed.set(true);
        return Ok(Vec::new());
    }
    let mut writer = Writer {
        edits,
        meta,
        plan,
        shifted: vec![None; plan.values.len()],
        applied,
        offset_minutes,
        warnings,
        budget: crate::ReadOptions::default().max_metadata_bytes,
    };
    let mut out = Vec::new();
    let mut at = 0;
    while at < data.len() {
        let format = *data.get(at + 1).ok_or_else(invalid)?;
        if !matches!(format, 0x10 | 0x18) {
            return Err(invalid());
        }
        let big = big_endian(format);
        let header = element(data, at, big, MAX_DEPTH)
            .filter(|header| header.tag == b"0MIE")
            .ok_or_else(invalid)?;
        let base = out.len();
        out.extend([b'~', format, 4, 0xfe]);
        out.extend(b"0MIE\0\0\0\0");
        let place = Place {
            packed: false,
            extended: true,
            base,
        };
        let (end, wrote) = writer.group(
            Some((data, header.value.start)),
            big,
            Table::Main,
            place,
            &mut out,
        )?;
        if !wrote {
            out.truncate(base);
        }
        at = end;
    }
    Ok(out)
}

/// Writes a new document, big-endian as the reference prefers, like its
/// `ProcessMIE` creating a file from nothing. Empty when nothing applies.
pub(in crate::formats) fn create(
    edits: &[&Edit],
    meta: Option<&MetaEdits<'_>>,
    plan: &Plan,
    applied: &mut [bool],
    offset_minutes: Option<i16>,
    warnings: &mut Vec<String>,
) -> Result<Vec<u8>, Error> {
    let mut writer = Writer {
        edits,
        meta,
        plan,
        shifted: vec![None; plan.values.len()],
        applied,
        offset_minutes,
        warnings,
        budget: crate::ReadOptions::default().max_metadata_bytes,
    };
    let format = group_format(true);
    let mut out = vec![b'~', format, 4, 0xfe];
    out.extend(b"0MIE\0\0\0\0");
    let place = Place {
        packed: false,
        extended: true,
        base: 0,
    };
    let (_, wrote) = writer.group(None, true, Table::Main, place, &mut out)?;
    if !wrote {
        out.clear();
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Group, TagSelector};

    fn keywords(value: &str) -> Edit {
        Edit::Set(
            TagSelector::qualified(Group::Iptc, "Keywords"),
            value.into(),
        )
    }

    fn edited(data: &[u8], edit: &Edit) -> Vec<u8> {
        let mut applied = [false];
        let out = edit_with(data, edit, &mut applied);
        assert!(applied[0]);
        out
    }

    /// The IPTC block of a trailer's `Meta` group.
    fn read_iptc(data: &[u8], budget: &mut u64) -> Option<Vec<u8>> {
        let (_, elements, _) = main(data)?;
        let meta = elements
            .iter()
            .find(|element| element.tag == b"Meta" && is_group(element.format))?;
        let contents = &data[meta.value.clone()];
        let (contents, start) = if is_compressed(meta.format) {
            (Cow::Owned(decompress(contents, budget).ok()?), 0)
        } else {
            (Cow::Borrowed(data), meta.value.start)
        };
        let (elements, ..) = group(&contents, start, big_endian(meta.format), MAX_DEPTH)?;
        let iptc = elements
            .iter()
            .find(|element| element.tag == b"IPTC" && !is_group(element.format))?;
        let value = &contents[iptc.value.clone()];
        if is_compressed(iptc.format) {
            decompress(value, budget).ok()
        } else {
            Some(value.to_vec())
        }
    }

    fn edit_with(data: &[u8], edit: &Edit, applied: &mut [bool]) -> Vec<u8> {
        super::edit(
            data,
            &[edit],
            None,
            &Plan::default(),
            applied,
            None,
            &mut Vec::new(),
        )
        .unwrap()
    }

    #[test]
    fn gains_iptc_like_the_reference() {
        // the MIE trailer of the reference's ExifTool.jpg, before and after
        // -IPTC:Keywords="grown and longer"
        let head = b"~\x10\x04\xfe0MIE\0\0\0\0~\x10\x04\0Meta~\x10\x08\0Document\
            ~\x28\x09\x13Copyright\xc2\xa9 2006 Phil Harvey~\0\0\0";
        let tail = |size: u8| {
            [
                b"~\0\0\0~\0\x04\0zmie~\0\0\x06\0\0\0".as_slice(),
                &[size, 0x10, 4],
            ]
            .concat()
        };
        let before = [head.as_slice(), &tail(0x5a)].concat();
        let iptc = b"~\0\x04\x1cIPTC\x1c\x02\x19\0\x10grown and longer\x1c\x02\0\0\x02\0\x04";
        let after = [head.as_slice(), iptc, &tail(0x7e)].concat();

        let edited = edited(&before, &keywords("grown and longer"));
        assert_eq!(edited, after);
        assert_eq!(read_iptc(&edited, &mut 1024).as_deref(), Some(&iptc[8..]));

        let remove = Edit::Remove(TagSelector::qualified(Group::Iptc, "Keywords"));
        assert_eq!(edit_with(&edited, &remove, &mut [false]), before);
    }

    /// Trailers the reference rewrote for `-IPTC:Keywords=grown`: one
    /// without a `Meta` group, one with a sized `Meta` group and free space,
    /// a compressed `Meta` group and a compressed IPTC element.
    #[test]
    fn rewrites_like_the_reference() {
        let cases: [(&[u8], &[u8]); 4] = [
            (
                include_bytes!("../../../tests/data/mie/no-meta.bin"),
                include_bytes!("../../../tests/data/mie/no-meta-edited.bin"),
            ),
            (
                include_bytes!("../../../tests/data/mie/sized-meta.bin"),
                include_bytes!("../../../tests/data/mie/sized-meta-edited.bin"),
            ),
            (
                include_bytes!("../../../tests/data/mie/compressed-meta.bin"),
                include_bytes!("../../../tests/data/mie/compressed-meta-edited.bin"),
            ),
            (
                include_bytes!("../../../tests/data/mie/compressed-iptc.bin"),
                include_bytes!("../../../tests/data/mie/compressed-iptc-edited.bin"),
            ),
        ];
        for (before, after) in cases {
            assert_eq!(edited(before, &keywords("grown")), after);
        }
        // both compressed inputs are read too
        for (before, _) in &cases[2..] {
            let block = read_iptc(before, &mut 1024).unwrap();
            assert!(block.starts_with(b"\x1c\x02\x19"));
        }
    }

    #[test]
    fn compresses_iptc_that_was_compressed() {
        let before = include_bytes!("../../../tests/data/mie/compressed-iptc.bin");
        let long = "grown ".repeat(10);
        let after = edited(before, &keywords(&long));
        let iptc = read_iptc(&after, &mut 1024).unwrap();
        assert!(
            iptc.windows(long.len())
                .any(|bytes| bytes == long.as_bytes())
        );
        // stored compressed: the 60-byte keyword is not in the trailer as is
        assert!(
            !after
                .windows(long.len())
                .any(|bytes| bytes == long.as_bytes())
        );
    }
}
