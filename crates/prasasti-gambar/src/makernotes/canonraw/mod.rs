//! The CIFF heap of a Canon CRW file, read with generated tables. The file
//! reader walks the heap and passes its records as `[heap id u16][record id
//! with the in-entry flag 0x4000, u16][size u32][value]`, big-endian, so
//! the tables see IFD-like entries.

mod tables;

pub(super) use tables::read;

use super::{Block, Entry, Layout};
use crate::exif::Kind;

/// The records of a heap walk, each with the id of the heap it was in.
fn records<'a>(data: &'a [u8], layout: Layout<'a>) -> Vec<(u16, Entry<'a>)> {
    let mut records = Vec::new();
    let mut rest = data;
    while let Some(head) = rest.get(..8) {
        let big = crate::ByteOrder::Big;
        let (directory, tag) = (big.u16(head), big.u16(&head[2..]));
        let size = big.u32(&head[4..]) as usize;
        let Some(mut value) = rest.get(8..8 + size) else {
            break;
        };
        rest = &rest[8 + size..];
        let id = tag & 0x3fff;
        // the format is in the record id (`%crwTagFormat`)
        let (kind, width) = match (id >> 8) & 0x38 {
            0x00 => (Kind::Byte, 1),
            0x08 => (Kind::Ascii, 1),
            0x10 => (Kind::Short, 2),
            0x18 => (Kind::Long, 4),
            _ => (Kind::Undefined, 1),
        };
        // a number in its entry is one value, unless a directory reads it
        if tag & 0x4000 != 0
            && matches!(kind, Kind::Byte | Kind::Short | Kind::Long)
            && !tables::SUBDIRECTORIES.contains(&id)
        {
            value = &value[..width.min(value.len())];
        }
        records.push((
            directory,
            Entry {
                id,
                kind,
                count: size / width,
                block: Block::new(value, layout.order),
                position: 0,
                layout,
                source: data,
                source_at: 0,
            },
        ));
    }
    records
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ByteOrder;

    fn record(directory: u16, tag: u16, value: &[u8]) -> Vec<u8> {
        let mut bytes = [directory.to_be_bytes(), tag.to_be_bytes()].concat();
        bytes.extend((value.len() as u32).to_be_bytes());
        bytes.extend(value);
        bytes
    }

    #[test]
    fn numbers_in_entries_are_one_value_unless_a_directory_reads_them() {
        let entry = [1, 0, 2, 0, 3, 0, 4, 0];
        // BaseISO (int16u) in its entry, then CanonFocalLength, a directory
        let data = [
            record(0x300b, 0x4000 | 0x101c, &entry),
            record(0x300b, 0x4000 | 0x1029, &entry),
        ]
        .concat();
        let layout = Layout {
            start: 0,
            base: 0,
            order: ByteOrder::Little,
            file: 0,
            entry_based: false,
            block: None,
            tiff_type: "",
            software: "",
        };
        let records = records(&data, layout);
        let sizes: Vec<_> = records
            .iter()
            .map(|(directory, entry)| (*directory, entry.id, entry.block.len()))
            .collect();
        assert_eq!(sizes, [(0x300b, 0x101c, 2), (0x300b, 0x1029, 8)]);
    }
}
