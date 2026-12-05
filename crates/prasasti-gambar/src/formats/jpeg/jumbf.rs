//! JUMBF boxes carried by JPEG APP11 packets.

use crate::formats::{boxes, jumbf};
use crate::{Diagnostic, Group, Metadata, ReadOptions, Tag, Value};
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct App11 {
    pending: BTreeMap<u16, Packets>,
    documents: usize,
}

struct Packets {
    length: u64,
    header: Vec<u8>,
    payload_bytes: u64,
    chunks: BTreeMap<u32, Vec<u8>>,
}

impl App11 {
    pub(super) fn segment(
        &mut self,
        data: &[u8],
        offset: u64,
        output: &mut Metadata,
        options: &ReadOptions,
    ) {
        let Some(([b'J', b'P', en0, en1, seq @ ..], header)) = data.split_at_checked(8) else {
            return;
        };
        // LBox and TBox are repeated at the start of every fragment.
        let Some((size, tail)) = header.split_first_chunk::<4>() else {
            return;
        };
        let mut length = u64::from(u32::from_be_bytes(*size));
        match tail {
            [b'j', b'u', b'm', b'b', ..] => {}
            [b'b', b'm', b'u', b'j', ..] => {
                warn(
                    output,
                    offset,
                    "Wrong byte order in C2PA APP11 JUMBF header",
                );
                length = u64::from(u32::from_le_bytes(*size));
            }
            _ => return,
        }
        let (length, width) = match length {
            1 if header.len() >= 16 => (u64::from_be_bytes(header[8..16].try_into().unwrap()), 16),
            _ => (length, 8),
        };
        if length < width as u64 {
            warn(output, offset, "Invalid JUMBF segment");
            return;
        }
        let sequence = boxes::u32be(seq);
        if sequence > 10000 {
            warn(output, offset, "Invalid JUMBF sequence number");
            return;
        }

        let instance = u16::from_be_bytes([*en0, *en1]);
        let packets = self.pending.entry(instance).or_insert_with(|| {
            let mut header = header[..width].to_vec();
            if width == 8 {
                header[..4].copy_from_slice(&(length as u32).to_be_bytes());
            }
            header[4..8].copy_from_slice(b"jumb");
            Packets {
                length,
                header,
                payload_bytes: 0,
                chunks: BTreeMap::new(),
            }
        });
        if packets.length != length || packets.header.len() != width {
            warn(output, offset, "Invalid JUMBF segment");
            return;
        }
        if packets.chunks.contains_key(&sequence) {
            warn(output, offset, "Duplicate JUMBF sequence number");
            return;
        }
        if sequence == 0 {
            warn(
                output,
                offset,
                "Incorrect JUMBF sequence numbering (should start from 1, not 0)",
            );
        }
        let chunk = &header[width..];
        packets.payload_bytes += chunk.len() as u64;
        packets.chunks.insert(sequence, chunk.to_vec());
        let first = *packets.chunks.first_key_value().unwrap().0;
        let last = *packets.chunks.last_key_value().unwrap().0;
        if first > 1
            || (last - first + 1) as usize != packets.chunks.len()
            || packets.payload_bytes + width as u64 != length
        {
            return;
        }
        let packets = self.pending.remove(&instance).unwrap();
        let mut bytes = packets.header;
        bytes.reserve(packets.payload_bytes as usize);
        for chunk in packets.chunks.into_values() {
            bytes.extend(chunk);
        }
        jumbf::extract(&bytes, offset, &mut self.documents, output, options);
        if options.extract_jumbf_blocks {
            output
                .tags
                .push(Tag::new(Group::Jumbf, "JUMBF", Value::Bytes(bytes)));
        }
    }

    pub(super) fn finish(self, offset: u64, output: &mut Metadata) {
        if !self.pending.is_empty() {
            warn(output, offset, "Invalid JUMBF size or missing JUMBF chunk");
        }
    }
}

fn warn(output: &mut Metadata, offset: u64, message: &str) {
    output.diagnostics.push(Diagnostic {
        offset,
        message: message.into(),
    });
}
