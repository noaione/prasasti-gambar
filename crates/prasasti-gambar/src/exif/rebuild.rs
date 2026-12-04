//! The reference's RebuildTIFF: an uncompressed reduced-resolution image
//! rebuilt as a stand-alone TIFF file (ThumbnailTIFF or PreviewTIFF).

use super::field::{Entry, Kind};
use crate::ByteOrder;

/// A strip's offset and size.
type Strip = (u64, usize);
/// A TIFF entry to write: its tag, type and values.
type Field = (u16, u16, Vec<u64>);

/// The values of a whole-number entry.
fn integers(entry: &Entry, order: ByteOrder) -> Option<Vec<u64>> {
    let width = match entry.kind {
        Kind::Byte => 1,
        Kind::Short => 2,
        Kind::Long | Kind::Ifd => 4,
        _ => return None,
    };
    let values: Vec<u64> = entry
        .data
        .chunks_exact(width)
        .take(entry.count as usize)
        .map(|bytes| match width {
            1 => bytes[0].into(),
            2 => order.u16(bytes).into(),
            _ => order.u32(bytes).into(),
        })
        .collect();
    (!values.is_empty()).then_some(values)
}

/// The strips to read and the TIFF entries to write around them, when the
/// directory holds an uncompressed reduced-resolution image.
pub(super) fn plan(entries: &[Entry], order: ByteOrder) -> Option<(Vec<Strip>, Vec<Field>, u64)> {
    let get = |id| {
        entries
            .iter()
            .find(|entry| entry.id == id)
            .and_then(|entry| integers(entry, order))
    };
    let one = |id| get(id).map(|values| values[0]);
    if one(0x00fe)? != 1 || one(0x0103)? != 1 {
        return None;
    }
    let (width, height) = (one(0x0100)?, one(0x0101)?);
    let bits = get(0x0102)?;
    let photometric = one(0x0106)?;
    let (offsets, counts) = (get(0x0111)?, get(0x0117)?);
    let samples = one(0x0115)?;
    let rows = one(0x0116)?;
    let planar = one(0x011c).unwrap_or(1);
    let orientation = one(0x0112).unwrap_or(1);
    let row_bytes: u64 = bits.iter().map(|bits| width * bits.div_ceil(8)).sum();
    // every strip must be whole, as the reference checks
    let strips = offsets
        .iter()
        .zip(&counts)
        .map(|(&offset, &count)| {
            (count == row_bytes.checked_mul(rows)?)
                .then(|| Some((offset, usize::try_from(count).ok()?)))?
        })
        .collect::<Option<Vec<_>>>()?;
    if strips.len() != offsets.len() {
        return None;
    }
    let (short, long) = (3, 4);
    let fields = vec![
        (0x00fe, long, vec![0]),
        (0x0100, long, vec![width]),
        (0x0101, long, vec![height]),
        (0x0102, short, bits),
        (0x0103, short, vec![1]),
        (0x0106, short, vec![photometric]),
        (0x0111, long, vec![0]),
        (0x0112, short, vec![orientation]),
        (0x0115, short, vec![samples]),
        (0x0116, long, vec![height]),
        (0x0117, long, vec![height * row_bytes]),
        (0x011a, 5, vec![72, 1]),
        (0x011b, 5, vec![72, 1]),
        (0x011c, short, vec![planar]),
        (0x0128, short, vec![2]),
    ];
    Some((strips, fields, width))
}

/// The reference's GenerateTIFF: one IFD, its values, then the image.
pub(super) fn generate(fields: &[Field], image: &[u8], order: ByteOrder) -> Vec<u8> {
    let mut ifd = match order {
        ByteOrder::Little => b"II".to_vec(),
        ByteOrder::Big => b"MM".to_vec(),
    };
    ifd.extend(order.put16(42));
    ifd.extend(order.put32(8));
    ifd.extend(order.put16(fields.len() as u16));
    let mut values = Vec::new();
    let mut strip_offset = 0;
    for (id, kind, items) in fields {
        let mut value = Vec::new();
        let count = match kind {
            3 => {
                items
                    .iter()
                    .for_each(|item| value.extend(order.put16(*item as u16)));
                items.len()
            }
            5 => {
                items
                    .iter()
                    .for_each(|item| value.extend(order.put32(*item as u32)));
                items.len() / 2
            }
            _ => {
                items
                    .iter()
                    .for_each(|item| value.extend(order.put32(*item as u32)));
                items.len()
            }
        };
        ifd.extend(order.put16(*id));
        ifd.extend(order.put16(*kind));
        ifd.extend(order.put32(count as u32));
        if *id == 0x0111 {
            strip_offset = ifd.len();
        }
        if value.len() > 4 {
            let at = 10 + 12 * fields.len() + 4 + values.len();
            ifd.extend(order.put32(at as u32));
            values.extend(value);
        } else {
            value.resize(4, 0);
            ifd.extend(value);
        }
    }
    ifd.extend([0; 4]);
    let start = (ifd.len() + values.len()) as u32;
    ifd[strip_offset..strip_offset + 4].copy_from_slice(&order.put32(start));
    ifd.extend(values);
    ifd.extend(image);
    ifd
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_a_one_strip_tiff() {
        let order = ByteOrder::Little;
        let fields = [
            (0x0100, 4, vec![2]),
            (0x0102, 3, vec![8, 8, 8]),
            (0x0111, 4, vec![0]),
        ];
        let tiff = generate(&fields, &[1, 2, 3], order);
        // header, count, three entries, the next-IFD link, then BitsPerSample
        assert_eq!(&tiff[..10], b"II\x2a\0\x08\0\0\0\x03\0");
        assert_eq!(order.u32(&tiff[10 + 12 + 8..]), 10 + 36 + 4);
        assert_eq!(order.u32(&tiff[10 + 24 + 8..]), 50 + 6);
        assert_eq!(&tiff[56..], &[1, 2, 3]);
    }
}
