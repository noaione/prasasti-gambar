//! Where a maker note's IFD starts and what its value offsets count from,
//! as the reference's MakerNotes.pm and its FixBase work it out.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use regex::Regex;

use super::Parent;
use super::detect::Table;
use crate::ByteOrder;

/// One entry of the reference's MakerNotes list.
pub(crate) struct Note {
    pub table: Option<Table>,
    /// The IFD's offset in the note.
    pub start: usize,
    pub base: Base,
    pub order: Order,
    /// A note offset holding a 32-bit offset from `start` to the IFD.
    pub offset_pt: Option<usize>,
    /// The reference's FixBase: 1 moves the base to fit the values, 2 also
    /// accepts any gap up to 24 bytes.
    pub fix_base: u8,
    /// Whether the entry gives its own base or offset fix, which keeps the
    /// base where it is.
    pub keep_base: bool,
    /// Offsets count from each entry.
    pub entry_based: bool,
}

/// What a maker note's value offsets count from.
pub(crate) enum Base {
    /// The TIFF block, as EXIF offsets do.
    Parent,
    /// The IFD start plus this many bytes.
    Start(i64),
    /// A fixed TIFF block offset.
    Fixed(i64),
    /// The start of the file.
    File,
}

pub(crate) enum Order {
    Parent,
    Little,
    Big,
    /// The EXIF order, unless the IFD's entry count reads better swapped.
    Guess,
    /// Scan the first 32 bytes for a TIFF header or IFD.
    Scan,
}

/// A located maker-note IFD.
#[derive(Clone, Copy)]
pub(crate) struct Layout<'a> {
    /// The IFD's offset in the note.
    pub start: usize,
    /// The TIFF block offset that value offsets count from.
    pub base: i64,
    pub order: ByteOrder,
    /// The TIFF block's offset in the file, which offset tags add.
    pub file: i64,
    /// Offsets count from the entry they are in.
    pub entry_based: bool,
    /// The TIFF block, for values outside the note.
    pub block: Option<super::TiffBytes<'a>>,
    /// The reference's TIFF_TYPE: the TIFF file's type, empty elsewhere.
    pub tiff_type: &'static str,
    /// IFD0 Software.
    pub software: &'a str,
}

pub(super) fn guess_order(data: &[u8], order: ByteOrder) -> Option<ByteOrder> {
    let count = order.u16(data.get(..2)?);
    // A count this large is more likely the other order.
    Some(if count >> 8 > count & 0xff {
        match order {
            ByteOrder::Little => ByteOrder::Big,
            ByteOrder::Big => ByteOrder::Little,
        }
    } else {
        order
    })
}

/// LocateIFD handles maker notes with variable headers and byte order.
fn scan_ifd(data: &[u8], parent_order: ByteOrder) -> Option<(usize, ByteOrder, Option<usize>)> {
    for start in (0..=32).step_by(2) {
        let candidate = data.get(start..)?;
        if candidate.len() < 14 {
            break;
        }
        let header_order = match &candidate[..4] {
            b"II\x2a\0" => Some(ByteOrder::Little),
            b"MM\0\x2a" => Some(ByteOrder::Big),
            _ => None,
        };
        if let Some(order) = header_order {
            let pointer = usize::try_from(order.u32(&candidate[4..8])).ok()?;
            if (8..=candidate.len() - 14).contains(&pointer) {
                return Some((start + pointer, order, Some(start)));
            }
        }
        let order = guess_order(candidate, parent_order)?;
        let count = usize::from(order.u16(candidate));
        if !(1..=255).contains(&count) {
            continue;
        }
        let end = 2 + count * 12;
        let Some(fields) = candidate.get(2..end) else {
            continue;
        };
        if candidate.len() - end < 4 && (candidate.len() - end) % 2 != 0 {
            continue;
        }
        // shortcut: the scanner handles standard fields and zero padding.
        // Vendor-specific repairs belong with the samples that require them.
        if fields
            .as_chunks::<12>()
            .0
            .iter()
            .enumerate()
            .all(|(index, field)| {
                let format = order.u16(&field[2..]);
                let length = order.u32(&field[4..]) as usize;
                if index != 0 && format == 0 && length == 0 {
                    return true;
                }
                let Some(kind) = crate::exif::Kind::from_id(format).filter(|_| format <= 13) else {
                    return false;
                };
                if length >= 0x1000000 {
                    return false;
                }
                let bytes = length * kind.width();
                count != 1
                    || bytes <= 4
                    || (bytes <= candidate.len() && order.u32(&field[8..]) <= 0x10000)
            })
        {
            return Some((start, order, None));
        }
    }
    None
}

impl Note {
    /// Locates the IFD of the note `data`, found at TIFF offset `at`.
    pub fn locate<'a>(
        &self,
        data: &[u8],
        at: u64,
        tiff: i64,
        exif: ByteOrder,
        parent: &'a Parent<'a>,
    ) -> Option<Layout<'a>> {
        let mut start = self.start;
        let mut tiff_header = None;
        let order = match self.order {
            Order::Parent => exif,
            Order::Little => ByteOrder::Little,
            Order::Big => ByteOrder::Big,
            Order::Guess => guess_order(data.get(self.start..)?, exif)?,
            Order::Scan => {
                let (ifd, order, header) = scan_ifd(data.get(self.start..)?, exif)?;
                start += ifd;
                tiff_header = header.map(|offset| self.start + offset);
                order
            }
        };
        let note = i64::try_from(at).ok()?;
        let base = match self.base {
            Base::Parent => 0,
            Base::Start(delta) => note + self.start as i64 + delta,
            Base::Fixed(offset) => offset,
            Base::File => -tiff,
        };
        let base = tiff_header.map_or(base, |offset| note + offset as i64);
        if let Some(pointer) = self.offset_pt {
            let offset = order.u32(data.get(pointer..pointer + 4)?);
            start = start.checked_add(usize::try_from(offset).ok()?)?;
        }
        if start + 2 > data.len() {
            return None;
        }
        let mut layout = Layout {
            start,
            base,
            order,
            file: tiff,
            entry_based: self.entry_based,
            block: parent.block,
            tiff_type: parent.tiff_type,
            software: &parent.software,
        };
        if !self.keep_base && tiff_header.is_none() {
            self.fix_base(data, note, &parent.make, &parent.model, &mut layout);
        }
        Some(layout)
    }

    /// The reference's FixBase: moves the base when the value offsets do not
    /// start where the maker expects after the IFD, or notes entry-based
    /// offsets. Positions are TIFF block offsets.
    fn fix_base(&self, data: &[u8], note: i64, make: &str, model: &str, layout: &mut Layout) {
        let order = layout.order;
        let ifd = &data[layout.start..];
        let count = usize::from(order.u16(ifd));
        let dir_start = note + layout.start as i64;
        let dir_len = (data.len() - layout.start) as i64;
        let blocks = ValueBlocks::read(ifd, count, order);
        let Some((&last, &last_size)) = blocks.at.last_key_value() else {
            return;
        };
        // Canon's TIFF footer keeps the note's original offset
        if make.starts_with("Canon") && dir_len > 8 {
            let footer = &data[data.len() - 8..];
            let marker: &[u8] = match order {
                ByteOrder::Little => b"II\x2a\0",
                ByteOrder::Big => b"MM\0\x2a",
            };
            if footer.starts_with(marker) {
                let fix = dir_start - layout.base - i64::from(order.u32(&footer[4..]));
                if fix == 0 {
                    return;
                }
                // a footer some editors leave stale while the values moved
                let end = dir_start + dir_len - (last + last_size + layout.base) - 8;
                if end != 0 && end != 1 {
                    layout.base += fix;
                }
                return;
            }
        }
        let offsets: Vec<i64> = blocks.at.keys().copied().collect();
        let mut min = offsets[0];
        let ifd_len = 2 + 12 * count as i64;
        let ifd_end = dir_start + ifd_len;
        let (mut expected_gap, mut gaps) = expected_gaps(make, model);
        let expected = ifd_end - layout.base + expected_gap.unwrap_or(4);
        let (mut zero, mut back12) = (0, 0);
        let mut previous_end: Option<i64> = None;
        for &offset in &offsets {
            if let Some(end) = previous_end {
                match offset - end {
                    0 | 1 => zero += 1,
                    -12 if !layout.entry_based => back12 += 1,
                    gap if gap >= ifd_len && (offset - expected).abs() <= 4 => min = offset,
                    _ => {}
                }
                if min < 12 {
                    min = offset;
                }
            }
            previous_end = Some(offset + blocks.at[&offset]);
        }
        let (adjusted_min, adjusted_max) = blocks.adjusted;
        let mut fix_base = self.fix_base;
        let diff;
        if ((back12 > zero && adjusted_min >= ifd_len - 2)
            || adjusted_min == ifd_len - 2
            || adjusted_min == ifd_len + 2)
            && adjusted_max <= dir_len - 2
        {
            // offsets that count from each entry
            expected_gap = Some(0);
            gaps.push(4);
            diff = adjusted_min - 12 * count as i64;
            layout.base = dir_start + 2;
            layout.entry_based = true;
            fix_base = 0;
        } else {
            diff = min + layout.base - ifd_end;
            layout.entry_based = false;
            // a PrintIM block where its offset points means the offsets are right
            if let Some(&printim) = blocks.by_tag.get(&0x0e00)
                && let Ok(index) = usize::try_from(printim + layout.base - note)
                && data.get(index..index + 8) == Some(b"PrintIM\0")
            {
                return;
            }
            if fix_base == 2 && (0..=24).contains(&diff) {
                return;
            }
        }
        let Some(gap) = expected_gap else {
            // shortcut: makers with no expected gap need the reference's
            // empirical search, which is not ported
            return;
        };
        if diff == 0 || diff == 4 || gaps.contains(&diff) {
            return;
        }
        if fix_base != 0 {
            layout.base += gap - diff;
        }
    }
}

/// The value offsets of an IFD's entries and the size of the longest value
/// at each, and the smallest and largest offset counted from each entry.
struct ValueBlocks {
    at: BTreeMap<i64, i64>,
    by_tag: BTreeMap<u16, i64>,
    adjusted: (i64, i64),
}

impl ValueBlocks {
    fn read(ifd: &[u8], count: usize, order: ByteOrder) -> Self {
        let mut blocks = Self {
            at: BTreeMap::new(),
            by_tag: BTreeMap::new(),
            adjusted: (0, 0),
        };
        let mut adjusted: Option<(i64, i64)> = None;
        let mut adjusted_sizes = BTreeMap::new();
        for index in 0..count {
            let Some(entry) = ifd.get(2 + 12 * index..14 + 12 * index) else {
                break;
            };
            let Some(kind) = crate::exif::Kind::from_id(order.u16(&entry[2..]))
                .filter(|_| (1..=13).contains(&order.u16(&entry[2..])))
            else {
                break;
            };
            let size = i64::from(order.u32(&entry[4..])) * kind.width() as i64;
            if size <= 4 {
                continue;
            }
            let offset = i64::from(order.u32(&entry[8..]));
            blocks.by_tag.insert(order.u16(entry), offset);
            let longest = blocks.at.entry(offset).or_insert(size);
            *longest = (*longest).max(size);
            let shifted = offset + 12 * index as i64;
            if adjusted_sizes
                .get(&shifted)
                .is_none_or(|&known| known <= size)
            {
                adjusted_sizes.insert(shifted, size);
                let end = shifted + size;
                adjusted = Some(match adjusted {
                    // the reference keeps the smaller end as its maximum
                    Some((min, max)) => (
                        if min < 12 || min > shifted {
                            shifted
                        } else {
                            min
                        },
                        max.min(end),
                    ),
                    None => (shifted, end),
                });
            }
        }
        blocks.adjusted = adjusted.unwrap_or_default();
        blocks
    }
}

static OLYMPUS_ODD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(C2500L|C-1Z?|C-5000Z|X-2|C720UZ|C725UZ|C150|C2Z|E-10|E-20|FerrariMODEL2003|u20D|u10D)\b")
        .expect("valid pattern")
});

/// The reference's GetMakerNoteOffset: the gap the maker leaves between the
/// IFD and its first value, and other gaps it accepts. `None` means the
/// maker has no usual gap.
pub(super) fn expected_gaps(make: &str, model: &str) -> (Option<i64>, Vec<i64>) {
    let words = |names: &[&str]| {
        names.iter().any(|name| {
            model
                .split(|c: char| !c.is_ascii_alphanumeric())
                .any(|word| word == *name)
        })
    };
    let gaps: Vec<i64> = if make.starts_with("Canon") {
        let mut gaps = vec![if words(&["20D", "350D"])
            || model.contains("REBEL XT")
            || model.contains("Kiss Digital N")
        {
            6
        } else {
            4
        }];
        if words(&["FV"]) || model.contains("OPTURA") {
            gaps.push(28);
        }
        if ["PowerShot", "IXUS", "IXY"]
            .iter()
            .any(|name| model.contains(name))
        {
            gaps.push(16);
        }
        gaps
    } else if make.starts_with("CASIO") {
        // shortcut: the reference uses 0 for RIFF and MOV, which do not reach
        // maker notes yet
        vec![4, 16, 2]
    } else if make.to_ascii_lowercase().starts_with("general imaging co.")
        || make.to_ascii_lowercase().starts_with("gedsc imaging corp.")
    {
        vec![0]
    } else if make.starts_with("KYOCERA") {
        vec![12]
    } else if make.starts_with("Leica Camera AG") {
        match model {
            // shortcut: 274 for S2 files other than JPEG
            "S2" => vec![4, 286],
            "LEICA M MONOCHROM (Typ 246)" => vec![4, 130],
            "LEICA M (Typ 240)" => vec![4, 118],
            _ if ["R8", "R9", "M8"]
                .iter()
                .any(|name| words(&[name]) && model.starts_with(name)) =>
            {
                vec![6]
            }
            _ => vec![4],
        }
    } else if make.starts_with("OLYMPUS")
        && ["E-1", "E-300", "E-330"]
            .iter()
            .any(|name| model.starts_with(name) && words(&[&name[2..]]))
    {
        vec![16]
    } else if make.starts_with("OLYMPUS") && OLYMPUS_ODD.is_match(model) {
        return (None, Vec::new());
    } else if make.starts_with("Panasonic") || make.starts_with("JVC") {
        vec![0]
    } else if make.starts_with("SONY") {
        // shortcut: the OlympusCAMER flag also asks for 4, keep it with Sony
        let early =
            Regex::new(r"^(DSLR-.*|SLT-A(33|35|55V)|NEX-(3|5|C3|VG10E))$").expect("valid pattern");
        vec![if early.is_match(model) { 4 } else { 0 }]
    } else if make == "FUJIFILM" {
        vec![4, 6]
    } else if make.starts_with("TOSHIBA") {
        vec![0, 24]
    } else if make.to_ascii_lowercase().starts_with("konica minolta") {
        vec![4, -16]
    } else if make.starts_with("Minolta") {
        vec![4, -8, -12]
    } else {
        vec![4]
    };
    (gaps.first().copied(), gaps)
}
