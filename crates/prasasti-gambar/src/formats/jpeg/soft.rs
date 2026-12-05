//! The soft-edit tags of FotoStation and PhotoMechanic trailers, written
//! as the reference's `WriteBinaryData` and `WriteIPTC` write them, and the
//! trailer groups its `ProcessTrailers` deletes one by one.

use std::cell::Cell;

use super::mie::{check_value, hex, is_int};
use crate::{Edit, Error, Group, TagSelector, Value, iptc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Table {
    FotoStation,
    PhotoMechanic,
}

#[derive(Clone, Copy)]
enum Conv {
    Plain,
    /// `$val / 1000`
    Thousandths,
    /// FotoStation crops: thousandths printed with a percent sign
    Percent,
    /// PhotoMechanic crops: `$val / 655.36`, printed as a percentage
    RawCrop,
    /// FotoStation rotation: degrees CCW * 100, read as degrees CW
    Rotation,
    /// `-$val / 100`
    CropRotation,
    Lookup(&'static [&'static str]),
    /// a whole FotoStation record
    Image,
}

struct Field {
    table: Table,
    /// the PhotoMechanic dataset, the FotoStation word index, or the
    /// FotoStation record of an image
    id: u8,
    name: &'static str,
    conv: Conv,
}

const COLOR_CLASSES: &[&str] = &[
    "0 (None)",
    "1 (Winner)",
    "2 (Winner alt)",
    "3 (Superior)",
    "4 (Superior alt)",
    "5 (Typical)",
    "6 (Typical alt)",
    "7 (Extras)",
    "8 (Trash)",
];

const fn field(table: Table, id: u8, name: &'static str, conv: Conv) -> Field {
    Field {
        table,
        id,
        name,
        conv,
    }
}

const FIELDS: &[Field] = {
    use Conv::*;
    use Table::*;
    &[
        field(FotoStation, 0, "OriginalImageWidth", Plain),
        field(FotoStation, 1, "OriginalImageHeight", Plain),
        field(FotoStation, 2, "ColorPlanes", Plain),
        field(FotoStation, 3, "XYResolution", Thousandths),
        field(FotoStation, 4, "Rotation", Rotation),
        field(FotoStation, 6, "CropLeft", Percent),
        field(FotoStation, 7, "CropTop", Percent),
        field(FotoStation, 8, "CropRight", Percent),
        field(FotoStation, 9, "CropBottom", Percent),
        field(FotoStation, 11, "CropRotation", CropRotation),
        field(FotoStation, 3, "ThumbnailImage", Image),
        field(FotoStation, 4, "PreviewImage", Image),
        field(PhotoMechanic, 209, "RawCropLeft", RawCrop),
        field(PhotoMechanic, 210, "RawCropTop", RawCrop),
        field(PhotoMechanic, 211, "RawCropRight", RawCrop),
        field(PhotoMechanic, 212, "RawCropBottom", RawCrop),
        field(PhotoMechanic, 213, "ConstrainedCropWidth", Plain),
        field(PhotoMechanic, 214, "ConstrainedCropHeight", Plain),
        field(PhotoMechanic, 215, "FrameNum", Plain),
        field(
            PhotoMechanic,
            216,
            "Rotation",
            Lookup(&["0", "90", "180", "270"]),
        ),
        field(PhotoMechanic, 217, "CropLeft", Plain),
        field(PhotoMechanic, 218, "CropTop", Plain),
        field(PhotoMechanic, 219, "CropRight", Plain),
        field(PhotoMechanic, 220, "CropBottom", Plain),
        field(PhotoMechanic, 221, "Tagged", Lookup(&["No", "Yes"])),
        field(PhotoMechanic, 222, "ColorClass", Lookup(COLOR_CLASSES)),
        field(PhotoMechanic, 223, "Rating", Plain),
        field(PhotoMechanic, 236, "PreviewCropLeft", RawCrop),
        field(PhotoMechanic, 237, "PreviewCropTop", RawCrop),
        field(PhotoMechanic, 238, "PreviewCropRight", RawCrop),
        field(PhotoMechanic, 239, "PreviewCropBottom", RawCrop),
    ]
};

/// The trailer groups the reference deletes as a whole.
const DELETABLE: [Group; 4] = [
    Group::Afcp,
    Group::FotoStation,
    Group::PhotoMechanic,
    Group::Vivo,
];

fn table_of(group: Option<Group>) -> Option<Option<Table>> {
    match group {
        None => Some(None),
        Some(Group::FotoStation) => Some(Some(Table::FotoStation)),
        Some(Group::PhotoMechanic) => Some(Some(Table::PhotoMechanic)),
        Some(_) => None,
    }
}

fn fields(selector: &TagSelector) -> impl Iterator<Item = &'static Field> + '_ {
    let table = table_of(selector.group);
    FIELDS.iter().filter(move |field| {
        table.is_some_and(|table| table.is_none_or(|table| table == field.table))
            && field.name.eq_ignore_ascii_case(&selector.name)
    })
}

/// Whether the selector names a soft-edit tag of either trailer.
pub(in crate::formats) fn writes(selector: &TagSelector) -> bool {
    fields(selector).next().is_some()
}

fn deletes(edit: &Edit) -> Option<Group> {
    match edit {
        Edit::Remove(selector) if selector.name.eq_ignore_ascii_case("All") => {
            selector.group.filter(|group| DELETABLE.contains(group))
        }
        _ => None,
    }
}

/// Whether an edit goes to these trailers: a soft-edit tag, or the
/// removal of a whole trailer group.
pub(in crate::formats) fn takes(edit: &Edit) -> bool {
    deletes(edit).is_some() || edit.selector().is_some_and(writes)
}

/// The reference's ValueConv of a stored integer.
fn value_conv(conv: Conv, raw: f64) -> f64 {
    match conv {
        Conv::Thousandths | Conv::Percent => raw / 1000.0,
        Conv::RawCrop => raw / 655.36,
        Conv::Rotation if raw == 0.0 => 0.0,
        Conv::Rotation => 360.0 - raw / 100.0,
        Conv::CropRotation => -raw / 100.0,
        _ => raw,
    }
}

/// A value through the inverse value conversion and the table's check, as
/// the four stored bytes.
fn stored(field: &Field, text: &str) -> Result<Vec<u8>, &'static str> {
    let raw = match field.conv {
        Conv::Plain | Conv::Lookup(_) | Conv::Image => text.to_owned(),
        conv => {
            if !crate::number::is_float(text) {
                return Err("Not a number");
            }
            let value: f64 = text.parse().map_err(|_| "Not a number")?;
            crate::number::perl(match conv {
                Conv::Thousandths | Conv::Percent => value * 1000.0,
                Conv::RawCrop => (value * 655.36 + 0.5).trunc(),
                Conv::Rotation if value == 0.0 => 0.0,
                Conv::Rotation => (360.0 - value) * 100.0,
                _ => -value * 100.0,
            })
        }
    };
    if field.table == Table::FotoStation {
        let checked = check_value(&raw, "int32s", 1)?;
        let number: i32 = checked.parse().map_err(|_| "Not an integer")?;
        return Ok(number.to_be_bytes().to_vec());
    }
    // the reference's `CheckIPTC` for a 4-byte integer
    let number = if is_int(&raw) {
        raw.parse::<i128>()
            .map_err(|_| "Value too large for 4-byte format")?
    } else {
        i128::from(hex(&raw).ok_or("Not an integer")?)
    };
    let number = u32::try_from(number).map_err(|_| "Value too large for 4-byte format")?;
    Ok(number.to_be_bytes().to_vec())
}

/// A written value: text through the inverse print conversion first.
fn convert(field: &Field, value: &Value) -> Result<Vec<u8>, &'static str> {
    if let Conv::Image = field.conv {
        return match value {
            Value::Bytes(bytes) => Ok(bytes.clone()),
            Value::Text(text) => Ok(text.clone().into_bytes()),
            _ => Err("expected binary data"),
        };
    }
    let text = match value {
        Value::Text(text) => match field.conv {
            Conv::Lookup(labels) => match text
                .trim_end()
                .strip_prefix("Unknown (")
                .and_then(|raw| raw.strip_suffix(')'))
            {
                Some(raw) => raw.to_owned(),
                None => iptc::label_index(labels.iter().copied(), text)
                    .ok_or("not in PrintConv")?
                    .to_string(),
            },
            Conv::Percent | Conv::RawCrop => text.replace([' ', '%'], ""),
            _ => text.clone(),
        },
        Value::Unsigned(_) | Value::Signed(_) | Value::Float(_) => value.to_string(),
        _ => return Err("expected a number"),
    };
    stored(field, &text)
}

/// The edits of one tag folded like the reference's new-value hash.
struct NewValue {
    field: &'static Field,
    /// the value to write; none removes the tag
    value: Option<Vec<u8>>,
    /// stored values the existing one must equal to be replaced (`-=`)
    del: Vec<Vec<u8>>,
    shift: Option<f64>,
    /// a qualified name creates its tag; an unqualified one only edits it
    qualified: bool,
    edits: Vec<usize>,
    applied: Cell<bool>,
}

impl NewValue {
    fn creating(&self) -> bool {
        self.qualified && self.value.is_some() && self.shift.is_none() && self.del.is_empty()
    }

    /// The value replacing `old`: `Some(None)` removes it, `None` keeps it.
    fn replace(&self, old: &[u8]) -> Option<Option<Vec<u8>>> {
        if let Some(delta) = self.shift {
            let raw = f64::from(i32::from_be_bytes(old.try_into().ok()?));
            let shifted = crate::number::perl(value_conv(self.field.conv, raw) + delta);
            let new = stored(self.field, &shifted).ok()?;
            return (new != old).then_some(Some(new));
        }
        if !self.del.is_empty() && !self.del.iter().any(|gone| gone == old) {
            return None;
        }
        Some(self.value.clone())
    }
}

/// One edit of one tag, converted to stored values.
enum Change {
    Remove,
    Set(Vec<u8>),
    Delete(Vec<u8>),
    Shift(f64),
}

/// The soft-edit tags and trailer deletions of a write.
#[derive(Default)]
pub(in crate::formats) struct Plan {
    values: Vec<NewValue>,
    delete: Vec<(Group, usize)>,
    deleted: Vec<Cell<bool>>,
    count: usize,
}

fn invalid(selector: &TagSelector, reason: &'static str) -> Error {
    Error::InvalidValue {
        tag: selector.clone(),
        reason,
    }
}

/// Folds the edits like the reference's `SetNewValue`. A `secondary` edit
/// names a tag another family writes first; a value these tables cannot
/// store skips their copy instead of failing the write.
pub(in crate::formats) fn plan(edits: &[&Edit], secondary: &[bool]) -> Result<Plan, Error> {
    let mut plan = Plan {
        count: edits.len(),
        ..Plan::default()
    };
    for (index, edit) in edits.iter().enumerate() {
        if let Some(group) = deletes(edit) {
            plan.delete.push((group, index));
            plan.deleted.push(Cell::new(false));
            continue;
        }
        let selector = edit.selector().expect("soft edits name a tag");
        for field in fields(selector) {
            let change = match edit {
                Edit::Remove(_) => Ok(Change::Remove),
                Edit::Set(_, value) => convert(field, value).map(Change::Set),
                Edit::RemoveItems(_, value) => convert(field, value).map(Change::Delete),
                Edit::AddItems(_, value) => match (field.conv, value) {
                    (Conv::Image, _) => Err("Can't shift binary data"),
                    (_, Value::Unsigned(_) | Value::Signed(_) | Value::Float(_)) => {
                        Ok(Change::Shift(value.to_string().parse().unwrap_or(0.0)))
                    }
                    (_, Value::Text(text)) if crate::number::is_float(text) => {
                        Ok(Change::Shift(text.parse().unwrap_or(0.0)))
                    }
                    _ => Err("the shift value is not a number"),
                },
                Edit::ClearExif | Edit::ClearAll | Edit::ClearExcept(_) => {
                    unreachable!("names no tag")
                }
            };
            let change = match change {
                Err(_) if secondary[index] => continue,
                Err(reason) => return Err(invalid(selector, reason)),
                Ok(change) => change,
            };
            let at = match plan
                .values
                .iter()
                .position(|value| std::ptr::eq(value.field, field))
            {
                Some(at) => at,
                None => {
                    plan.values.push(NewValue {
                        field,
                        value: None,
                        del: Vec::new(),
                        shift: None,
                        qualified: false,
                        edits: Vec::new(),
                        applied: Cell::new(false),
                    });
                    plan.values.len() - 1
                }
            };
            let new = &mut plan.values[at];
            new.edits.push(index);
            new.qualified |= selector.group.is_some();
            match change {
                Change::Remove => {
                    new.value = None;
                    new.del.clear();
                    new.shift = None;
                }
                Change::Set(value) => new.value = Some(value),
                Change::Delete(value) => new.del.push(value),
                Change::Shift(delta) => new.shift = Some(delta),
            }
        }
    }
    plan.values.sort_by_key(|value| value.field.id);
    Ok(plan)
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
        for ((_, index), deleted) in self.delete.iter().zip(&self.deleted) {
            applied[*index] |= deleted.get();
        }
        applied
    }

    /// Whether a trailer of the group goes.
    pub(super) fn deleting(&self, group: Group) -> bool {
        self.delete.iter().any(|(deleted, _)| *deleted == group)
    }

    /// Whether a trailer of the group goes, which marks its edit applied.
    pub(super) fn delete(&self, group: Group) -> bool {
        let mut found = false;
        for ((deleted, _), cell) in self.delete.iter().zip(&self.deleted) {
            if *deleted == group {
                cell.set(true);
                found = true;
            }
        }
        found
    }

    /// Whether the edits reach a table, which the reference then rewrites.
    pub(super) fn touches(&self, table: Table) -> bool {
        self.values.iter().any(|value| value.field.table == table)
    }

    fn of(&self, table: Table) -> impl Iterator<Item = &NewValue> {
        self.values
            .iter()
            .filter(move |value| value.field.table == table)
    }

    /// The FotoStation soft-edit words, edited in place: the reference
    /// neither adds nor removes them.
    pub(super) fn soft_edit(&self, record: &[u8]) -> Vec<u8> {
        let mut out = record.to_vec();
        for new in self.of(Table::FotoStation) {
            if let Conv::Image = new.field.conv {
                continue;
            }
            let at = usize::from(new.field.id) * 4;
            let Some(old) = record.get(at..at + 4) else {
                continue;
            };
            if let Some(Some(value)) = new.replace(old) {
                out[at..at + 4].copy_from_slice(&value);
                new.applied.set(true);
            }
        }
        out
    }

    /// A FotoStation image record: replaced, or emptied when removed.
    pub(super) fn image(&self, record: u16) -> Option<Vec<u8>> {
        let new = self.of(Table::FotoStation).find(|new| {
            matches!(new.field.conv, Conv::Image) && u16::from(new.field.id) == record
        })?;
        if new.shift.is_some() || !new.del.is_empty() {
            return None;
        }
        new.applied.set(true);
        Some(new.value.clone().unwrap_or_default())
    }

    /// Rewrites the IPTC-format PhotoMechanic data the way `WriteIPTC`
    /// does with the PhotoMechanic table: record 2 alone, no mandatory
    /// datasets, replaced datasets in place and new ones at the end of the
    /// record. The result is padded to 2 kB, as the reference pads it.
    pub(super) fn photo_mechanic(&self, data: &[u8]) -> Result<Vec<u8>, Error> {
        let (datasets, warning) = iptc::fields(data);
        if warning.is_some() {
            return Err(Error::UnsafeRewrite("a malformed PhotoMechanic trailer"));
        }
        let mut out = Vec::with_capacity(0x800);
        let mut written = Vec::new();
        let mut found = Vec::new();
        let mut pending = true;
        let mut changed = false;
        let write = |out: &mut Vec<u8>, id: u8, value: &[u8]| {
            out.extend([0x1c, 2, id]);
            out.extend(u16::try_from(value.len()).unwrap_or(4).to_be_bytes());
            out.extend_from_slice(value);
        };
        for dataset in datasets.iter().map(Some).chain([None]) {
            if pending && dataset.is_none_or(|dataset| dataset.record > 2) {
                pending = false;
                for new in self.of(Table::PhotoMechanic) {
                    let id = new.field.id;
                    if !found.contains(&id)
                        && !written.contains(&id)
                        && new.creating()
                        && let Some(value) = &new.value
                    {
                        write(&mut out, id, value);
                        written.push(id);
                        new.applied.set(true);
                        changed = true;
                    }
                }
            }
            let Some(dataset) = dataset else { break };
            if dataset.record == 2 {
                found.push(dataset.id);
                if let Some(new) = self
                    .of(Table::PhotoMechanic)
                    .find(|new| new.field.id == dataset.id)
                    && let Some(replacement) = new.replace(dataset.data)
                {
                    new.applied.set(true);
                    changed = true;
                    if let Some(value) = replacement
                        && !written.contains(&dataset.id)
                    {
                        write(&mut out, dataset.id, &value);
                        written.push(dataset.id);
                    }
                    continue;
                }
            }
            out.extend_from_slice(dataset.raw);
        }
        if !changed {
            let mut unchanged = data.to_vec();
            let size = u32::try_from(unchanged.len())
                .map_err(|_| Error::LimitExceeded("PhotoMechanic trailer bytes"))?;
            unchanged.extend(size.to_be_bytes());
            unchanged.extend(b"cbipcbbl");
            return Ok(unchanged);
        }
        // alignment: PhotoMechanic.pm pads rewritten trailers to 2 KiB unless
        // Compact=NoPadding is set.
        if out.len() < 0x800 {
            out.resize(0x800, 0);
        }
        let size = u32::try_from(out.len())
            .map_err(|_| Error::LimitExceeded("PhotoMechanic trailer bytes"))?;
        out.extend(size.to_be_bytes());
        out.extend(b"cbipcbbl");
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(group: Option<Group>, name: &str) -> TagSelector {
        match group {
            Some(group) => TagSelector::qualified(group, name),
            None => TagSelector::named(name),
        }
    }

    #[test]
    fn converts_print_and_value_forms() {
        let field = |table, name| {
            fields(&named(Some(table), name))
                .next()
                .expect("a soft-edit tag")
        };
        let photo = |name| field(Group::PhotoMechanic, name);
        let foto = |name| field(Group::FotoStation, name);
        assert_eq!(
            convert(photo("ColorClass"), &"2".into()),
            Ok(vec![0, 0, 0, 2])
        );
        assert_eq!(
            convert(photo("Tagged"), &"Yes".into()),
            Ok(vec![0, 0, 0, 1])
        );
        assert_eq!(
            convert(photo("Tagged"), &"1".into()),
            Err("not in PrintConv")
        );
        assert_eq!(
            convert(photo("RawCropLeft"), &"10%".into()),
            Ok(0x199a_u32.to_be_bytes().to_vec())
        );
        assert_eq!(
            convert(photo("CropLeft"), &"7.5".into()),
            Err("Not an integer")
        );
        assert_eq!(
            convert(photo("CropLeft"), &"-1".into()),
            Err("Value too large for 4-byte format")
        );
        assert_eq!(
            convert(foto("CropLeft"), &"18.4225".into()),
            Ok(18423_i32.to_be_bytes().to_vec())
        );
        assert_eq!(
            convert(foto("Rotation"), &Value::Unsigned(90)),
            Ok(27000_i32.to_be_bytes().to_vec())
        );
        assert_eq!(
            convert(foto("CropRotation"), &"3".into()),
            Ok((-300_i32).to_be_bytes().to_vec())
        );
    }
}
