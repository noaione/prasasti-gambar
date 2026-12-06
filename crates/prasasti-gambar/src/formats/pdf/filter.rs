//! The stream filters of the reference's `DecodeStream`.

use flate2::{Decompress, FlushDecompress, Status};

use super::object::pack_hex;

/// zlib inflate that must reach the end of the stream, as the reference's
/// `Compress::Zlib` check does; data after the end is ignored.
pub(super) fn inflate(data: &[u8]) -> Option<Vec<u8>> {
    let mut inflater = Decompress::new(true);
    let mut out = Vec::with_capacity(data.len().saturating_mul(3).max(64));
    loop {
        if out.len() == out.capacity() {
            out.reserve(out.capacity());
        }
        let (read, wrote) = (inflater.total_in(), inflater.total_out());
        let status = inflater
            .decompress_vec(&data[read as usize..], &mut out, FlushDecompress::None)
            .ok()?;
        if status == Status::StreamEnd {
            return Some(out);
        }
        // no progress with room to write: the stream is truncated
        if inflater.total_in() == read && inflater.total_out() == wrote {
            return None;
        }
    }
}

/// The PNG "Up" predictor (12), the only one the reference undoes.
pub(super) fn undo_up(data: &[u8], columns: usize) -> Result<Vec<u8>, String> {
    let mut previous = vec![0u8; columns];
    let mut out = Vec::with_capacity(data.len());
    let mut rest = data;
    while rest.len() > columns {
        if rest[0] != 2 {
            return Err(format!("Unsupported PNG filter {}", rest[0]));
        }
        for (byte, delta) in previous.iter_mut().zip(&rest[1..=columns]) {
            *byte = byte.wrapping_add(*delta);
        }
        out.extend_from_slice(&previous);
        rest = &rest[columns + 1..];
    }
    Ok(out)
}

/// Port of `DecodeLZW`: codes packed MSB first, without early change.
pub(super) fn lzw(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 4 {
        return None;
    }
    let mut table: Vec<Vec<u8>> = (0..=255u8).map(|byte| vec![byte]).collect();
    table.push(Vec::new());
    table.push(Vec::new());
    let mut padded = data.to_vec();
    padded.push(0);
    let words: Vec<u32> = padded
        .chunks(2)
        .filter(|pair| pair.len() == 2)
        .map(|pair| u32::from(u16::from_be_bytes([pair[0], pair[1]])))
        .collect();
    let mut word: u64 = (u64::from(words[0]) << 16) | u64::from(words[1]);
    let (mut bit, mut pos, mut bits) = (0i64, 2usize, 9i64);
    let mut mask: usize = 0x1ff;
    let mut last: Option<Vec<u8>> = None;
    let mut out = Vec::new();
    loop {
        let mut shift = 32 - (bit + bits);
        if shift < 0 {
            let next = *words.get(pos)?;
            pos += 1;
            word = ((word & 0xffff) << 16) | u64::from(next);
            bit -= 16;
            shift += 16;
        }
        let code = ((word >> shift) as usize) & mask;
        bit += bits;
        let value = if code < table.len() && code != 256 && code != 257 {
            let value = table[code].clone();
            if let Some(last) = &last {
                let mut entry = last.clone();
                entry.push(value[0]);
                table.push(entry);
            }
            value
        } else if code == table.len() {
            let last = last.as_ref()?;
            let mut value = last.clone();
            value.push(last[0]);
            table.push(value.clone());
            value
        } else if code == 256 {
            table.truncate(258);
            bits = 9;
            mask = 0x1ff;
            last = None;
            continue;
        } else if code == 257 {
            break;
        } else {
            return None;
        };
        out.extend_from_slice(&value);
        if table.len() >= mask && bits < 12 {
            bits += 1;
            mask |= mask << 1;
        }
        last = Some(value);
    }
    Some(out)
}

/// The reference's ASCIIHexDecode: it cuts the line at `>`, then deletes
/// the alphanumerics (its `tr` lacks the complement flag) and packs the
/// characters left over.
pub(super) fn ascii_hex(data: &[u8]) -> Vec<u8> {
    let mut data = data.to_vec();
    if let Some(at) = data.iter().position(|&byte| byte == b'>') {
        let end = data[at..]
            .iter()
            .position(|&byte| byte == b'\n')
            .map_or(data.len(), |offset| at + offset);
        data.drain(at..end);
    }
    data.retain(|byte| !byte.is_ascii_alphanumeric());
    pack_hex(&data)
}

/// Port of the ASCII85Decode loop; the error number is reported in a
/// warning but the bytes decoded so far are kept.
pub(super) fn ascii85(data: &[u8]) -> (Vec<u8>, Option<u8>) {
    let mut out = Vec::new();
    let mut error = None;
    let (mut count, mut value) = (0u32, 0u64);
    for &ch in data {
        if (b'!'..=b'u').contains(&ch) {
            value = 85 * value + u64::from(ch - 33);
            count += 1;
            if count != 5 {
                continue;
            }
        } else if ch == b'~' {
            if count == 1 {
                error = Some(1);
            }
            for _ in count..5 {
                value *= 85;
            }
        } else if ch == b'z' {
            if count != 0 {
                error = Some(2);
                break;
            }
            count = 5;
        } else if matches!(ch, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c) {
            continue;
        } else {
            error = Some(3);
            break;
        }
        let mut bytes = (value as u32).swap_bytes();
        while count > 1 {
            count -= 1;
            out.push((bytes & 0xff) as u8);
            bytes >>= 8;
        }
        count = 0;
        value = 0;
        if ch == b'~' {
            break;
        }
    }
    (out, error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_ascii85_and_the_up_predictor() {
        assert_eq!(ascii85(b"87cURD]i,\"Ebo80~>").0, b"Hello World!");
        assert_eq!(ascii85(b"z~>").0, [0, 0, 0, 0]);
        assert_eq!(undo_up(&[2, 1, 2, 2, 1, 1], 2).unwrap(), [1, 2, 2, 3]);
    }

    #[test]
    fn inflates_complete_streams_only() {
        use std::io::Write;
        let mut encoder =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(b"hello hello hello").unwrap();
        let mut data = encoder.finish().unwrap();
        assert_eq!(inflate(&data).unwrap(), b"hello hello hello");
        data.truncate(data.len() - 6);
        assert!(inflate(&data).is_none());
    }

    #[test]
    fn decodes_lzw() {
        // "-----A---B" from the PDF reference, with its EOD
        let data = [0x80, 0x0b, 0x60, 0x50, 0x22, 0x0c, 0x0c, 0x85, 0x01];
        assert_eq!(lzw(&data).unwrap(), b"-----A---B");
    }
}
