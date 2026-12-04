//! Digital Negative extensions to the TIFF directory format.

use crate::ByteOrder;

/// A record's name, its data, and where the data starts.
type Record<'a> = (&'a [u8], &'a [u8], usize);

/// The records of Adobe's DNGPrivateData: a four-byte name, a big-endian
/// length and the data, padded to an even length. `None` for other private
/// data or a damaged record list.
fn records(data: &[u8]) -> Option<Vec<Record<'_>>> {
    const HEADER: &[u8] = b"Adobe\0";
    let mut rest = data.strip_prefix(HEADER)?;
    let mut at = HEADER.len();
    let mut records = Vec::new();
    while !rest.is_empty() {
        let header = rest.first_chunk::<8>()?;
        let len = u32::from_be_bytes([header[4], header[5], header[6], header[7]]) as usize;
        let body = rest.get(8..8usize.checked_add(len)?)?;
        records.push((&header[..4], body, at + 8));
        let next = len.checked_next_multiple_of(2)?.checked_add(8)?;
        rest = rest.get(next..)?;
        at += next;
    }
    Some(records)
}

/// Adobe's MakN records retain their original offset base inside the record.
/// Other private layouts can still point into the containing file.
pub(super) fn self_contained_private_data(data: &[u8]) -> bool {
    records(data).is_some_and(|records| records.iter().all(|(name, ..)| *name == b"MakN"))
}

/// A maker note the DNG converter copied from the original file.
pub(super) struct MakerNote<'a> {
    pub data: &'a [u8],
    /// Where the note starts in the DNGPrivateData.
    pub offset: usize,
    pub order: ByteOrder,
    /// The note's offset in the original file, which its offsets count from.
    pub original: u32,
}

/// The reference's ProcessAdobeMakN: a byte order, the original offset and
/// the note.
pub(super) fn maker_note(data: &[u8]) -> Option<MakerNote<'_>> {
    let (_, body, at) = records(data)?
        .into_iter()
        .find(|(name, ..)| *name == b"MakN")?;
    let order = match body.get(..2)? {
        b"II" => ByteOrder::Little,
        b"MM" => ByteOrder::Big,
        _ => return None,
    };
    let original = ByteOrder::Big.u32(body.get(2..6)?);
    // Camera Raw copies JPEG maker notes from 12 bytes too early
    let header = if body.len() >= 18 && body[6..10] == [0, 0, 0, 1] {
        18
    } else {
        6
    };
    Some(MakerNote {
        data: body.get(header..)?,
        offset: at + header,
        order,
        original,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_maker_note_record() {
        let mut data = b"Adobe\0MakN\0\0\0\x0bII\0\0\x02\xbcnote\0".to_vec();
        data.push(0); // padding to an even length
        let note = maker_note(&data).unwrap();
        assert_eq!(note.data, b"note\0");
        assert_eq!((note.offset, note.original), (20, 700));
        assert!(matches!(note.order, ByteOrder::Little));
        assert!(self_contained_private_data(&data));
        data.truncate(20);
        assert!(maker_note(&data).is_none());
        assert!(!self_contained_private_data(b"PENTAX \0"));
    }
}
