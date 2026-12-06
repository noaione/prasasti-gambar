//! Rewrites an IIM block the way the reference's IPTC writer does: replaced
//! datasets keep the position of their first occurrence, new ones go to the
//! end of their record in dataset order, and records that become non-empty
//! get their mandatory version dataset.

use std::collections::{BTreeMap, HashMap};

use jiff::{
    Timestamp,
    civil::{Date, Time},
    tz::{AmbiguousOffset, TimeZone},
};

use super::catalog::{Dataset, Format, by_name, dataset, inverse_print, is_date, is_time};
use super::charset::{Charset, DESIGNATION, written_designation};
use super::shift::CalendarShift;
use super::{fields, warn};
use crate::{Edit, Error, Group, TagSelector, Value};

/// Whether the selector names an IPTC dataset this writer can store.
pub(crate) fn writes(selector: &TagSelector) -> bool {
    selector.group.is_none_or(|group| group == Group::Iptc) && by_name(&selector.name).is_some()
}

const EXISTED: u8 = 1;
const DELETED: u8 = 2;
const CREATED: u8 = 4;

fn mandatory(record: u8) -> bool {
    matches!(record, 1..=3)
}

fn is_mandatory((record, id): (u8, u8)) -> bool {
    mandatory(record) && id == 0
}

fn invalid(tag: &TagSelector, reason: &'static str) -> Error {
    Error::InvalidValue {
        tag: tag.clone(),
        reason,
    }
}

fn text(value: &Value) -> Option<String> {
    match value {
        Value::Text(text) => Some(text.clone()),
        Value::Unsigned(_) | Value::Signed(_) => Some(value.to_string()),
        _ => None,
    }
}

fn shift_number(text: &str) -> Option<f64> {
    let text = text.strip_suffix('\n').unwrap_or(text);
    let value: f64 = if text.contains(',') && !text.contains('.') {
        text.replace(',', ".").parse().ok()?
    } else {
        text.parse().ok()?
    };
    value.is_finite().then_some(value)
}

/// `YYYY:MM:DD` (or any date with up to one separator between parts) to digits.
fn date(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    (0..bytes.len()).find_map(|start| {
        let mut digits = String::new();
        let mut pos = start;
        for (part, width) in [4, 2, 2].into_iter().enumerate() {
            if part > 0 && matches!(bytes.get(pos), Some(b'-' | b':' | b'/' | b'.')) {
                pos += 1;
            }
            let chunk = bytes.get(pos..pos + width)?;
            if !chunk.iter().all(u8::is_ascii_digit) {
                return None;
            }
            digits.push_str(std::str::from_utf8(chunk).ok()?);
            pos += width;
        }
        Some(digits)
    })
}

/// `HH:MM:SS[+HH:MM]` to `HHMMSS+HHMM`.
fn time(text: &str, offset_minutes: Option<i16>) -> Option<String> {
    let text = text.trim();
    let (date, text) = match text.rsplit_once(char::is_whitespace) {
        Some((date, time)) => {
            let date = date.trim_end();
            if date.len() != 10 || date.as_bytes()[4] != b':' || date.as_bytes()[7] != b':' {
                return None;
            }
            (Some(date.replace(':', "-").parse::<Date>().ok()?), time)
        }
        None => (None, text),
    };
    let digits_end = text
        .find(|c: char| !(c.is_ascii_digit() || c == ':'))
        .unwrap_or(text.len());
    let (clock, zone) = text.split_at(digits_end);
    let parts: Vec<&str> = clock.split(':').collect();
    let clock = match parts.as_slice() {
        [h, m, s] if (1..=2).contains(&h.len()) && m.len() == 2 && s.len() == 2 => {
            format!("{h:0>2}{m}{s}")
        }
        [all] if all.len() == 6 => (*all).to_owned(),
        _ => return None,
    };
    let zone = if zone.eq_ignore_ascii_case("z") {
        "+0000".to_owned()
    } else if let Some(sign @ ('+' | '-')) = zone.chars().next() {
        let rest: String = zone[1..].chars().filter(|c| *c != ':').collect();
        if rest.len() != 4 || !rest.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        format!("{sign}{rest}")
    } else if zone.is_empty() {
        let minutes = if let Some(fixed) = offset_minutes {
            i32::from(fixed)
        } else {
            let zone = TimeZone::system();
            let offset = if let Some(date) = date {
                let time = Time::new(
                    clock.get(0..2)?.parse().ok()?,
                    clock.get(2..4)?.parse().ok()?,
                    clock.get(4..6)?.parse().ok()?,
                    0,
                )
                .ok()?;
                match zone.to_ambiguous_timestamp(date.to_datetime(time)).offset() {
                    AmbiguousOffset::Unambiguous { offset } => offset,
                    AmbiguousOffset::Gap { before, .. } | AmbiguousOffset::Fold { before, .. } => {
                        before
                    }
                }
            } else {
                // The date is stored separately, so the reference uses today's offset.
                zone.to_offset(Timestamp::now())
            };
            offset.seconds() / 60
        };
        if !(-1439..=1439).contains(&minutes) {
            return None;
        }
        let sign = if minutes < 0 { '-' } else { '+' };
        let absolute = minutes.abs();
        format!("{sign}{:02}{:02}", absolute / 60, absolute % 60)
    } else {
        return None;
    };
    Some(clock + &zone)
}

fn truncate(mut text: String, max: usize) -> String {
    if text.len() > max {
        let mut end = max;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    text
}

fn encode(
    tag: &TagSelector,
    entry: &Dataset,
    value: &Value,
    offset_minutes: Option<i16>,
    warnings: &mut Vec<String>,
) -> Result<Vec<u8>, Error> {
    let &(record, id, name, format, _, min, max) = entry;
    let converted = match value {
        Value::Text(value) => inverse_print(record, id, value).map(Value::Text),
        _ => None,
    };
    let value = converted.as_ref().unwrap_or(value);
    match format {
        Format::Int => {
            let number = value
                .as_u64()
                .or_else(|| text(value)?.parse().ok())
                .ok_or_else(|| invalid(tag, "not an integer"))?;
            let number =
                u16::try_from(number).map_err(|_| invalid(tag, "value too large for 2 bytes"))?;
            Ok(number.to_be_bytes().to_vec())
        }
        Format::Digits => {
            let mut digits = text(value).ok_or_else(|| invalid(tag, "expected text"))?;
            if is_date(record, id) {
                digits =
                    date(&digits).ok_or_else(|| invalid(tag, "invalid date, use YYYY:MM:DD"))?;
            }
            if !digits.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(invalid(tag, "non-numeric characters in value"));
            }
            if digits.is_empty() && min > 0 {
                return Err(invalid(tag, "string too short"));
            }
            if digits.len() > max {
                warn(
                    warnings,
                    &format!("[Minor] IPTC:{name} exceeds length limit (truncated)"),
                );
            }
            Ok(truncate(format!("{digits:0>min$}"), max).into_bytes())
        }
        Format::Text => {
            let mut text = text(value).ok_or_else(|| invalid(tag, "expected text"))?;
            if is_time(record, id) {
                text = time(&text, offset_minutes)
                    .ok_or_else(|| invalid(tag, "invalid time, use HH:MM:SS[+/-HH:MM]"))?;
            }
            if (record, id) == DESIGNATION {
                text = written_designation(&text);
            }
            Ok(text.into_bytes())
        }
        Format::Binary => match value {
            Value::Bytes(bytes) if bytes.len() <= max => Ok(bytes.clone()),
            Value::Bytes(_) => Err(invalid(tag, "value exceeds the dataset length limit")),
            _ => Err(invalid(tag, "expected binary data")),
        },
    }
}

fn header(record: u8, id: u8, size: usize) -> Vec<u8> {
    let mut out = vec![0x1c, record, id];
    if let Ok(short) = u16::try_from(size).map(|size| size & 0x7fff)
        && usize::from(short) == size
    {
        out.extend(short.to_be_bytes());
    } else {
        out.extend(0x8004u16.to_be_bytes());
        out.extend(u32::try_from(size).unwrap_or(u32::MAX).to_be_bytes());
    }
    out
}

struct Writer<'a> {
    out: Vec<u8>,
    found: HashMap<(u8, u8), u8>,
    last_record: Option<u8>,
    last_record_pos: usize,
    all_mandatory: u32,
    charset: Charset,
    warnings: &'a mut Vec<String>,
}

impl Writer<'_> {
    fn flags(&mut self, key: (u8, u8)) -> &mut u8 {
        self.found.entry(key).or_default()
    }

    fn write(&mut self, key: (u8, u8), values: &[Vec<u8>]) {
        if values.is_empty() {
            return;
        }
        *self.flags(key) |= CREATED;
        if self.all_mandatory > 0 && !is_mandatory(key) {
            self.all_mandatory = 0;
        }
        let &(_, _, _, format, _, min, max) = dataset(key.0, key.1).expect("known dataset");
        for value in values {
            let bytes = if format == Format::Text {
                let text = std::str::from_utf8(value).expect("IPTC edit text");
                let mut bytes = if (2..7).contains(&key.0) {
                    self.charset.encode(text, self.warnings)
                } else {
                    value.clone()
                };
                let min = min.max(bytes.len()).min(max);
                if bytes.len() > max {
                    let is_utf8 = !(2..7).contains(&key.0) || !self.charset.is_latin();
                    bytes.truncate(max);
                    if is_utf8 && let Err(error) = std::str::from_utf8(&bytes) {
                        bytes[error.valid_up_to()..].fill(b'.');
                    }
                } else {
                    bytes.resize(min, b' ');
                }
                if key == DESIGNATION {
                    self.charset = Charset::from_designation(&bytes);
                }
                std::borrow::Cow::Owned(bytes)
            } else {
                std::borrow::Cow::Borrowed(value.as_slice())
            };
            self.out.extend(header(key.0, key.1, bytes.len()));
            self.out.extend_from_slice(&bytes);
        }
    }

    /// Mirrors the reference's queued-tag rule for a dataset it has not
    /// written yet at the end of its record.
    fn queued(&mut self, key: (u8, u8), change: &Change) {
        if change.shift.is_some() {
            return;
        }
        let found = self.found.get(&key).copied().unwrap_or(0);
        let set = if found & DELETED != 0 {
            found & CREATED == 0
        } else if change.list {
            true
        } else {
            found == 0 && !change.no_create
        };
        if set {
            self.write(key, &change.values);
        }
    }

    fn shifted(
        &mut self,
        key: (u8, u8),
        data: &[u8],
        shift: &Shift,
        offset: Option<i16>,
    ) -> Option<Vec<u8>> {
        let Shift::Number(delta) = shift else {
            let &(_, _, name, ..) = dataset(key.0, key.1).expect("known dataset");
            let raw = std::str::from_utf8(super::trim_nul(data)).ok();
            let changed = raw.and_then(|raw| match shift {
                Shift::Date(value) => value.date(raw),
                Shift::Time(value) => value.time(raw),
                Shift::Number(_) => unreachable!(),
            });
            let Some(changed) = changed else {
                let message = if matches!(shift, Shift::Date(_))
                    && raw.is_some_and(|raw| raw.starts_with("0000"))
                {
                    "Can't shift from year 0000"
                } else {
                    "Invalid time string"
                };
                warn(self.warnings, &format!("{message} when shifting {name}"));
                return None;
            };
            if raw == Some(changed.as_str()) {
                return None;
            }
            return if matches!(shift, Shift::Time(_)) && changed.len() == 6 {
                time(&changed, offset).map(String::into_bytes)
            } else {
                Some(changed.into_bytes())
            };
        };
        let &(_, _, name, format, _, min, max) = dataset(key.0, key.1).expect("known dataset");
        let number = match format {
            Format::Int if data.len() <= 8 => Some(
                data.iter()
                    .fold(0u64, |value, &byte| (value << 8) | u64::from(byte))
                    as f64,
            ),
            _ => std::str::from_utf8(super::trim_nul(data))
                .ok()
                .and_then(shift_number),
        };
        let Some(number) = number else {
            warn(self.warnings, &format!("Can't shift {name} (not a number)"));
            return None;
        };
        let shifted = crate::number::perl(number + delta);
        let checked = match format {
            Format::Int
                if shifted
                    .parse::<f64>()
                    .is_ok_and(|value| value.fract() != 0.0) =>
            {
                Err("Not an integer")
            }
            Format::Int => shifted
                .parse::<u16>()
                .map(|value| value.to_be_bytes().to_vec())
                .map_err(|_| "Value too large for 2-byte format"),
            Format::Digits if !shifted.bytes().all(|byte| byte.is_ascii_digit()) => {
                Err("Non-numeric characters in value")
            }
            Format::Digits => Ok(truncate(format!("{shifted:0>min$}"), max).into_bytes()),
            Format::Text => Ok(shifted.into_bytes()),
            Format::Binary if !(min..=max).contains(&shifted.len()) => {
                Err("Shifted value exceeds the dataset length limit")
            }
            Format::Binary => Ok(shifted.into_bytes()),
        };
        let original = if format == Format::Text {
            super::trim_nul(data)
        } else {
            data
        };
        match checked {
            Ok(bytes) => (bytes != original).then_some(bytes),
            Err(message) => {
                warn(self.warnings, &format!("{message} for {name}"));
                None
            }
        }
    }

    /// Whether an existing item goes: every item unless only some values
    /// are removed, compared as the reference compares the read value.
    fn removes(&mut self, key: (u8, u8), data: &[u8], change: &Change) -> bool {
        let Some(only) = &change.only else {
            return true;
        };
        if only.is_empty() {
            return false;
        }
        let &(_, _, _, format, ..) = dataset(key.0, key.1).expect("known dataset");
        let read = match format {
            // string values lose the NUL padding some writers add
            Format::Text if (2..7).contains(&key.0) => {
                let mut charset = self.charset;
                charset
                    .decode(super::trim_nul(data), &mut Vec::new())
                    .into_bytes()
            }
            Format::Text | Format::Digits => super::trim_nul(data).to_vec(),
            _ => data.to_vec(),
        };
        only.contains(&read)
    }

    fn finish_record(&mut self) {
        let Some(record) = self.last_record else {
            return;
        };
        if self.out.len() <= self.last_record_pos {
            return;
        }
        let in_record = || {
            self.found
                .iter()
                .filter(move |((rec, _), _)| *rec == record)
        };
        if self.all_mandatory > 1 {
            // only mandatory datasets remain after a deletion: drop the record
            // unless a mandatory dataset was written explicitly
            let created = in_record().any(|(_, code)| code & CREATED != 0);
            let kept = in_record().any(|(_, code)| code & (EXISTED | DELETED) == EXISTED);
            if !created && kept {
                self.out.truncate(self.last_record_pos);
            }
        } else if mandatory(record) && !self.found.contains_key(&(record, 0)) {
            self.out.extend([0x1c, record, 0, 0, 2, 0, 4]);
        }
    }

    fn start_record(&mut self, record: u8) {
        self.last_record = Some(record);
        self.last_record_pos = self.out.len();
        self.all_mandatory = 1;
    }
}

enum Shift {
    Number(f64),
    Date(CalendarShift),
    Time(CalendarShift),
}

/// The reference's new-value state of one dataset.
#[derive(Default)]
struct Change {
    /// values to write
    values: Vec<Vec<u8>>,
    /// `None` replaces every existing item; otherwise only the items equal
    /// to one of these go (empty after an add, which keeps them all)
    only: Option<Vec<Vec<u8>>>,
    /// a single-value dataset with items to remove is not created
    no_create: bool,
    list: bool,
    shift: Option<Shift>,
    /// the edits of this dataset, for their outcomes
    edits: Vec<usize>,
}

/// Applies IPTC edits. Returns the new block when anything changed, and the
/// applied flag of each edit.
pub(crate) fn apply(
    existing: Option<&[u8]>,
    edits: &[&Edit],
    offset_minutes: Option<i16>,
    warnings: &mut Vec<String>,
) -> Result<(Option<Vec<u8>>, Vec<bool>), Error> {
    let block = existing.unwrap_or_default();
    let (datasets, warning) = fields(block);
    if warning.is_some() {
        return Err(Error::UnsafeRewrite("unrecognized data in IPTC"));
    }

    // like the reference's new-value hash: a later set replaces earlier
    // values unless items were added or removed, which keeps them
    let mut changes: BTreeMap<(u8, u8), Change> = BTreeMap::new();
    let mut now = None;
    for (index, edit) in edits.iter().enumerate() {
        let (selector, value) = match edit {
            Edit::Set(selector, value)
            | Edit::AddItems(selector, value)
            | Edit::RemoveItems(selector, value) => (selector, Some(value)),
            Edit::Remove(selector) => (selector, None),
            Edit::ClearExif | Edit::ClearAll | Edit::ClearExcept(_) => {
                unreachable!("routed to EXIF")
            }
        };
        let entry =
            by_name(&selector.name).ok_or_else(|| Error::UnsupportedTag(selector.clone()))?;
        let &(record, id, _, _, list, ..) = entry;
        let calendar = is_date(record, id) || is_time(record, id);
        let subtract = matches!(edit, Edit::RemoveItems(..));
        if !list && (matches!(edit, Edit::AddItems(..)) || (subtract && calendar)) {
            let amount = match value {
                Some(
                    amount @ (Value::Text(_)
                    | Value::Unsigned(_)
                    | Value::Signed(_)
                    | Value::Float(_)),
                ) => amount.to_string(),
                _ => return Err(invalid(selector, "expected one shift value")),
            };
            let shift = if calendar {
                let date_only = is_date(record, id);
                let parsed = CalendarShift::parse(&amount, date_only, subtract)
                    .ok_or_else(|| invalid(selector, "expected a date or time shift"))?;
                if date_only {
                    Shift::Date(parsed)
                } else {
                    Shift::Time(parsed)
                }
            } else {
                Shift::Number(
                    shift_number(&amount)
                        .ok_or_else(|| invalid(selector, "expected a numeric shift"))?,
                )
            };
            let change = changes.entry((record, id)).or_default();
            change.shift = Some(shift);
            change.edits.push(index);
            continue;
        }
        let current = match value {
            Some(Value::Text(text))
                if text.eq_ignore_ascii_case("now")
                    && (is_date(record, id) || is_time(record, id)) =>
            {
                let now = now.get_or_insert_with(jiff::ZonedDateTime::now);
                let format = if is_date(record, id) {
                    "%Y:%m:%d"
                } else {
                    "%H:%M:%S%:z"
                };
                Some(Value::Text(now.strftime(format).to_string()))
            }
            _ => None,
        };
        let values: Vec<Vec<u8>> = match current.as_ref().or(value) {
            None => Vec::new(),
            Some(Value::List(items)) if list => items
                .iter()
                .map(|item| encode(selector, entry, item, offset_minutes, warnings))
                .collect::<Result<_, _>>()?,
            Some(Value::List(_)) => return Err(invalid(selector, "the dataset takes one value")),
            Some(value) => vec![encode(selector, entry, value, offset_minutes, warnings)?],
        };
        let change = changes.entry((record, id)).or_default();
        change.list = list;
        change.edits.push(index);
        match edit {
            Edit::Remove(_) => {
                let edits = std::mem::take(&mut change.edits);
                *change = Change {
                    list,
                    edits,
                    ..Change::default()
                };
            }
            Edit::Set(..) if change.only.is_none() => change.values = values,
            Edit::Set(..) => change.values.extend(values),
            Edit::AddItems(..) => {
                change.only.get_or_insert_default();
                change.values.extend(values);
            }
            Edit::RemoveItems(..) => {
                change.only.get_or_insert_default().extend(values);
                change.no_create |= !list;
            }
            Edit::ClearExif | Edit::ClearAll | Edit::ClearExcept(_) => {
                unreachable!("routed to EXIF")
            }
        }
    }
    let mut queue: Vec<(u8, u8)> = changes.keys().copied().collect();
    let mut writer = Writer {
        out: Vec::with_capacity(block.len()),
        found: HashMap::new(),
        last_record: None,
        last_record_pos: 0,
        all_mandatory: 0,
        charset: Charset::default(),
        warnings,
    };
    for item in datasets.iter().map(Some).chain([None]) {
        let record = item.map(|item| item.record);
        if record.is_none() || record != writer.last_record {
            // flush queued datasets of records that end here
            loop {
                let next = queue.first().map(|key| key.0);
                if next.is_none() || next != writer.last_record {
                    writer.finish_record();
                    let Some(next) = next else { break };
                    writer.start_record(next);
                }
                let next = queue[0];
                if record.is_some_and(|record| record <= next.0) {
                    break;
                }
                queue.remove(0);
                writer.queued(next, &changes[&next]);
            }
            let Some(record) = record else { break };
            writer.start_record(record);
        }
        let item = item.expect("the sentinel ends the loop");
        let key = (item.record, item.id);
        let flags = writer.flags(key);
        if *flags == 0 {
            *flags = EXISTED;
        }
        if let Some(change) = changes.get(&key) {
            let shifted = change
                .shift
                .as_ref()
                .and_then(|shift| writer.shifted(key, item.data, shift, offset_minutes));
            let values = match (&shifted, &change.shift) {
                (Some(value), _) => Some(std::slice::from_ref(value)),
                (None, None) if writer.removes(key, item.data, change) => Some(&change.values[..]),
                _ => None,
            };
            if let Some(values) = values {
                *writer.flags(key) |= DELETED;
                if writer.all_mandatory > 0 {
                    writer.all_mandatory += 1;
                }
                // a replaced dataset is written where its first occurrence was
                if writer.found[&key] & CREATED == 0
                    && queue.first().is_some_and(|next| next.0 == key.0)
                {
                    writer.write(key, values);
                }
                continue;
            }
        }
        if writer.all_mandatory > 0 && !is_mandatory(key) {
            writer.all_mandatory = 0;
        }
        if key == DESIGNATION {
            writer.charset = Charset::from_designation(super::trim_nul(item.data));
        }
        writer.out.extend(item.raw);
    }
    // an edit applied when its dataset lost or gained an item
    let mut applied = vec![false; edits.len()];
    for (key, change) in &changes {
        let flags = writer.found.get(key).copied().unwrap_or(0);
        for index in &change.edits {
            applied[*index] = flags & (DELETED | CREATED) != 0;
        }
    }
    if !applied.contains(&true) {
        return Ok((None, applied));
    }
    Ok((Some(writer.out), applied))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(name: &str) -> TagSelector {
        TagSelector::named(name)
    }

    fn names(block: &[u8]) -> Vec<(u8, Vec<u8>)> {
        fields(block)
            .0
            .iter()
            .map(|item| (item.id, item.data.to_vec()))
            .collect()
    }

    #[test]
    fn creates_record_with_mandatory_version_last() {
        let keywords = set("Keywords");
        let value = Value::from("new");
        let (block, applied) = apply(
            None,
            &[&Edit::set(keywords.clone(), value.clone())],
            None,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(applied, [true]);
        assert_eq!(
            names(&block.unwrap()),
            [(25, b"new".to_vec()), (0, vec![0, 4])]
        );
    }

    #[test]
    fn replaces_lists_in_place_and_appends_new_datasets() {
        let mut block = Vec::new();
        for (id, data) in [
            (0u8, &b"\0\x02"[..]),
            (25, b"a"),
            (90, b"x"),
            (25, b"b"),
            (116, b"c"),
        ] {
            block.extend(header(2, id, data.len()));
            block.extend(data);
        }
        let keywords = set("Keywords");
        let contact = set("Contact");
        let list = Value::List(vec!["one".into(), "two".into()]);
        let me = Value::from("me");
        let (out, _) = apply(
            Some(&block),
            &[
                &Edit::set(keywords.clone(), list.clone()),
                &Edit::set(contact.clone(), me.clone()),
            ],
            None,
            &mut Vec::new(),
        )
        .unwrap();
        let ids: Vec<_> = names(&out.unwrap())
            .into_iter()
            .map(|(id, data)| (id, String::from_utf8(data).unwrap()))
            .collect();
        assert_eq!(
            ids,
            [
                (0, "\0\x02".into()),
                (25, "one".into()),
                (25, "two".into()),
                (90, "x".into()),
                (116, "c".into()),
                (118, "me".into()),
            ]
        );
    }

    #[test]
    fn removing_the_last_dataset_drops_the_record() {
        let mut block = header(2, 0, 2);
        block.extend([0, 2]);
        block.extend(header(2, 5, 1));
        block.push(b'x');
        let name = set("ObjectName");
        let (out, applied) = apply(
            Some(&block),
            &[&Edit::remove(name.clone())],
            None,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(applied, [true]);
        assert!(out.unwrap().is_empty());
        let absent = set("City");
        let (out, applied) = apply(
            Some(&block),
            &[&Edit::remove(absent.clone())],
            None,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!((out, applied), (None, vec![false]));
    }

    #[test]
    fn resolves_now_for_iptc_dates_and_times() {
        let date = set("DateCreated");
        let time = set("TimeCreated");
        let now = Value::from("now");
        let before = Timestamp::now().as_second();
        let (block, _) = apply(
            None,
            &[
                &Edit::set(date.clone(), now.clone()),
                &Edit::set(time.clone(), now.clone()),
            ],
            None,
            &mut Vec::new(),
        )
        .unwrap();
        let after = Timestamp::now().as_second();
        let fields = names(&block.unwrap());
        let text = [&fields[0].1[..], &fields[1].1[..]].concat();
        let stored = jiff::fmt::strtime::parse("%Y%m%d%H%M%S%z", text)
            .unwrap()
            .to_timestamp()
            .unwrap()
            .as_second();
        assert!((before..=after).contains(&stored));
    }

    #[test]
    fn converts_dates_times_and_lengths() {
        assert_eq!(date("2004:02:26").as_deref(), Some("20040226"));
        assert_eq!(
            time("10:30:55-05:00", Some(420)).as_deref(),
            Some("103055-0500")
        );
        assert_eq!(time("10:30:55", Some(345)).as_deref(), Some("103055+0545"));
        let urgency = by_name("Urgency").unwrap();
        assert_eq!(
            encode(
                &set("Urgency"),
                urgency,
                &Value::Unsigned(5),
                None,
                &mut Vec::new()
            )
            .unwrap(),
            b"5"
        );
        let category = set("Category");
        let (block, _) = apply(
            None,
            &[&Edit::set(category.clone(), Value::from("abcd"))],
            None,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(names(&block.unwrap())[0], (15, b"abc".to_vec()));
    }

    /// Keywords `a` (Latin-1 `café` when `latin`) and `b`, then City `old`.
    fn keywords_and_city(latin: bool) -> Vec<u8> {
        let mut block = Vec::new();
        for (id, data) in [
            (0u8, &b"\0\x04"[..]),
            (25, if latin { b"caf\xe9" } else { b"a" }),
            (25, b"b"),
            (90, b"old"),
        ] {
            block.extend(header(2, id, data.len()));
            block.extend(data);
        }
        block
    }

    fn run(block: &[u8], edits: &[Edit]) -> (Vec<(u8, Vec<u8>)>, Vec<bool>) {
        let edits: Vec<&Edit> = edits.iter().collect();
        let (out, applied) = apply(Some(block), &edits, None, &mut Vec::new()).unwrap();
        (names(&out.unwrap_or_else(|| block.to_vec())), applied)
    }

    #[test]
    fn adds_and_removes_list_items_as_the_reference() {
        let (keywords, city) = (set("Keywords"), set("City"));
        let add = |value: &str| Edit::add_items(keywords.clone(), value);
        let drop = |value: &str| Edit::remove_items(keywords.clone(), value);
        let ids = |out: Vec<(u8, Vec<u8>)>| -> Vec<(u8, String)> {
            out.into_iter()
                .skip(1)
                .map(|(id, data)| (id, String::from_utf8_lossy(&data).into_owned()))
                .collect()
        };
        let block = keywords_and_city(false);
        let k = |text: &str| (25, text.to_owned());
        let c = |text: &str| (90, text.to_owned());
        // each result below is what ExifTool 13.55 writes for the same arguments;
        // added items go to the end of the record
        let (out, applied) = run(&block, &[add("a")]);
        assert_eq!(
            (ids(out), applied),
            (vec![k("a"), k("b"), c("old"), k("a")], vec![true])
        );
        let (out, _) = run(&block, &[drop("a"), Edit::set(keywords.clone(), "new")]);
        assert_eq!(ids(out), [k("new"), k("b"), c("old")]);
        let (out, _) = run(&block, &[drop("z"), Edit::set(keywords.clone(), "new")]);
        assert_eq!(ids(out), [k("a"), k("b"), c("old"), k("new")]);
        let (out, _) = run(&block, &[add("y"), Edit::set(keywords.clone(), "x")]);
        assert_eq!(ids(out), [k("a"), k("b"), c("old"), k("y"), k("x")]);
        let (out, _) = run(&block, &[Edit::remove(keywords.clone()), add("y")]);
        assert_eq!(ids(out), [k("a"), k("b"), c("old"), k("y")]);
        // no match, matching is case-sensitive: nothing to write
        let (_, applied) = run(&block, &[drop("A")]);
        assert_eq!(applied, [false]);
        // a single value goes only when it matches, and is then not created
        let (out, _) = run(&block, &[Edit::remove_items(city.clone(), "old")]);
        assert_eq!(ids(out), [k("a"), k("b")]);
        let other = [
            Edit::remove_items(city.clone(), "other"),
            Edit::set(city.clone(), "new"),
        ];
        assert_eq!(run(&block, &other).1, [false, false]);
        // Latin-1 items compare by their text
        let (out, _) = run(&keywords_and_city(true), &[drop("caf\u{e9}")]);
        assert_eq!(ids(out), [k("b"), c("old")]);
    }

    #[test]
    fn refuses_invalid_shift_operands() {
        let block = keywords_and_city(false);
        let edits = [
            Edit::add_items(set("City"), "x"),
            Edit::remove_items(set("DateCreated"), "yesterday"),
        ];
        for edit in &edits {
            let result = apply(Some(&block), &[edit], None, &mut Vec::new());
            assert!(
                matches!(result, Err(Error::InvalidValue { .. })),
                "{edit:?}"
            );
        }
    }

    #[test]
    fn shifts_existing_single_value_datasets() {
        let mut block = Vec::new();
        for (id, data) in [
            (10, &b"5"[..]),
            (55, &b"20240131"[..]),
            (60, &b"000100+0530"[..]),
            (0, &b"\0\x04"[..]),
        ] {
            block.extend(header(2, id, data.len()));
            block.extend(data);
        }
        let (out, applied) = run(
            &block,
            &[
                Edit::add_items(set("Urgency"), -2),
                Edit::add_items(set("DateCreated"), "0.5:0"),
                Edit::remove_items(set("TimeCreated"), "0:0:.5+1:45"),
                Edit::remove_items(set("ReleaseTime"), "1"),
            ],
        );
        assert_eq!(applied, [true, true, true, false]);
        assert_eq!(out[0], (10, b"3".to_vec()));
        assert_eq!(out[1], (55, b"20240214".to_vec()));
        assert_eq!(out[2], (60, b"000059+0345".to_vec()));
    }
}
