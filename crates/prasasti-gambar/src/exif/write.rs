use std::sync::LazyLock;

use regex::Regex;

use crate::jpeg::Density;
use crate::{
    ByteOrder, Edit, EditOutcome, Error, Group, TagSelector, Value, WriteOptions, WriteReport,
};

use super::field::{Entry, Kind};
use super::{Directory, Exif, catalog};

type EditResult = (Option<Vec<u8>>, WriteReport);

pub(crate) fn apply(
    existing: Option<&[u8]>,
    edits: &[Edit],
    options: &WriteOptions,
    density: Option<Density>,
) -> Result<EditResult, Error> {
    // larger EXIF is written over several segments, as the reference does
    apply_block(existing, edits, options, density, true, false)
}

pub(crate) fn apply_embedded(
    existing: Option<&[u8]>,
    edits: &[Edit],
    options: &WriteOptions,
    webp: bool,
) -> Result<EditResult, Error> {
    apply_block(existing, edits, options, None, false, webp)
}

/// Writes an embedded EXIF block again without edits, as the reference
/// does to a PSD's EXIF whenever its IPTC or XMP changes.
pub(crate) fn reserialize(existing: &[u8]) -> Result<Vec<u8>, Error> {
    let tiff = Exif::parse(existing, Group::Ifd0)?;
    let mut layout = Layout::segment(tiff.order);
    serialize(tiff, &mut layout)
}

fn apply_block(
    existing: Option<&[u8]>,
    edits: &[Edit],
    options: &WriteOptions,
    density: Option<Density>,
    jpeg: bool,
    webp: bool,
) -> Result<EditResult, Error> {
    if edits.is_empty() {
        let report = WriteReport {
            outcomes: Vec::new(),
            warnings: Vec::new(),
        };
        return Ok((None, report));
    }
    let mut tiff = existing
        .map(|bytes| Exif::parse(bytes, Group::Ifd0))
        .transpose()?;
    let rule = Mandatory::new(tiff.as_ref(), edits, density);
    let report = edit(&mut tiff, edits, options, density, jpeg, false)?;
    let replacement = if report.changed()
        && let Some(mut tiff) = tiff
        && !prune_empty(&mut tiff.root, Some(&rule), tiff.order)
    {
        let mut layout = Layout::segment(tiff.order);
        layout.webp = webp;
        layout.block = tiff.block;
        Some(serialize(tiff, &mut layout)?)
    } else {
        None
    };
    Ok((replacement, report))
}

/// Where an IFD0 offset array goes in the output, its field type, and the
/// original offsets and byte counts of the image data it points at.
pub(crate) type ImageData = (usize, Kind, Vec<u64>, Vec<u64>);

/// A rewritten TIFF file: the directories and values, and where each page's
/// strip or tile offset goes, for the caller that appends the image data.
pub(crate) struct TiffFile {
    pub bytes: Vec<u8>,
    pub order: ByteOrder,
    /// (position of the offset array, its field type, the data id's
    /// offsets and byte counts as stored in the original file)
    pub image: Vec<ImageData>,
}

/// Applies EXIF edits to a whole TIFF file's directories. `None` when
/// nothing changed.
/// An IFD0 entry another codec rewrote whole: its id, field type and new
/// data, or `None` to remove it.
pub(crate) type RawEntry = (u16, Kind, Option<Vec<u8>>);

impl Exif<'_> {
    /// Edit metadata blocks in the existing directories below IFD0.
    pub(crate) fn edit_nested_tiff_blocks(
        &mut self,
        mut edit: impl FnMut(&str, u16, Kind, &[u8]) -> Result<Option<(Kind, Vec<u8>)>, Error>,
    ) -> Result<bool, Error> {
        fn name<'a>(directory: &'a Directory<'_>) -> &'a str {
            let group = directory.group.name();
            directory.location.as_deref().unwrap_or(group)
        }

        /// `path` names the directory as the reference's warnings do.
        fn visit(
            directory: &mut Directory<'_>,
            path: &str,
            root: bool,
            changed: &mut bool,
            edit: &mut impl FnMut(&str, u16, Kind, &[u8]) -> Result<Option<(Kind, Vec<u8>)>, Error>,
        ) -> Result<(), Error> {
            for mut entry in std::mem::take(&mut directory.entries) {
                if !root
                    && matches!(entry.id, 0x02bc | 0x83bb | 0x8649 | 0x8773)
                    && let Some((kind, data)) = edit(path, entry.id, entry.kind, &entry.data)?
                {
                    *changed = true;
                    if !data.is_empty() {
                        directory.entries.push(Entry::owned(entry.id, kind, data));
                    }
                    continue;
                }
                if let Some(child) = &mut entry.child {
                    let path = format!("{path}-{}", name(child));
                    visit(child, &path, false, changed, edit)?;
                }
                for (_, child) in &mut entry.sub_ifds {
                    let path = format!("{path}-{}", name(child));
                    visit(child, &path, false, changed, edit)?;
                }
                directory.entries.push(entry);
            }
            if let Some(next) = &mut directory.next {
                // the next IFD takes the place of this one in the path
                let parent = path.rfind('-').map_or("", |at| &path[..=at]);
                let path = format!("{parent}{}", name(next));
                visit(next, &path, false, changed, edit)?;
            }
            Ok(())
        }

        let mut changed = false;
        if self.has_nested_tiff_blocks() {
            visit(&mut self.root, "IFD0", true, &mut changed, &mut edit)?;
        }
        Ok(changed)
    }
}

pub(crate) fn apply_file(
    tiff: Exif<'static>,
    edits: &[Edit],
    raw: &[RawEntry],
    changed_blocks: bool,
    options: &WriteOptions,
    source: Option<&[u8]>,
) -> Result<(Option<TiffFile>, WriteReport), Error> {
    if (tiff.tiff_type != Some("TIFF")
        || tiff.big
        || tiff.hdp_version.is_some()
        || tiff.root.entry(0xc612).is_some())
        && edits
            .iter()
            .any(|edit| matches!(edit, Edit::ClearExif) || edit.is_clear_all())
    {
        return Err(Error::UnsafeRewrite("clearing EXIF in a TIFF file"));
    }
    let rule = Mandatory::new(Some(&tiff), edits, None);
    let mut tiff = Some(tiff);
    let report = edit(&mut tiff, edits, options, None, false, true)?;
    if !report.changed() && raw.is_empty() && !changed_blocks {
        return Ok((None, report));
    }
    let mut tiff = tiff.expect("TIFF stays parsed");
    if tiff.root.entry(0xc612).is_some()
        && tiff
            .root
            .entry(0xc634)
            .is_some_and(|entry| !super::dng::self_contained_private_data(&entry.data))
    {
        return Err(Error::UnsafeRewrite("unsupported DNG private data layout"));
    }
    for (id, kind, data) in raw {
        tiff.root.entries.retain(|entry| entry.id != *id);
        if let Some(data) = data {
            tiff.root
                .entries
                .push(Entry::owned(*id, *kind, data.clone()));
        }
    }
    if tiff.big {
        return Err(Error::UnsafeRewrite("BigTIFF writes"));
    }
    if prune_empty(&mut tiff.root, Some(&rule), tiff.order) {
        return Err(Error::UnsafeRewrite(
            "deleting all metadata from a TIFF file",
        ));
    }
    let order = tiff.order;
    let mut layout = Layout {
        order,
        make: String::new(),
        model: String::new(),
        limit: u32::MAX as usize,
        image: Some(Vec::new()),
        webp: false,
        last_ifd: 0,
        source,
        block: None,
    };
    let bytes = serialize(tiff, &mut layout)?;
    Ok((
        Some(TiffFile {
            bytes,
            order,
            image: layout.image.unwrap_or_default(),
        }),
        report,
    ))
}

fn edit(
    tiff: &mut Option<Exif<'_>>,
    edits: &[Edit],
    options: &WriteOptions,
    density: Option<Density>,
    jpeg: bool,
    whole_file: bool,
) -> Result<WriteReport, Error> {
    let mut report = WriteReport {
        outcomes: Vec::with_capacity(edits.len()),
        warnings: Vec::new(),
    };
    let plans = fold(edits)?;
    let mut applied = vec![false; edits.len()];
    for (index, edit) in edits.iter().enumerate() {
        // every edit of a tag with item edits applies at its last one
        if let Some(plan) = plans.iter().find(|plan| plan.edits.contains(&index)) {
            if plan.edits.last() == Some(&index) {
                let done = plan.apply(tiff, options, density, jpeg, &mut report.warnings)?;
                for index in &plan.edits {
                    applied[*index] = done;
                }
            }
            continue;
        }
        applied[index] = match edit {
            Edit::ClearExif | Edit::ClearAll | Edit::ClearExcept(_) if whole_file => tiff
                .as_mut()
                .is_some_and(|tiff| clear_exif_ifds(&mut tiff.root)),
            Edit::ClearExif | Edit::ClearAll | Edit::ClearExcept(_) => tiff.take().is_some(),
            Edit::Set(selector, value) => set(
                tiff,
                selector,
                value,
                options,
                density,
                jpeg,
                &mut report.warnings,
            )?,
            Edit::Remove(selector) => remove(tiff, selector)?,
            Edit::AddItems(..) | Edit::RemoveItems(..) => unreachable!("folded into a plan"),
        };
    }
    report.outcomes = applied
        .into_iter()
        .map(|applied| {
            if applied {
                EditOutcome::Applied
            } else {
                EditOutcome::Absent
            }
        })
        .collect();
    Ok(report)
}

fn set(
    tiff: &mut Option<Exif<'_>>,
    selector: &TagSelector,
    value: &Value,
    options: &WriteOptions,
    density: Option<Density>,
    jpeg: bool,
    warnings: &mut Vec<String>,
) -> Result<bool, Error> {
    let (group, id, kind) = resolve(selector)?;
    // both avoided names are IFD0 tags
    if avoided(selector)
        && !tiff
            .as_ref()
            .is_some_and(|tiff| tiff.root.entry(id).is_some())
    {
        // the reference creates the XMP tag instead
        return Ok(false);
    }
    let tiff = tiff.get_or_insert_with(|| fresh(options.new_exif_byte_order, density));
    let bytes = if matches!(id, 0x9c9b..=0x9c9f) {
        match value {
            Value::Text(text) => text
                .encode_utf16()
                .chain(std::iter::once(0))
                .flat_map(u16::to_le_bytes)
                .collect(),
            Value::Bytes(bytes) => bytes.clone(),
            _ => return Err(invalid_value(selector, "expected text or UTF-16LE bytes")),
        }
    } else if matches!(id, 0xc6d2 | 0xc6d3) {
        match value {
            Value::Text(text) if !text.as_bytes().contains(&0) => [text.as_bytes(), b"\0"].concat(),
            Value::Bytes(bytes) => bytes.clone(),
            _ => return Err(invalid_value(selector, "expected UTF-8 text or bytes")),
        }
    } else if matches!(id, 0xc719 | 0xc71c | 0xc71d | 0xc7a7) {
        match value {
            Value::Text(text) => decode_hex(text)
                .ok_or_else(|| invalid_value(selector, "expected even-length hex digits"))?,
            Value::Bytes(bytes) => bytes.clone(),
            _ => kind
                .encode(value, tiff.order)
                .ok_or_else(|| invalid_value(selector, "value does not fit the TIFF field type"))?,
        }
    } else if matches!(id, 0x87af..=0x87b1)
        && let Value::Bytes(bytes) = value
    {
        let (data, source) = match (id, bytes.as_slice()) {
            (0x87af | 0x87b0, [data @ .., b'I', b'I']) => (data, ByteOrder::Little),
            (0x87af | 0x87b0, [data @ .., b'M', b'M']) => (data, ByteOrder::Big),
            _ => (bytes.as_slice(), tiff.order),
        };
        if !data.len().is_multiple_of(kind.width()) {
            return Err(invalid_value(selector, "invalid GeoTIFF field width"));
        }
        let mut data = data.to_vec();
        if source != tiff.order {
            for item in data.chunks_exact_mut(kind.width()) {
                item.reverse();
            }
        }
        data
    } else {
        kind.encode(value, tiff.order)
            .ok_or_else(|| invalid_value(selector, "value does not fit the TIFF field type"))?
    };
    if bytes.len() > u32::MAX as usize {
        return Err(Error::ExifTooLarge);
    }
    // the reference's size for a value that cannot share a JPEG
    // segment with the smallest EXIF around it
    if jpeg && bytes.len() > 65436 {
        let name = catalog::by_id(group, id).unwrap_or(&selector.name);
        warnings.push(format!("[minor] Writing large value for {name}"));
    }
    validate_value(selector, group, id, kind, &bytes, tiff.order)?;
    let byte_order = tiff.order;
    let target = directory_mut(&mut tiff.root, group, byte_order, true)
        .expect("write target is a TIFF directory");
    target.entries.retain(|entry| entry.id != id);
    target.entries.push(Entry::owned(id, kind, bytes));
    Ok(true)
}

fn remove(tiff: &mut Option<Exif<'_>>, selector: &TagSelector) -> Result<bool, Error> {
    let (group, id, _) = resolve(selector)?;
    Ok(tiff
        .as_mut()
        .and_then(|tiff| directory_mut(&mut tiff.root, group, tiff.order, false))
        .is_some_and(|target| {
            let before = target.entries.len();
            target.entries.retain(|entry| entry.id != id);
            target.entries.len() != before
        }))
}

/// The tags the reference shifts as dates and times.
fn shifts_time(group: Group, id: u16) -> bool {
    matches!(
        (group, id),
        (Group::Ifd0, 0x0132)
            | (Group::ExifIfd, 0x9003 | 0x9004 | 0x9010 | 0x9011 | 0x9012)
            | (Group::Ifd0, 0xc71b)
            | (Group::Gps, 0x0007 | 0x001d)
    )
}

enum Shift {
    Number(f64),
    /// A date/time shift string with its direction sign.
    Time(String),
}

/// The edits of one tag that has item edits, folded like the reference's
/// new-value hash: a later set replaces earlier values unless items were
/// added or removed, and the last shift wins.
struct Plan<'e> {
    selector: &'e TagSelector,
    group: Group,
    id: u16,
    value: Option<&'e Value>,
    /// Values whose existing tag goes (`-=`); `None` replaces any value.
    only: Option<Vec<String>>,
    shift: Option<Shift>,
    edits: Vec<usize>,
}

fn fold(edits: &[Edit]) -> Result<Vec<Plan<'_>>, Error> {
    let mut plans: Vec<Plan<'_>> = Vec::new();
    let keys: Vec<Option<(Group, u16)>> = edits
        .iter()
        .map(|edit| match edit.selector() {
            Some(selector) => resolve(selector).map(|(group, id, _)| Some((group, id))),
            None => Ok(None),
        })
        .collect::<Result<_, _>>()?;
    for (index, edit) in edits.iter().enumerate() {
        if !edit.on_items() {
            continue;
        }
        let key = keys[index].expect("item edits name a tag");
        if plans.iter().any(|plan| (plan.group, plan.id) == key) {
            continue;
        }
        let mut plan = Plan {
            selector: edit.selector().expect("item edits name a tag"),
            group: key.0,
            id: key.1,
            value: None,
            only: None,
            shift: None,
            edits: Vec::new(),
        };
        for (index, edit) in edits.iter().enumerate() {
            if keys[index] != Some(key) {
                continue;
            }
            plan.edits.push(index);
            match edit {
                Edit::Remove(_) => {
                    plan.value = None;
                    plan.only = None;
                    plan.shift = None;
                }
                Edit::Set(_, value) if plan.only.is_none() => plan.value = Some(value),
                // a single value keeps the first one
                Edit::Set(_, value) => {
                    plan.value.get_or_insert(value);
                }
                Edit::AddItems(selector, value) | Edit::RemoveItems(selector, value) => {
                    let subtract = matches!(edit, Edit::RemoveItems(..));
                    let time = shifts_time(key.0, key.1);
                    plan.only.get_or_insert_default();
                    if !subtract || time {
                        plan.shift = Some(shift(selector, value, time, subtract)?);
                    } else {
                        plan.only.get_or_insert_default().push(value.to_string());
                    }
                }
                Edit::ClearExif | Edit::ClearAll | Edit::ClearExcept(_) => {
                    unreachable!("names no tag")
                }
            }
        }
        plans.push(plan);
    }
    Ok(plans)
}

fn shift(
    selector: &TagSelector,
    value: &Value,
    time: bool,
    subtract: bool,
) -> Result<Shift, Error> {
    let amount = match value {
        Value::Text(_) | Value::Unsigned(_) | Value::Signed(_) | Value::Float(_) => {
            value.to_string()
        }
        _ => return Err(invalid_value(selector, "expected one shift value")),
    };
    if time {
        let shift = format!("{}{amount}", if subtract { '-' } else { '+' });
        crate::shift::check_time(&shift)
            .map_err(|_| invalid_value(selector, "invalid date/time shift"))?;
        Ok(Shift::Time(shift))
    } else if crate::number::is_float(&amount) {
        amount
            .parse()
            .map(Shift::Number)
            .map_err(|_| invalid_value(selector, "the shift value is not a number"))
    } else {
        Err(invalid_value(selector, "the shift value is not a number"))
    }
}

/// A stored value as the reference's `ReadValue` gives it.
fn raw_text(value: &Value) -> String {
    match value {
        Value::Rational(rational) if rational.denominator == 0 => if rational.numerator == 0 {
            "undef"
        } else {
            "inf"
        }
        .into(),
        Value::Rational(rational) => crate::number::general(rational.as_f64(), 10),
        Value::List(items) => items.iter().map(raw_text).collect::<Vec<_>>().join(" "),
        other => other.to_string(),
    }
}

/// The reference's `ConvertTimeStamp`: GPS hours, minutes and seconds as a time.
fn time_stamp(raw: &str) -> String {
    let mut parts = raw
        .split_whitespace()
        .map(|part| part.parse::<f64>().unwrap_or(0.0));
    let (h, m, s) = (
        parts.next().unwrap_or(0.0),
        parts.next().unwrap_or(0.0),
        parts.next().unwrap_or(0.0),
    );
    let mut total = (h * 60.0 + m) * 60.0 + s;
    let mut hours = (total / 3600.0).trunc();
    total -= hours * 3600.0;
    let mut minutes = (total / 60.0).trunc();
    total -= minutes * 60.0;
    let mut seconds = format!("{total:012.9}");
    if total >= 60.0 || seconds.parse::<f64>().is_ok_and(|value| value >= 60.0) {
        seconds = "00".into();
        minutes += 1.0;
        if minutes >= 60.0 {
            minutes -= 60.0;
            hours += 1.0;
        }
    } else {
        seconds = seconds
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned();
    }
    format!("{:02}:{:02}:{seconds}", hours as i64, minutes as i64)
}

impl Plan<'_> {
    fn apply(
        &self,
        tiff: &mut Option<Exif<'_>>,
        options: &WriteOptions,
        density: Option<Density>,
        jpeg: bool,
        warnings: &mut Vec<String>,
    ) -> Result<bool, Error> {
        let Some(only) = &self.only else {
            return match self.value {
                Some(value) => set(tiff, self.selector, value, options, density, jpeg, warnings),
                None => remove(tiff, self.selector),
            };
        };
        let (group, id, kind) = resolve(self.selector)?;
        let existing = tiff.as_mut().and_then(|tiff| {
            let order = tiff.order;
            let entry = directory_mut(&mut tiff.root, group, order, false)?.entry(id)?;
            Some(if matches!(id, 0x9c9b..=0x9c9f) {
                super::interpret::decode_utf16le_nul(&entry.data)
            } else if matches!(id, 0xc6d2 | 0xc6d3) {
                super::field::text(&entry.data)
            } else if matches!(id, 0xc719 | 0xc71c | 0xc71d | 0xc7a7) {
                entry.data.iter().map(|b| format!("{b:02x}")).collect()
            } else {
                raw_text(&entry.kind.decode(&entry.data, order))
            })
        });
        // a value that is not there is never created by `-=` or a shift
        let Some(old) = existing else {
            return Ok(false);
        };
        let Some(shift) = &self.shift else {
            if !only.contains(&old) {
                return Ok(false);
            }
            return match self.value {
                Some(value) => set(tiff, self.selector, value, options, density, jpeg, warnings),
                None => remove(tiff, self.selector),
            };
        };
        let name = catalog::by_id(group, id).unwrap_or(&self.selector.name);
        // the reference shifts the ValueConv value and converts it back
        let (shifted, old) = match shift {
            Shift::Time(shift) => (
                crate::shift::time(&time_conv(group, id, &old), shift)
                    .map(|shifted| time_conv_inv(group, id, shifted))
                    .map_err(|error| format!("{error} when shifting {name}")),
                old,
            ),
            Shift::Number(delta) => {
                // a value that is not a number is tried through its ValueConv
                let old = if crate::number::is_float(&old) {
                    Some(old)
                } else {
                    number_conv(group, id, &old).map(crate::number::perl)
                };
                match old.filter(|old| crate::number::is_float(old)) {
                    Some(old) => (
                        number_conv(group, id, &old)
                            .map(|number| number_conv_inv(group, id, number + delta))
                            .ok_or_else(|| format!("Can't shift {name} (not a number)")),
                        old,
                    ),
                    None => (
                        Err(format!("Can't shift {name} (not a number)")),
                        String::new(),
                    ),
                }
            }
        };
        let shifted = match shifted {
            Ok(shifted) => shifted,
            Err(message) => {
                if !warnings.contains(&message) {
                    warnings.push(message);
                }
                return Ok(false);
            }
        };
        if shifted == old {
            return Ok(false);
        }
        let Some(value) = typed(kind, &shifted) else {
            warnings.push(format!("Error writing {name}"));
            return Ok(false);
        };
        set(
            tiff,
            self.selector,
            &value,
            options,
            density,
            jpeg,
            warnings,
        )
    }
}

/// The ValueConv of a date or time tag, before a shift.
fn time_conv(group: Group, id: u16, raw: &str) -> String {
    match (group, id) {
        (Group::Gps, 0x0007) => time_stamp(raw),
        // the reference's `ExifDate`
        (Group::Gps, 0x001d) => {
            static DATE: LazyLock<Regex> =
                LazyLock::new(|| Regex::new(r"(\d{4})\D*(\d{2})\D*(\d{2})$").expect("valid regex"));
            DATE.replace(raw, "$1:$2:$3").into_owned()
        }
        _ => raw.to_owned(),
    }
}

/// The ValueConvInv of a date or time tag, after a shift.
fn time_conv_inv(group: Group, id: u16, value: String) -> String {
    if (group, id) == (Group::Gps, 0x0007) {
        value.replace(':', " ")
    } else {
        value
    }
}

/// The ValueConv of a number tag; `None` when it gives no number.
fn number_conv(group: Group, id: u16, raw: &str) -> Option<f64> {
    let number = || raw.parse::<f64>().ok();
    match (group, id) {
        // ShutterSpeedValue
        (Group::ExifIfd, 0x9201) => Some(match number() {
            Some(value) if crate::number::is_float(raw) && value.abs() < 100.0 => 2f64.powf(-value),
            _ => 0.0,
        }),
        // ApertureValue, MaxApertureValue
        (Group::ExifIfd, 0x9202 | 0x9205) => number().map(|value| 2f64.powf(value / 2.0)),
        (Group::Gps, 0x0002 | 0x0004 | 0x0014 | 0x0016) => to_degrees(raw),
        _ => number(),
    }
}

/// The ValueConvInv of a number tag, in the form `ReadValue` gives.
fn number_conv_inv(group: Group, id: u16, value: f64) -> String {
    match (group, id) {
        (Group::ExifIfd, 0x9201) if value > 0.0 => crate::number::perl(-value.ln() / 2f64.ln()),
        (Group::ExifIfd, 0x9201) => "-100".into(),
        (Group::ExifIfd, 0x9202 | 0x9205) if value > 0.0 => {
            crate::number::perl(2.0 * value.ln() / 2f64.ln())
        }
        (Group::ExifIfd, 0x9202 | 0x9205) => "0".into(),
        (Group::Gps, 0x0002 | 0x0004 | 0x0014 | 0x0016) => to_dms(value),
        _ => crate::number::perl(value),
    }
}

/// The reference's `ToDegrees` without a sign: up to three numbers as
/// degrees, minutes and seconds.
fn to_degrees(raw: &str) -> Option<f64> {
    static WORD: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\b(inf|undef)\b").expect("valid regex"));
    static NUMBER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:[Ee][+-]\d+)?").expect("valid regex")
    });
    if WORD.is_match(raw) {
        return None;
    }
    let mut parts = NUMBER
        .find_iter(raw)
        .map(|part| part.as_str().parse::<f64>().unwrap_or(0.0));
    let degrees = parts.next()?;
    let (minutes, seconds) = (parts.next().unwrap_or(0.0), parts.next().unwrap_or(0.0));
    Some((degrees + (minutes + seconds / 60.0) / 60.0).abs())
}

/// The reference's `ToDMS` for a stored value: degrees, minutes and seconds.
pub(crate) fn to_dms(value: f64) -> String {
    use crate::number::perl;
    let value = value.abs();
    let mut degrees = value.trunc();
    let mut minutes = ((value - degrees) * 60.0).trunc();
    let mut seconds = perl((value - degrees - minutes / 60.0) * 3600.0);
    // round-off can leave 60 seconds, as in "72 59 60.00"
    if let Ok(number) = seconds.parse::<f64>()
        && number >= 60.0
    {
        seconds = perl(number - 60.0);
        minutes += 1.0;
        if minutes >= 60.0 {
            minutes -= 60.0;
            degrees += 1.0;
        }
    }
    format!("{} {} {seconds}", perl(degrees), perl(minutes))
}

/// A shifted value in the form the field type encodes.
fn typed(kind: Kind, text: &str) -> Option<Value> {
    let item = |text: &str| -> Option<Value> {
        let number: f64 = text.parse().ok()?;
        Some(match kind {
            Kind::Rational | Kind::SignedRational => {
                let max = if kind == Kind::Rational {
                    u32::MAX
                } else {
                    i32::MAX as u32
                };
                let (n, d) = crate::number::rationalize(number, max);
                Value::Rational(crate::Rational::new(n, d))
            }
            Kind::Float | Kind::Double => Value::Float(number),
            _ if number.fract() != 0.0 => return None,
            _ if number < 0.0 => Value::Signed(number as i64),
            _ => Value::Unsigned(number as u64),
        })
    };
    match kind {
        Kind::Ascii => Some(Value::Text(text.to_owned())),
        _ => {
            let items: Vec<Value> = text.split_whitespace().map(item).collect::<Option<_>>()?;
            match items.len() {
                0 => None,
                1 => items.into_iter().next(),
                _ => Some(Value::List(items)),
            }
        }
    }
}

// In a TIFF image the reference deletes ExifIFD and keeps the image IFDs and GPS.
fn clear_exif_ifds(directory: &mut Directory<'_>) -> bool {
    let before = directory.entries.len();
    if matches!(directory.group, Group::Ifd0 | Group::Ifd1 | Group::SubIfd) {
        directory.entries.retain(|entry| entry.id != 0x8769);
    }
    let mut changed = directory.entries.len() != before;
    for child in directory
        .entries
        .iter_mut()
        .filter_map(|entry| entry.child.as_mut())
    {
        changed |= clear_exif_ifds(child);
    }
    if let Some(next) = &mut directory.next {
        changed |= clear_exif_ifds(next);
    }
    changed
}

/// The reference's rule for directories left with only mandatory tags
/// (`WriteExif.pl` `$allMandatory`): such a directory goes when it lost an
/// entry or is new, has no next IFD and no edit set one of those tags.
struct Mandatory {
    /// each directory's entry count and whether a next IFD followed it
    before: Vec<(Group, usize, bool)>,
    /// tags an edit sets, with their value before it; one written with a
    /// new value keeps its directory, one set to the same value does not
    explicit: Vec<(Group, u16, Option<Vec<u8>>)>,
    density: Option<Density>,
}

impl Mandatory {
    fn new(tiff: Option<&Exif<'_>>, edits: &[Edit], density: Option<Density>) -> Self {
        fn walk(directory: &Directory<'_>, out: &mut Vec<(Group, usize, bool)>) {
            out.push((
                directory.group,
                directory.entries.len(),
                directory.next.is_some(),
            ));
            for child in directory
                .entries
                .iter()
                .filter_map(|entry| entry.child.as_deref())
            {
                walk(child, out);
            }
            if let Some(next) = &directory.next {
                walk(next, out);
            }
        }
        let mut before = Vec::new();
        if let Some(tiff) = tiff {
            walk(&tiff.root, &mut before);
        }
        let old = |group: Group, id: u16| {
            let root = &tiff?.root;
            let directory = match group {
                Group::Ifd0 => Some(root),
                Group::Ifd1 => root.next.as_deref(),
                Group::ExifIfd => root.entry(0x8769)?.child.as_deref(),
                Group::Gps => root.entry(0x8825)?.child.as_deref(),
                Group::InteropIfd => root
                    .entry(0x8769)?
                    .child
                    .as_deref()?
                    .entry(0xa005)?
                    .child
                    .as_deref(),
                _ => None,
            }?;
            directory.entry(id).map(|entry| entry.data.to_vec())
        };
        let explicit = edits
            .iter()
            .filter_map(|edit| match edit {
                Edit::Set(selector, _) => resolve(selector)
                    .ok()
                    .map(|(group, id, _)| (group, id, old(group, id))),
                _ => None,
            })
            .collect();
        Self {
            before,
            explicit,
            density,
        }
    }

    /// The mandatory tags of a directory with the values the reference
    /// writes; IFD0 takes its resolution from JFIF when there is one.
    fn defaults(&self, group: Group, order: ByteOrder) -> Vec<Entry<'static>> {
        match group {
            Group::Ifd0 => {
                let mut entries = vec![short(0x0213, 1, order)];
                if let Some(density) = self.density {
                    entries.extend([
                        resolution(0x011a, density.x, order),
                        resolution(0x011b, density.y, order),
                        short(0x0128, u16::from(density.unit) + 1, order),
                    ]);
                }
                entries
            }
            Group::Ifd1 => vec![
                short(0x0103, 6, order),
                resolution(0x011a, 72, order),
                resolution(0x011b, 72, order),
                short(0x0128, 2, order),
            ],
            Group::ExifIfd => vec![
                data(0x9000, Kind::Undefined, b"0232"),
                data(0x9101, Kind::Undefined, &[1, 2, 3, 0]),
                short(0xa001, 65535, order),
            ],
            Group::Gps => vec![data(0, Kind::Byte, &[2, 3, 0, 0])],
            Group::InteropIfd => vec![data(0x0002, Kind::Undefined, b"0100")],
            _ => Vec::new(),
        }
    }

    fn only_mandatory(&self, directory: &Directory<'_>, order: ByteOrder) -> bool {
        let group = directory.group;
        let (count, had_next) = self
            .before
            .iter()
            .find(|(seen, ..)| *seen == group)
            .map_or((0, false), |(_, count, next)| (*count, *next));
        let defaults = self.defaults(group, order);
        !defaults.is_empty()
            && !had_next
            && directory.next.is_none()
            && (directory.entries.len() < count || count == 0)
            && directory.entries.iter().all(|entry| {
                !self.explicit.iter().any(|(seen, id, old)| {
                    *seen == group && *id == entry.id && old.as_deref() != Some(&entry.data[..])
                }) && defaults.iter().any(|default| {
                    default.id == entry.id
                        && default.kind == entry.kind
                        && default.data == entry.data
                })
            })
    }
}

fn prune_empty(directory: &mut Directory<'_>, rule: Option<&Mandatory>, order: ByteOrder) -> bool {
    if let Some(next) = &mut directory.next
        && prune_empty(next, rule, order)
    {
        directory.next = None;
    }
    directory.entries.retain_mut(|entry| {
        entry
            .child
            .as_mut()
            .is_none_or(|child| !prune_empty(child, rule, order))
    });
    if rule.is_some_and(|rule| rule.only_mandatory(directory, order)) {
        directory.entries.clear();
    }
    directory.entries.is_empty() && directory.next.is_none()
}

fn invalid_value(tag: &TagSelector, reason: &'static str) -> Error {
    Error::InvalidValue {
        tag: tag.clone(),
        reason,
    }
}

fn decode_hex(text: &str) -> Option<Vec<u8>> {
    let (pairs, rem) = text.as_bytes().as_chunks::<2>();
    if !rem.is_empty() {
        return None;
    }
    pairs
        .iter()
        .map(|pair| {
            let pair = std::str::from_utf8(pair).ok()?;
            u8::from_str_radix(pair, 16).ok()
        })
        .collect()
}

fn validate_value(
    tag: &TagSelector,
    group: Group,
    id: u16,
    kind: Kind,
    bytes: &[u8],
    order: ByteOrder,
) -> Result<(), Error> {
    if matches!(group, Group::Ifd0 | Group::Ifd1)
        && id == 0x0112
        && (bytes.len() != 2 || !(1..=8).contains(&order.u16(bytes)))
    {
        return Err(invalid_value(
            tag,
            "orientation must be an integer from 1 to 8",
        ));
    }
    if group == Group::Gps {
        if matches!(id, 1 | 3 | 19 | 21) {
            let choices: &[&[u8]] = if matches!(id, 1 | 19) {
                &[b"N\0", b"S\0"]
            } else {
                &[b"E\0", b"W\0"]
            };
            if !choices.contains(&bytes) {
                return Err(invalid_value(tag, "invalid GPS hemisphere reference"));
            }
        }
        if matches!(id, 2 | 4 | 7 | 20 | 22) && bytes.len() != kind.width() * 3 {
            return Err(invalid_value(tag, "expected three unsigned rationals"));
        }
        if id == 0 && bytes.len() != 4 {
            return Err(invalid_value(tag, "expected four version bytes"));
        }
    }
    Ok(())
}

/// Names whose EXIF tags the reference marks `Avoid`: without a group it
/// creates them in XMP and only edits an EXIF copy that already exists.
pub(crate) fn avoided(selector: &TagSelector) -> bool {
    selector.group.is_none()
        && ["Rating", "RatingPercent"]
            .iter()
            .any(|name| selector.name.eq_ignore_ascii_case(name))
}

/// Whether the selector names an EXIF tag this writer can store.
pub(crate) fn writes(selector: &TagSelector) -> bool {
    resolve(selector).is_ok()
}

fn resolve(selector: &TagSelector) -> Result<(Group, u16, Kind), Error> {
    // the only EXIF tag of the SEAL group, which is only ever removed
    if selector.group == Some(Group::Seal) && selector.name.eq_ignore_ascii_case("All") {
        return Ok((Group::Ifd0, 0xcea1, Kind::Ascii));
    }
    for group in [
        Group::Ifd0,
        Group::ExifIfd,
        Group::Gps,
        Group::InteropIfd,
        Group::Ifd1,
    ] {
        if selector.group.is_none_or(|requested| requested == group)
            && let Some((id, kind)) = catalog::for_edit(group, &selector.name)
        {
            return Ok((group, id, kind));
        }
    }
    Err(Error::UnsupportedTag(selector.clone()))
}

fn short(id: u16, value: u16, order: ByteOrder) -> Entry<'static> {
    Entry::owned(id, Kind::Short, order.put16(value).to_vec())
}

fn data(id: u16, kind: Kind, bytes: &[u8]) -> Entry<'static> {
    Entry::owned(id, kind, bytes.to_vec())
}

fn resolution(id: u16, value: u16, order: ByteOrder) -> Entry<'static> {
    Entry::owned(
        id,
        Kind::Rational,
        [order.put32(value.into()), order.put32(1)].concat(),
    )
}

fn fresh(order: ByteOrder, density: Option<Density>) -> Exif<'static> {
    let mut root = Directory::new(Group::Ifd0);
    if let Some(density) =
        density.filter(|density| density.unit <= 2 && density.x != 0 && density.y != 0)
    {
        root.entries.extend([
            resolution(0x011a, density.x, order),
            resolution(0x011b, density.y, order),
            short(0x0128, u16::from(density.unit) + 1, order),
        ]);
    }
    root.entries.push(short(0x0213, 1, order));
    Exif {
        truncated_xml: None,
        order,
        big: false,
        hdp_version: None,
        root,
        block: None,
        tiff_type: None,
        warnings: Vec::new(),
    }
}

fn child<'d, 'a>(
    directory: &'d mut Directory<'a>,
    group: Group,
    id: u16,
    order: ByteOrder,
    create: bool,
) -> Option<&'d mut Directory<'a>> {
    let index = match directory.entries.iter().position(|entry| entry.id == id) {
        Some(index) => index,
        None if !create => return None,
        None => {
            directory
                .entries
                .push(Entry::owned(id, Kind::Long, vec![0; 4]));
            directory.entries.len() - 1
        }
    };
    let entry = &mut directory.entries[index];
    if entry.child.is_none() && create {
        let mut new = Directory::new(group);
        match group {
            Group::ExifIfd => new.entries.extend([
                data(0x9000, Kind::Undefined, b"0232"),
                data(0x9101, Kind::Undefined, &[1, 2, 3, 0]),
                short(0xa001, 65535, order),
            ]),
            Group::Gps => new.entries.push(data(0, Kind::Byte, &[2, 3, 0, 0])),
            _ => {}
        }
        entry.child = Some(Box::new(new));
    }
    entry.child.as_deref_mut()
}

/// Whether an EXIF block already has the directory `selector` writes to.
pub(crate) fn has_directory(existing: &[u8], selector: &TagSelector) -> bool {
    let (Ok((group, ..)), Ok(mut tiff)) = (resolve(selector), Exif::parse(existing, Group::Ifd0))
    else {
        return false;
    };
    let order = tiff.order;
    directory_mut(&mut tiff.root, group, order, false).is_some()
}

fn directory_mut<'d, 'a>(
    root: &'d mut Directory<'a>,
    group: Group,
    order: ByteOrder,
    create: bool,
) -> Option<&'d mut Directory<'a>> {
    match group {
        Group::Ifd0 => Some(root),
        Group::Ifd1 => {
            if root.next.is_none() && create {
                root.next = Some(Box::new(Directory::new(Group::Ifd1)));
            }
            root.next.as_deref_mut()
        }
        Group::ExifIfd => child(root, group, 0x8769, order, create),
        Group::Gps => child(root, group, 0x8825, order, create),
        Group::InteropIfd => {
            let exif = child(root, Group::ExifIfd, 0x8769, order, create)?;
            child(exif, group, 0xa005, order, create)
        }
        _ => None,
    }
}

/// How a TIFF structure is laid out: in a JPEG segment, or as a file whose
/// IFD0 image data the caller appends.
struct Layout<'a> {
    order: ByteOrder,
    /// IFD0 Make and Model, which say how the maker note moves.
    make: String,
    model: String,
    limit: usize,
    image: Option<Vec<ImageData>>,
    webp: bool,
    /// Where the last IFD of the main chain was written.
    last_ifd: u32,
    source: Option<&'a [u8]>,
    /// The EXIF block being rewritten, whose strips and tiles move with it;
    /// `None` for a whole TIFF file.
    block: Option<&'a [u8]>,
}

impl Layout<'_> {
    fn segment(order: ByteOrder) -> Self {
        Self {
            order,
            make: String::new(),
            model: String::new(),
            limit: u32::MAX as usize,
            image: None,
            webp: false,
            last_ifd: 0,
            source: None,
            block: None,
        }
    }
}

fn append(bytes: &mut Vec<u8>, data: &[u8], limit: usize) -> Result<u32, Error> {
    let offset = bytes.len();
    let end = offset
        .checked_add(data.len().next_multiple_of(2))
        .filter(|end| *end <= limit)
        .ok_or(Error::ExifTooLarge)?;
    bytes.extend(data);
    bytes.resize(end, 0);
    Ok(offset as u32)
}

fn serialize(mut tiff: Exif<'_>, layout: &mut Layout) -> Result<Vec<u8>, Error> {
    let mut bytes = match tiff.order {
        ByteOrder::Little => b"II\x2a\0\x08\0\0\0".to_vec(),
        ByteOrder::Big => b"MM\0\x2a\0\0\0\x08".to_vec(),
    };
    if let Some(version) = tiff.hdp_version {
        bytes[2..4].copy_from_slice(&[0xbc, version]);
    }
    if layout.webp {
        bytes[4..8].copy_from_slice(&tiff.order.put32(16));
        bytes.extend(b"ExifMeta");
    }
    // a CR2 keeps Canon's signature and its pointer to the last (raw) IFD
    let cr2 = tiff.tiff_type == Some("CR2");
    if cr2 {
        bytes[4..8].copy_from_slice(&tiff.order.put32(16));
        bytes.extend(b"CR\x02\0\0\0\0\0");
    }
    layout.make = tiff
        .root
        .entries
        .iter()
        .find(|entry| entry.id == 0x010f)
        .map(|entry| String::from_utf8_lossy(&entry.data).into_owned())
        .unwrap_or_default();
    layout.model = tiff
        .root
        .entries
        .iter()
        .find(|entry| entry.id == 0x0110)
        .map(|entry| super::field::text(&entry.data))
        .unwrap_or_default();
    write_directory(&mut tiff.root, layout, &mut bytes)?;
    if cr2 {
        bytes[12..16].copy_from_slice(&tiff.order.put32(layout.last_ifd));
    }
    Ok(bytes)
}

fn write_directory(
    directory: &mut Directory<'_>,
    layout: &mut Layout<'_>,
    bytes: &mut Vec<u8>,
) -> Result<u32, Error> {
    let order = layout.order;
    // The caller appends a TIFF file's strips and tiles after the directories;
    // those inside an EXIF block are appended here.
    let image_ids: &[(u16, u16)] =
        if !matches!(directory.group, Group::Ifd0 | Group::Ifd1 | Group::SubIfd) {
            &[]
        } else if layout.image.is_some() {
            super::IMAGE_FIELDS
        } else if layout.block.is_some() {
            &[(0x0111, 0x0117), (0x0144, 0x0145)]
        } else {
            &[]
        };
    for entry in &directory.entries {
        if image_ids.iter().any(|(offsets, _)| *offsets == entry.id) {
            continue;
        }
        if entry.id == 0x014a
            && layout.image.is_some()
            && matches!(directory.group, Group::Ifd0 | Group::Ifd1 | Group::SubIfd)
            && matches!(entry.kind, Kind::Long | Kind::Ifd)
        {
            continue;
        }
        if matches!(
            (directory.group, entry.id),
            (Group::Ifd0 | Group::SubIfd, 0x0201)
                | (
                    Group::Ifd0 | Group::Ifd1 | Group::SubIfd,
                    0x0111 | 0x0120 | 0x0144 | 0x014a | 0x0207..=0x0209 | 0xbcc0 | 0xbcc2
                )
                | (Group::Ifd0 | Group::Ifd1 | Group::SubIfd, 0xc6f5)
                | (
                    Group::Ifd0 | Group::Ifd1 | Group::SubIfd | Group::ExifIfd,
                    0x8290
                )
        ) || (matches!(entry.kind, Kind::Ifd) && entry.child.is_none())
        {
            return Err(Error::UnsafeRewrite(
                "EXIF contains offsets in an unsupported image or MakerNote block",
            ));
        }
    }

    directory.entries.sort_by_key(|entry| entry.id);
    let count = directory.entries.len();
    let start = bytes.len();
    let header_end = start + 6 + count * 12;
    if header_end > layout.limit {
        return Err(Error::ExifTooLarge);
    }
    bytes.resize(header_end, 0);
    bytes[start..start + 2].copy_from_slice(&order.put16(count as u16));

    let mut thumbnail_pointer = None;
    let mut image = Vec::new();
    for (index, entry) in directory.entries.iter().enumerate() {
        let position = start + 2 + 12 * index;
        bytes[position..position + 2].copy_from_slice(&order.put16(entry.id));
        bytes[position + 2..position + 4].copy_from_slice(&order.put16(entry.kind as u16));
        bytes[position + 4..position + 8].copy_from_slice(&order.put32(entry.count));
        let at = if entry.data.len() > 4 {
            let relocated;
            let data = if (directory.group, entry.id) == (Group::ExifIfd, 0x927c) {
                relocated = crate::makernotes::relocate(
                    &entry.data,
                    (entry.offset, bytes.len() as u64),
                    order,
                    &layout.make,
                    &layout.model,
                    layout.source,
                    layout.image.is_none(),
                )
                .ok_or(Error::UnsafeRewrite(
                    "EXIF contains offsets in an unsupported image or MakerNote block",
                ))?;
                let count = u32::try_from(relocated.len() / entry.kind.width())
                    .map_err(|_| Error::ExifTooLarge)?;
                bytes[position + 4..position + 8].copy_from_slice(&order.put32(count));
                &relocated[..]
            } else {
                &entry.data[..]
            };
            let offset = append(bytes, data, layout.limit)?;
            bytes[position + 8..position + 12].copy_from_slice(&order.put32(offset));
            offset as usize
        } else {
            bytes[position + 8..position + 8 + entry.data.len()].copy_from_slice(&entry.data);
            position + 8
        };
        if let Some((_, counts)) = image_ids.iter().find(|(offsets, _)| *offsets == entry.id) {
            let values = |entry: &Entry<'_>| super::image_values(entry, order);
            let sizes = directory
                .entries
                .iter()
                .find(|other| other.id == *counts)
                .and_then(values)
                .ok_or(Error::UnsafeRewrite("image data without byte counts"))?;
            let starts = values(entry).ok_or(Error::UnsafeRewrite("invalid image data offsets"))?;
            if starts.len() != sizes.len() || !matches!(entry.kind, Kind::Short | Kind::Long) {
                return Err(Error::UnsafeRewrite("invalid image data offsets"));
            }
            image.push((at, entry.kind, starts, sizes));
        }
        if directory.group == Group::Ifd1 && entry.id == 0x0201 {
            if directory.thumbnail.is_none()
                || !matches!(entry.kind, Kind::Long)
                || entry.count != 1
            {
                return Err(Error::UnsafeRewrite("unsupported IFD1 thumbnail offset"));
            }
            thumbnail_pointer = Some(position + 8);
        }
    }

    for (index, entry) in directory.entries.iter_mut().enumerate() {
        if let Some(child) = &mut entry.child {
            let offset = write_directory(child, layout, bytes)?;
            let position = start + 2 + 12 * index + 8;
            bytes[position..position + 4].copy_from_slice(&order.put32(offset));
        }
        if entry.sub_ifds.is_empty() {
            continue;
        }
        let field = start + 2 + 12 * index + 8;
        let at = if entry.data.len() > 4 {
            order.u32(&bytes[field..]) as usize
        } else {
            field
        };
        for (index, child) in &mut entry.sub_ifds {
            let offset = write_directory(child, layout, bytes)?;
            let position = at + 4 * *index;
            bytes[position..position + 4].copy_from_slice(&order.put32(offset));
        }
    }
    if let Some(next) = &mut directory.next {
        let offset = write_directory(next, layout, bytes)?;
        bytes[header_end - 4..header_end].copy_from_slice(&order.put32(offset));
    } else if matches!(directory.group, Group::Ifd0 | Group::Ifd1) {
        layout.last_ifd = start as u32;
    }
    // the reference writes offset data after every IFD of the chain
    if let Some(pointer) = thumbnail_pointer {
        let offset = append(
            bytes,
            directory
                .thumbnail
                .as_deref()
                .expect("validated thumbnail range"),
            layout.limit,
        )?;
        bytes[pointer..pointer + 4].copy_from_slice(&order.put32(offset));
    }
    // ExifTool queues pages innermost first and each page's offsets in reverse tag order.
    if let Some(blocks) = &mut layout.image {
        blocks.extend(image.into_iter().rev());
    } else if let Some(block) = layout.block {
        for (mut at, kind, starts, sizes) in image {
            for (start, size) in starts.into_iter().zip(sizes) {
                let data = start
                    .checked_add(size)
                    .and_then(|end| {
                        block.get(usize::try_from(start).ok()?..usize::try_from(end).ok()?)
                    })
                    .ok_or(Error::UnsafeRewrite("image data outside the EXIF block"))?;
                let offset = append(bytes, data, layout.limit)?;
                if matches!(kind, Kind::Short) {
                    let offset = u16::try_from(offset).map_err(|_| Error::ExifTooLarge)?;
                    bytes[at..at + 2].copy_from_slice(&order.put16(offset));
                } else {
                    bytes[at..at + 4].copy_from_slice(&order.put32(offset));
                }
                at += kind.width();
            }
        }
    }
    Ok(start as u32)
}

#[cfg(test)]
mod item_tests {
    use super::{time_stamp, to_degrees, to_dms};

    #[test]
    fn gps_coordinates_convert_like_the_reference() {
        assert_eq!(to_degrees("54 30 0"), Some(54.5));
        assert_eq!(to_degrees("10 5 60"), Some(10.1));
        assert_eq!(to_degrees("undef 1 2"), None);
        assert_eq!(to_dms(55.5), "55 30 0");
        assert_eq!(to_dms(-0.25), "0 15 0");
    }

    #[test]
    fn gps_time_stamp_matches_the_reference() {
        assert_eq!(time_stamp("10 20 30"), "10:20:30");
        assert_eq!(time_stamp("10 20 30.5"), "10:20:30.5");
        assert_eq!(time_stamp("10 59 59.9999999999"), "11:00:00");
        assert_eq!(time_stamp("0 90 0"), "01:30:00");
    }
}
