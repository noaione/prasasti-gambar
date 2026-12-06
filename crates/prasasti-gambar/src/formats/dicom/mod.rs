//! DICOM and ACR-NEMA metadata, using the transfer syntax of the dataset.

mod catalog;

use std::io::{self, Read, Seek, SeekFrom};

use flate2::read::DeflateDecoder;

use super::blocks;
use crate::{ByteOrder, Diagnostic, Error, Group, Metadata, ReadOptions, Tag, Value};

const IMPLICIT_LE: &str = "1.2.840.10008.1.2";
const EXPLICIT_BE: &str = "1.2.840.10008.1.2.2";
const DEFLATED: &str = "1.2.840.10008.1.2.1.99";

#[derive(Clone, Copy)]
pub(crate) struct Header {
    part10: bool,
    order: ByteOrder,
    explicit: bool,
}

fn long_vr(vr: &[u8]) -> bool {
    matches!(
        vr,
        b"OB"
            | b"OD"
            | b"OF"
            | b"OL"
            | b"OV"
            | b"OW"
            | b"SQ"
            | b"SV"
            | b"UC"
            | b"UN"
            | b"UR"
            | b"UT"
            | b"UV"
    )
}

pub(super) fn detect(data: &[u8]) -> Option<Header> {
    if data.get(128..132)? == b"DICM" {
        return Some(Header {
            part10: true,
            order: ByteOrder::Little,
            explicit: true,
        });
    }
    for order in [ByteOrder::Little, ByteOrder::Big] {
        let group = order.u16(data);
        let element = order.u16(&data[2..]);
        if !matches!(group, 2 | 4 | 6 | 8) || element > 0x20 {
            continue;
        }
        let vr = &data[4..6];
        let explicit = vr.iter().all(u8::is_ascii_uppercase);
        let length = if !explicit {
            order.u32(&data[4..])
        } else if long_vr(vr) && data[6..8] == [0, 0] {
            order.u32(&data[8..])
        } else if !long_vr(vr) && (element != 0 || vr == b"UL") {
            order.u16(&data[6..]).into()
        } else {
            continue;
        };
        if length <= 64 && (element != 0 || length == 4) {
            return Some(Header {
                part10: false,
                order,
                explicit,
            });
        }
    }
    None
}

pub(super) fn read(
    input: &mut (impl Read + Seek),
    header: Header,
    options: &ReadOptions,
) -> Result<Metadata, Error> {
    let (offset, kind, extension) = if header.part10 {
        (132, "DICOM", "DCM")
    } else {
        (0, "ACR", "ACR")
    };
    input.seek(SeekFrom::Start(offset))?;
    let mut parser = Parser {
        output: blocks::file(kind, extension, "application/dicom"),
        budget: options.max_metadata_bytes,
        unknown: options.unknown_tags,
        offset,
    };
    parser.scan(input, header, true)?;
    Ok(parser.output)
}

fn tag_info(id: u32) -> Option<catalog::TagInfo> {
    if let Ok(index) = catalog::TAGS.binary_search_by_key(&id, |entry| entry.0) {
        return Some(catalog::TAGS[index].1);
    }
    catalog::WILDCARDS
        .iter()
        .find_map(|&(key, mask, info)| (id & mask == key).then_some(info))
}

struct Parser {
    output: Metadata,
    budget: u64,
    unknown: bool,
    offset: u64,
}

impl Parser {
    fn charge(&mut self, length: u64) -> Result<(), Error> {
        self.budget = self
            .budget
            .checked_sub(length)
            .ok_or(Error::LimitExceeded("metadata bytes"))?;
        Ok(())
    }

    fn warn(&mut self, message: impl Into<String>) {
        self.output.diagnostics.push(Diagnostic {
            offset: self.offset,
            message: message.into(),
            location: None,
        });
    }

    fn scan(
        &mut self,
        input: &mut dyn Read,
        mut syntax: Header,
        file_meta: bool,
    ) -> Result<(), Error> {
        let mut transfer: Option<String> = None;
        let mut meta_end = None;
        loop {
            let mut header = [0; 8];
            if !read_exact(input, &mut header)? {
                return Ok(());
            }
            let little_meta =
                syntax.order.u16(&header) == 2 && meta_end.is_none_or(|end| self.offset < end);
            if !little_meta && let Some(uid) = transfer.take() {
                match uid.as_str() {
                    IMPLICIT_LE => syntax.explicit = false,
                    EXPLICIT_BE => syntax.order = ByteOrder::Big,
                    DEFLATED => {
                        let data = header.as_slice().chain(input);
                        let mut decoder = DeflateDecoder::new(data);
                        return self.scan(&mut decoder, syntax, false);
                    }
                    uid if uid.starts_with("1.2.840.10008.1.2.") => {}
                    _ => {
                        self.warn(format!("Unrecognized transfer syntax {uid}"));
                        return Ok(());
                    }
                }
            }
            self.charge(8)?;
            self.offset += 8;
            let order = syntax.order;
            let group = order.u16(&header);
            let element = order.u16(&header[2..]);
            let id = u32::from(group) << 16 | u32::from(element);
            let info = tag_info(id);
            let mut vr = info.map_or(b"  ", |entry| entry.0);
            let wire_vr: &[u8; 2] = header[4..6].try_into().expect("two bytes");
            let length = if !syntax.explicit || matches!(id, 0xFFFEE000 | 0xFFFEE00D | 0xFFFEE0DD) {
                order.u32(&header[4..])
            } else {
                if !wire_vr.iter().all(u8::is_ascii_uppercase) {
                    break;
                }
                vr = wire_vr;
                if long_vr(vr) {
                    let mut size = [0; 4];
                    if !read_exact(input, &mut size)? {
                        break;
                    }
                    self.charge(4)?;
                    self.offset += 4;
                    order.u32(&size)
                } else {
                    order.u16(&header[6..]).into()
                }
            };
            // The reference reports a flat list of tags for explicit sequences.
            let length = if length == u32::MAX || (syntax.explicit && vr == b"SQ") {
                0
            } else {
                u64::from(length)
            };
            if element == 0 {
                vr = b"UL";
            }
            let report = info.is_some() || self.unknown;
            let binary = info.is_some_and(|entry| entry.2);
            let bulky = length > 1024;
            let skip = !report || (binary && length > self.budget);
            let mut data = Vec::new();
            if skip {
                if io::copy(&mut input.take(length), &mut io::sink())? != length {
                    break;
                }
            } else {
                self.charge(length)?;
                data.resize(
                    usize::try_from(length).map_err(|_| Error::LimitExceeded("metadata bytes"))?,
                    0,
                );
                if !read_exact(input, &mut data)? {
                    break;
                }
            }
            self.offset += length;
            if !report {
                continue;
            }
            let name = match info {
                Some((_, name, _)) => name.to_owned(),
                None if element == 0 => format!("Group{group:04X}_Length"),
                None => format!("DICOM_{group:04X}_{element:04X}"),
            };
            let mut value = if bulky || skip {
                Value::Bytes(data)
            } else {
                value(vr, order, &data)
            };
            if file_meta && group == 2 {
                if element == 0 {
                    meta_end = value
                        .as_u64()
                        .and_then(|length| self.offset.checked_add(length));
                } else if element == 0x10
                    && let Value::Text(uid) = &value
                {
                    transfer = Some(uid.clone());
                }
            }
            let display = if skip {
                value = format!("Binary data {length} bytes").into();
                Some(format!(
                    "(Binary data {length} bytes, use -b option to extract)"
                ))
            } else if binary && !bulky {
                value = Value::Bytes(value.to_string().into_bytes());
                None
            } else if id == 0x00280103 {
                match value.as_u64() {
                    Some(0) => Some("Unsigned".into()),
                    Some(1) => Some("Signed".into()),
                    Some(other) => Some(format!("Unknown ({other})")),
                    None => None,
                }
            } else if vr == b"UI"
                && let Value::Text(uid) = &value
            {
                catalog::UIDS
                    .binary_search_by_key(&uid.as_str(), |entry| entry.0)
                    .ok()
                    .map(|index| catalog::UIDS[index].1.to_owned())
            } else {
                None
            };
            let mut tag = Tag::new(Group::Dicom, name, value);
            tag.display = display;
            self.output.tags.push(tag);
        }
        self.warn("Error reading DICOM file (corrupted?)");
        Ok(())
    }
}

fn read_exact(input: &mut dyn Read, bytes: &mut [u8]) -> Result<bool, Error> {
    match input.read_exact(bytes) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(error) => Err(error.into()),
    }
}

fn value(vr: &[u8; 2], order: ByteOrder, data: &[u8]) -> Value {
    let width = match vr {
        b"OB" => 1,
        b"OW" | b"US" | b"SS" => 2,
        b"SL" | b"UL" | b"FL" | b"OF" => 4,
        b"FD" => 8,
        b"AT" if data.len() == 4 => {
            return format!("{:04X},{:04X}", order.u16(data), order.u16(&data[2..])).into();
        }
        _ => return text(vr, data).into(),
    };
    let mut values = data.chunks_exact(width).map(|sample| match vr {
        b"OB" => u32::from(sample[0]).into(),
        b"OW" | b"US" => u32::from(order.u16(sample)).into(),
        b"SS" => i32::from(order.u16(sample) as i16).into(),
        b"UL" => order.u32(sample).into(),
        b"SL" => (order.u32(sample) as i32).into(),
        b"FL" | b"OF" => f64::from(f32::from_bits(order.u32(sample))).into(),
        b"FD" => {
            let bytes = sample.try_into().expect("eight bytes");
            match order {
                ByteOrder::Little => f64::from_le_bytes(bytes),
                ByteOrder::Big => f64::from_be_bytes(bytes),
            }
            .into()
        }
        _ => unreachable!("numeric VR"),
    });
    let Some(first): Option<Value> = values.next() else {
        return "".into();
    };
    if values.len() == 0 {
        return first;
    }
    std::iter::once(first)
        .chain(values)
        .map(|value| value.to_string())
        .collect::<Vec<_>>()
        .join(" ")
        .into()
}

fn text(vr: &[u8; 2], data: &[u8]) -> String {
    let text = String::from_utf8_lossy(data.split(|byte| *byte == 0).next().unwrap_or_default());
    let value = if data.len().is_multiple_of(2) {
        text.strip_suffix(' ').unwrap_or(&text)
    } else {
        &text
    };
    let date = value.trim_start_matches(' ');
    let digits = |n| {
        date.as_bytes()
            .get(..n)
            .is_some_and(|s| s.iter().all(u8::is_ascii_digit))
    };
    match vr {
        b"DA" if digits(8) => format!("{}:{}:{}", &date[..4], &date[4..6], &date[6..]),
        b"TM" if digits(6) => format!("{}:{}:{}", &date[..2], &date[2..4], &date[4..]),
        b"DT" if digits(14) => format!(
            "{}:{}:{} {}:{}:{}",
            &date[..4],
            &date[4..6],
            &date[6..8],
            &date[8..10],
            &date[10..12],
            &date[12..]
        ),
        b"AE" | b"CS" | b"DS" | b"IS" | b"LO" | b"PN" | b"SH" => value.trim_matches(' ').to_owned(),
        b"LT" | b"ST" | b"UT" => value.trim_end_matches(' ').to_owned(),
        _ => value.to_owned(),
    }
}
