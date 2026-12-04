//! Binary property lists (`bplist00`), as some maker notes nest them: only
//! a top-level dictionary of scalar values, which is what their tags hold.

use crate::Value;

/// The keys and values of a binary property list's top-level dictionary,
/// in their order. Values other than numbers, booleans, text and data are
/// left out.
pub(super) fn dictionary(data: &[u8]) -> Vec<(String, Value)> {
    read(data).unwrap_or_default()
}

fn read(data: &[u8]) -> Option<Vec<(String, Value)>> {
    if !data.starts_with(b"bplist00") || data.len() < 40 {
        return None;
    }
    let trailer = &data[data.len() - 32..];
    let offset_size = usize::from(trailer[6]);
    let reference_size = usize::from(trailer[7]);
    let count = usize::try_from(number(&trailer[8..16])).ok()?;
    let top = usize::try_from(number(&trailer[16..24])).ok()?;
    let table = usize::try_from(number(&trailer[24..32])).ok()?;
    let list = Objects {
        data,
        offset_size,
        reference_size,
        count,
        table,
    };
    let at = list.offset(top)?;
    let (kind, length, body) = list.header(at)?;
    if kind != 0xd {
        return None;
    }
    (0..length)
        .map(|index| {
            let key = list.object(list.reference(body, index)?)?;
            let value = list.object(list.reference(body, length + index)?)?;
            match key {
                Value::Text(key) => Some((key, value)),
                _ => None,
            }
        })
        .filter(Option::is_some)
        .collect()
}

/// A big-endian unsigned number of up to 8 bytes.
fn number(bytes: &[u8]) -> u64 {
    bytes
        .iter()
        .fold(0, |value, &byte| value << 8 | u64::from(byte))
}

struct Objects<'a> {
    data: &'a [u8],
    offset_size: usize,
    reference_size: usize,
    count: usize,
    table: usize,
}

impl Objects<'_> {
    fn offset(&self, object: usize) -> Option<usize> {
        if object >= self.count {
            return None;
        }
        let at = self
            .table
            .checked_add(object.checked_mul(self.offset_size)?)?;
        usize::try_from(number(self.data.get(at..at + self.offset_size)?)).ok()
    }

    fn reference(&self, body: usize, index: usize) -> Option<usize> {
        let at = body.checked_add(index.checked_mul(self.reference_size)?)?;
        usize::try_from(number(self.data.get(at..at + self.reference_size)?)).ok()
    }

    /// An object's type, its length and where its contents start.
    fn header(&self, at: usize) -> Option<(u8, usize, usize)> {
        let marker = *self.data.get(at)?;
        let (kind, low) = (marker >> 4, usize::from(marker & 0xf));
        if low != 0xf || !matches!(kind, 0x4..=0x6 | 0xa..=0xd) {
            return Some((kind, low, at + 1));
        }
        // a longer length follows as an integer object
        let size = 1 << (self.data.get(at + 1)? & 0xf);
        let length = usize::try_from(number(self.data.get(at + 2..at + 2 + size)?)).ok()?;
        Some((kind, length, at + 2 + size))
    }

    fn object(&self, index: usize) -> Option<Value> {
        let (kind, length, body) = self.header(self.offset(index)?)?;
        let bytes = |len: usize| self.data.get(body..body.checked_add(len)?);
        Some(match kind {
            0x0 => match length {
                0x8 => Value::Unsigned(0),
                0x9 => Value::Unsigned(1),
                _ => return None,
            },
            0x1 => {
                let raw = bytes(1 << length)?;
                // integers of 8 bytes are signed, shorter ones unsigned
                if raw.len() == 8 {
                    Value::Signed(number(raw) as i64)
                } else {
                    Value::Unsigned(number(raw))
                }
            }
            0x2 => match bytes(1 << length)? {
                &[a, b, c, d] => Value::Float(f32::from_be_bytes([a, b, c, d]).into()),
                raw => Value::Float(f64::from_be_bytes(raw.try_into().ok()?)),
            },
            0x4 => Value::Bytes(bytes(length)?.to_vec()),
            0x5 => Value::Text(String::from_utf8_lossy(bytes(length)?).into_owned()),
            0x6 => {
                let units: Vec<u16> = bytes(length.checked_mul(2)?)?
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|&pair| u16::from_be_bytes(pair))
                    .collect();
                Value::Text(String::from_utf16_lossy(&units))
            }
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_dictionary_of_scalars() {
        // { "flags": 1, "value": 300 } with one-byte offsets and references
        let mut data = b"bplist00".to_vec();
        let objects: [&[u8]; 5] = [
            &[0xd2, 1, 2, 3, 4],
            b"\x55flags",
            b"\x55value",
            &[0x10, 1],
            &[0x11, 0x01, 0x2c],
        ];
        let mut offsets = Vec::new();
        for object in objects {
            offsets.push(data.len() as u8);
            data.extend(object);
        }
        let table = data.len() as u64;
        data.extend(&offsets);
        data.extend([0; 6]);
        data.extend([1, 1]);
        data.extend(5u64.to_be_bytes());
        data.extend(0u64.to_be_bytes());
        data.extend(table.to_be_bytes());
        assert_eq!(
            dictionary(&data),
            [
                ("flags".to_owned(), Value::Unsigned(1)),
                ("value".to_owned(), Value::Unsigned(300)),
            ]
        );
    }
}
