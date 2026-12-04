//! Camera maker notes. Each vendor folder holds hand-written helpers and a
//! `tables.rs` generated from the reference by `tools/gen_makernotes.py`;
//! this module holds what the generated code reads and writes with.

mod canon;
mod convert;

use std::fmt::Display;

use crate::exif::Kind;
use crate::{ByteOrder, Group, Metadata, Rational, ReadOptions, Tag, Value};

/// Reads a maker note. `data` is the MakerNote field and `at` its offset in
/// the TIFF block, which the vendor's own offsets are relative to.
pub(crate) fn extract(
    data: &[u8],
    at: u64,
    order: ByteOrder,
    make: &str,
    model: &str,
    output: &mut Metadata,
    options: &ReadOptions,
) {
    // shortcut: only Canon notes are read and their byte order is the EXIF
    // one, add the reference's MakerNotes.pm detection per vendor
    if make.starts_with("Canon") {
        let mut tags = Tags::new(output, "Canon", options.unknown_tags);
        canon::read(data, at, order, model, &mut tags);
    }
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

/// The entries of an IFD at the start of `data`, whose offsets count from
/// `at` bytes before it.
pub(super) fn entries(data: &[u8], at: u64, order: ByteOrder) -> Vec<Entry<'_>> {
    let Some(count) = data.get(..2).map(|bytes| usize::from(order.u16(bytes))) else {
        return Vec::new();
    };
    let fields = data.get(2..2 + count * 12).unwrap_or_default();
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
                let offset = u64::from(order.u32(&raw[8..])).checked_sub(at)?;
                let start = usize::try_from(offset).ok()?;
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
