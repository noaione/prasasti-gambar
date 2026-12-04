//! Camera maker notes. Each vendor folder holds hand-written helpers and a
//! `tables.rs` generated from the reference by `tools/gen_makernotes.py`;
//! this module holds what the generated code reads and writes with.

mod canon;
mod convert;
mod detect;

use std::fmt::Display;

use crate::exif::Kind;
use crate::{ByteOrder, Group, Metadata, Rational, ReadOptions, Tag, Value};
use detect::Table;

/// Reads a maker note. `data` is the MakerNote field, `at` its offset in
/// the TIFF block, `tiff` the TIFF block's offset in the file and `camera`
/// the IFD0 Make and Model.
pub(crate) fn extract(
    data: &[u8],
    at: u64,
    tiff: u64,
    order: ByteOrder,
    camera: &[String; 2],
    output: &mut Metadata,
    options: &ReadOptions,
) {
    let [make, model] = camera;
    let Some(note) = detect::detect(data, make, model) else {
        return;
    };
    let Some(layout) = note.locate(data, at, tiff, order) else {
        return;
    };
    // shortcut: only Canon has readers; other vendors are detected and
    // skipped, add each with its generated tables
    // shortcut: FixBase, FixOffsets, EntryBased and Validate are not applied,
    // add them with the vendors that need them
    if note.table == Some(Table::CanonMain) {
        let mut tags = Tags::new(output, "Canon", options.unknown_tags);
        canon::read(data, at, &layout, model, &mut tags);
    }
}

/// Where a vendor's maker note starts, from the reference's MakerNotes list.
pub(super) struct Note {
    pub table: Option<Table>,
    /// The IFD's offset in the note.
    pub start: usize,
    pub base: Base,
    pub order: Order,
    /// A note offset holding a 32-bit offset from `start` to the IFD.
    pub offset_pt: Option<usize>,
}

/// What a maker note's value offsets count from.
pub(super) enum Base {
    /// The TIFF block, as EXIF offsets do.
    Parent,
    /// The IFD start plus this many bytes.
    Start(i64),
    /// A fixed TIFF block offset.
    Fixed(i64),
    /// The start of the file.
    File,
}

pub(super) enum Order {
    Parent,
    Little,
    Big,
    /// The EXIF order, unless the IFD's entry count reads better swapped.
    Guess,
}

/// A located maker-note IFD: its start in the note, the TIFF offset its
/// value offsets count from and its byte order.
pub(super) struct Layout {
    pub start: usize,
    pub base: i64,
    pub order: ByteOrder,
}

impl Note {
    fn locate(&self, data: &[u8], at: u64, tiff: u64, exif: ByteOrder) -> Option<Layout> {
        let other = match exif {
            ByteOrder::Little => ByteOrder::Big,
            ByteOrder::Big => ByteOrder::Little,
        };
        let order = match self.order {
            Order::Parent => exif,
            Order::Little => ByteOrder::Little,
            Order::Big => ByteOrder::Big,
            Order::Guess => {
                let count = exif.u16(data.get(self.start..self.start + 2)?);
                // a count this large is more likely the other order
                if count & 0xff00 != 0 && count >> 8 > count & 0xff {
                    other
                } else {
                    exif
                }
            }
        };
        let note = i64::try_from(at).ok()?;
        let base = match self.base {
            Base::Parent => 0,
            Base::Start(delta) => note + self.start as i64 + delta,
            Base::Fixed(offset) => offset,
            Base::File => -i64::try_from(tiff).ok()?,
        };
        let mut start = self.start;
        if let Some(pointer) = self.offset_pt {
            let offset = order.u32(data.get(pointer..pointer + 4)?);
            start = start.checked_add(usize::try_from(offset).ok()?)?;
        }
        (start + 2 <= data.len()).then_some(Layout { start, base, order })
    }
}

/// The maker note moved from offset `from` to `to` of a rewritten TIFF
/// block, or `None` when this vendor's note cannot move. A Canon note keeps
/// its layout: its offsets count from the TIFF header, so each out-of-line
/// value shifts with the block, and the footer the reference writes after
/// it points at the new start.
pub(crate) fn relocate(
    data: &[u8],
    from: u64,
    to: u64,
    order: ByteOrder,
    make: &str,
) -> Option<Vec<u8>> {
    if !make.starts_with("Canon") {
        return None;
    }
    let mut note = data.to_vec();
    // a footer from an earlier write points at the old start
    let footer = |at: u64| -> Option<Vec<u8>> {
        let marker = match order {
            ByteOrder::Little => b"II\x2a\0",
            ByteOrder::Big => b"MM\0\x2a",
        };
        Some([marker.as_slice(), &order.put32(u32::try_from(at).ok()?)].concat())
    };
    if note.ends_with(&footer(from)?) {
        note.truncate(note.len() - 8);
    }
    let count = usize::from(order.u16(note.get(..2)?));
    for index in 0..count {
        let raw = 2 + 12 * index;
        let field = note.get(raw..raw + 12)?;
        let size = usize::try_from(order.u32(&field[4..]))
            .ok()?
            .checked_mul(Kind::from_id(order.u16(&field[2..]))?.width())?;
        if size <= 4 {
            continue;
        }
        let offset = u64::from(order.u32(&field[8..]));
        // a value outside the note would not move with it
        let start = offset.checked_sub(from)?;
        if start.checked_add(size as u64)? > note.len() as u64 {
            return None;
        }
        let moved = u32::try_from(start.checked_add(to)?).ok()?;
        note[raw + 8..raw + 12].copy_from_slice(&order.put32(moved));
    }
    note.extend(footer(to)?);
    Some(note)
}

/// Typed reads from a block of maker-note bytes. Each returns `None` past
/// the end, which skips the tag as the reference does.
#[derive(Clone, Copy)]
pub(super) struct Block<'a> {
    data: &'a [u8],
    order: ByteOrder,
}

impl<'a> Block<'a> {
    pub fn new(data: &'a [u8], order: ByteOrder) -> Self {
        Self { data, order }
    }

    pub fn len(&self) -> usize {
        self.data.len()
    }

    fn at<const N: usize>(&self, at: usize) -> Option<&'a [u8; N]> {
        self.data.get(at..at.checked_add(N)?)?.try_into().ok()
    }

    pub fn u8(&self, at: usize) -> Option<i64> {
        self.at::<1>(at).map(|[byte]| (*byte).into())
    }

    pub fn i8(&self, at: usize) -> Option<i64> {
        self.at::<1>(at).map(|[byte]| (*byte as i8).into())
    }

    pub fn u16(&self, at: usize) -> Option<i64> {
        self.at::<2>(at).map(|bytes| self.order.u16(bytes).into())
    }

    pub fn i16(&self, at: usize) -> Option<i64> {
        self.at::<2>(at)
            .map(|bytes| (self.order.u16(bytes) as i16).into())
    }

    /// int16u with its bytes in the other order.
    pub fn u16_rev(&self, at: usize) -> Option<i64> {
        self.at::<2>(at)
            .map(|&[a, b]| self.order.u16(&[b, a]).into())
    }

    pub fn u32(&self, at: usize) -> Option<i64> {
        self.at::<4>(at).map(|bytes| self.order.u32(bytes).into())
    }

    pub fn i32(&self, at: usize) -> Option<i64> {
        self.at::<4>(at)
            .map(|bytes| (self.order.u32(bytes) as i32).into())
    }

    pub fn rational32u(&self, at: usize) -> Option<Rational> {
        Some(Rational::new(self.u16(at)?, self.u16(at + 2)?))
    }

    pub fn rational64s(&self, at: usize) -> Option<Rational> {
        Some(Rational::new(self.i32(at)?, self.i32(at + 4)?))
    }

    /// `count` values of `width` bytes each.
    pub fn values<T>(
        &self,
        at: usize,
        count: usize,
        width: usize,
        read: fn(&Self, usize) -> Option<T>,
    ) -> Option<Vec<T>> {
        (0..count)
            .map(|index| read(self, at + index * width))
            .collect()
    }

    /// A string of `len` bytes, up to its first NUL.
    pub fn text(&self, at: usize, len: usize) -> Option<String> {
        let bytes = self.bytes(at, len)?;
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        Some(String::from_utf8_lossy(&bytes[..end]).into_owned())
    }

    pub fn bytes(&self, at: usize, len: usize) -> Option<&'a [u8]> {
        self.data.get(at..at.checked_add(len)?)
    }

    /// The bytes from `at` to the end, for subdirectories and conditions.
    pub fn rest(&self, at: usize) -> Block<'a> {
        Self::new(self.data.get(at..).unwrap_or_default(), self.order)
    }

    pub fn data(&self) -> &'a [u8] {
        self.data
    }
}

/// One maker-note IFD entry.
pub(super) struct Entry<'a> {
    pub id: u16,
    kind: Kind,
    pub count: usize,
    pub block: Block<'a>,
}

impl Entry<'_> {
    /// The value as its TIFF type decodes it.
    pub fn value(&self) -> Value {
        self.kind.decode(self.block.data, self.block.order)
    }

    pub fn int(&self) -> Option<i64> {
        int(&self.value())
    }
}

/// The entries of the IFD `layout` locates in `data`, the maker note at
/// TIFF offset `at`.
pub(super) fn entries<'a>(data: &'a [u8], at: u64, layout: &Layout) -> Vec<Entry<'a>> {
    let order = layout.order;
    let ifd = data.get(layout.start..).unwrap_or_default();
    let Some(count) = ifd.get(..2).map(|bytes| usize::from(order.u16(bytes))) else {
        return Vec::new();
    };
    let fields = ifd.get(2..2 + count * 12).unwrap_or_default();
    // where offset 0 lands in `data`
    let origin = layout.base - at as i64;
    fields
        .as_chunks::<12>()
        .0
        .iter()
        .filter_map(|raw| {
            let kind = Kind::from_id(order.u16(&raw[2..]))?;
            let count = usize::try_from(order.u32(&raw[4..])).ok()?;
            let size = count.checked_mul(kind.width())?;
            let value = if size <= 4 {
                &raw[8..8 + size]
            } else {
                // shortcut: values outside the maker note are skipped, read
                // them through the TIFF block when a file points there
                let start = usize::try_from(i64::from(order.u32(&raw[8..])) + origin).ok()?;
                data.get(start..start.checked_add(size)?)?
            };
            Some(Entry {
                id: order.u16(raw),
                kind,
                count,
                block: Block::new(value, order),
            })
        })
        .collect()
}

/// Adds the tags of one vendor group.
pub(super) struct Tags<'a> {
    output: &'a mut Metadata,
    group: &'static str,
    pub unknown: bool,
}

impl<'a> Tags<'a> {
    pub fn new(output: &'a mut Metadata, group: &'static str, unknown: bool) -> Self {
        Self {
            output,
            group,
            unknown,
        }
    }

    pub fn add(&mut self, name: &str, raw: impl Into<Value>) -> &mut Tag {
        let mut tag = Tag::new(Group::MakerNotes, name, raw.into());
        tag.location = Some(self.group.into());
        self.output.tags.push(tag);
        self.output.tags.last_mut().expect("just pushed")
    }

    /// An entry without a known tag, listed only when unknown tags are asked for.
    pub fn unknown(&mut self, entry: &Entry) {
        if self.unknown {
            let name = format!("{}_0x{:04x}", self.group, entry.id);
            self.add(&name, entry.value());
        }
    }
}

impl Tag {
    pub(super) fn set_value(&mut self, value: impl Into<Value>) -> &mut Self {
        self.converted = Some(value.into());
        self
    }

    pub(super) fn set_print(&mut self, printed: impl Into<String>) -> &mut Self {
        self.display = Some(printed.into());
        self
    }
}

/// A lookup result, or the reference's `Unknown (value)`.
pub(super) fn label(found: Option<&str>, value: impl Display) -> String {
    found.map_or_else(|| format!("Unknown ({value})"), str::to_owned)
}

/// [`label`] for tables the reference prints in hex.
pub(super) fn label_hex(found: Option<&str>, value: i64) -> String {
    found.map_or_else(|| format!("Unknown (0x{value:x})"), str::to_owned)
}

/// A float the reference would use as an integer lookup key.
pub(super) fn whole(value: f64) -> Option<i64> {
    (value.fract() == 0.0).then_some(value as i64)
}

/// An IFD entry's integer value.
pub(super) fn int(value: &Value) -> Option<i64> {
    match value {
        Value::Unsigned(value) => i64::try_from(*value).ok(),
        Value::Signed(value) => Some(*value),
        _ => None,
    }
}

/// Names of the set bits, `[n]` for unnamed ones, or `(none)`.
pub(super) fn bits(value: i64, names: &[(u32, &str)]) -> String {
    let set: Vec<String> = (0..32)
        .filter(|bit| value >> bit & 1 != 0)
        .map(|bit| {
            names
                .iter()
                .find(|(known, _)| *known == bit)
                .map_or_else(|| format!("[{bit}]"), |(_, name)| (*name).to_owned())
        })
        .collect();
    if set.is_empty() {
        "(none)".into()
    } else {
        set.join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One int16u[4] entry whose value sits after the IFD, at `from + 18`.
    fn note(from: u32) -> Vec<u8> {
        let order = ByteOrder::Little;
        let mut note = [order.put16(1).as_slice(), &order.put16(1), &order.put16(3)].concat();
        note.extend(order.put32(4));
        note.extend(order.put32(from + 18));
        note.extend([0; 4]);
        note.extend([1, 0, 2, 0, 3, 0, 4, 0]);
        note
    }

    #[test]
    fn relocates_canon_offsets_and_footer() {
        let order = ByteOrder::Little;
        let moved = relocate(&note(100), 100, 136, order, "Canon").unwrap();
        assert_eq!(order.u32(&moved[10..]), 154);
        assert_eq!(&moved[26..], b"II\x2a\0\x88\0\0\0");
        // moving again replaces the footer instead of adding one
        let again = relocate(&moved, 136, 140, order, "Canon").unwrap();
        assert_eq!(again.len(), moved.len());
        assert_eq!(order.u32(&again[10..]), 158);
        assert_eq!(&again[30..], &order.put32(140));
    }

    #[test]
    fn locates_notes_like_the_reference() {
        let camera = |make: &str| [make.to_owned(), String::new()];
        let little = ByteOrder::Little;
        // a Nikon note carries a big-endian TIFF header at 10, its IFD at 18
        let mut nikon = b"Nikon\0\x02\x10\0\0MM\0\x2a\0\0\0\x08\0\x01".to_vec();
        nikon.resize(40, 0);
        let note = detect::detect(&nikon, "NIKON CORPORATION", "").unwrap();
        assert_eq!(note.table, Some(Table::NikonMain));
        let layout = note.locate(&nikon, 100, 12, little).unwrap();
        assert_eq!((layout.start, layout.base), (18, 110));
        assert!(matches!(layout.order, ByteOrder::Big));
        // FujiFilm points at its IFD with a little-endian offset at 8
        let mut fuji = b"FUJIFILM\x0c\0\0\0\x01\0".to_vec();
        fuji.resize(40, 0);
        let note = detect::detect(&fuji, "FUJIFILM", "").unwrap();
        let layout = note.locate(&fuji, 100, 12, ByteOrder::Big).unwrap();
        assert_eq!((layout.start, layout.base), (12, 100));
        // a Canon note keeps the EXIF order and offsets
        let note = detect::detect(&note_bytes(), &camera("Canon")[0], "").unwrap();
        let layout = note.locate(&note_bytes(), 100, 12, little).unwrap();
        assert_eq!((layout.start, layout.base), (0, 0));
        assert!(matches!(layout.order, ByteOrder::Little));
        assert!(
            detect::detect(b"\0\0", "Nobody", "")
                .is_some_and(|note| note.table == Some(Table::UnknownMain))
        );
    }

    fn note_bytes() -> Vec<u8> {
        note(100)
    }

    #[test]
    fn refuses_what_cannot_move() {
        let order = ByteOrder::Little;
        assert!(relocate(&note(100), 100, 136, order, "NIKON").is_none());
        // a value before the note would stay where it is
        assert!(relocate(&note(50), 100, 136, order, "Canon").is_none());
    }
}
