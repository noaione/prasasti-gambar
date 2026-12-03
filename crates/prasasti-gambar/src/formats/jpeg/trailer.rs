//! Trailers after the JPEG end-of-image marker, found from the end of the
//! file the way the reference's `IdentifyTrailer` does.

use std::io::{Read, Seek, SeekFrom};

use crate::{Error, Group, Metadata, Tag, Value, iptc, number};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Kind {
    /// AXS File Concatenation Protocol; its directory holds absolute offsets.
    Afcp,
    FotoStation,
    PhotoMechanic,
}

pub(super) struct Trailer {
    pub kind: Kind,
    pub start: u64,
    pub end: u64,
}

fn read_at(input: &mut (impl Read + Seek), at: u64, len: usize) -> Result<Vec<u8>, Error> {
    input.seek(SeekFrom::Start(at))?;
    let mut buffer = vec![0; len];
    input.read_exact(&mut buffer)?;
    Ok(buffer)
}

/// The known trailers between `first` (the end of the image) and `end`,
/// last first. Scanning stops at data it does not recognize.
pub(super) fn scan(
    input: &mut (impl Read + Seek),
    first: u64,
    end: u64,
) -> Result<Vec<Trailer>, Error> {
    let mut found = Vec::new();
    let mut end = end;
    // shortcut: CanonVRD, MIE, Samsung, Google and the other trailers the
    // reference knows stop the scan and are copied as unknown data
    while end - first >= 12 {
        let tail = read_at(input, end - 12, 12)?;
        let start = if tail.starts_with(b"AXS!") || tail.starts_with(b"AXS*") {
            let order = tail[3];
            let at = u64::from(if order == b'!' {
                u32::from_be_bytes(tail[4..8].try_into().expect("4 bytes"))
            } else {
                u32::from_le_bytes(tail[4..8].try_into().expect("4 bytes"))
            });
            let valid = at >= first && at < end - 12 && read_at(input, at, 4)? == tail[..4];
            valid.then_some((Kind::Afcp, at))
        } else if tail.ends_with(b"\xa1\xb2\xc3\xd4") {
            // records, each ending in a tag, its size and the signature
            let mut at = end;
            while at - first >= 10 {
                let footer = read_at(input, at - 10, 10)?;
                let size = u64::from(u32::from_be_bytes(
                    footer[2..6].try_into().expect("4 bytes"),
                ));
                if footer[6..] != *b"\xa1\xb2\xc3\xd4" || size < 10 || size > at - first {
                    break;
                }
                at -= size;
            }
            (at < end).then_some((Kind::FotoStation, at))
        } else if tail.ends_with(b"cbipcbbl") {
            let size = u64::from(u32::from_be_bytes(tail[..4].try_into().expect("4 bytes")));
            (size < 0x8000_0000 && size + 12 <= end - first)
                .then(|| (Kind::PhotoMechanic, end - 12 - size))
        } else {
            None
        };
        let Some((kind, start)) = start else {
            break;
        };
        found.push(Trailer { kind, start, end });
        end = start;
    }
    Ok(found)
}

/// The reference's AFCP rewrite: the same entries with their data packed
/// after the directory, for a trailer that now starts at `new_start`.
pub(super) fn afcp_at(data: &[u8], start: u64, new_start: u64) -> Option<Vec<u8>> {
    let big = data.get(3)? == &b'!';
    let get16 = |at: usize| -> Option<u16> {
        let bytes = data.get(at..at + 2)?.try_into().ok()?;
        Some(if big {
            u16::from_be_bytes(bytes)
        } else {
            u16::from_le_bytes(bytes)
        })
    };
    let get32 = |at: usize| -> Option<u32> {
        let bytes = data.get(at..at + 4)?.try_into().ok()?;
        Some(if big {
            u32::from_be_bytes(bytes)
        } else {
            u32::from_le_bytes(bytes)
        })
    };
    let put32 = |value: u32| {
        if big {
            value.to_be_bytes()
        } else {
            value.to_le_bytes()
        }
    };
    let count = usize::from(get16(6)?);
    let directory_len = 12 * count;
    let values_at = u32::try_from(new_start)
        .ok()?
        .checked_add(12 + u32::try_from(directory_len).ok()?)?;
    let (mut directory, mut values) = (Vec::new(), Vec::new());
    for index in 0..count {
        let entry = 12 + 12 * index;
        let (size, offset) = (get32(entry + 4)?, u64::from(get32(entry + 8)?));
        let from = usize::try_from(offset.checked_sub(start)?).ok()?;
        let value = data.get(from..from.checked_add(usize::try_from(size).ok()?)?)?;
        directory.extend_from_slice(data.get(entry..entry + 4)?);
        directory.extend(put32(size));
        directory.extend(put32(
            values_at.checked_add(u32::try_from(values.len()).ok()?)?,
        ));
        values.extend_from_slice(value);
    }
    let mut out = data[..6].to_vec();
    out.extend(if big {
        u16::try_from(count).ok()?.to_be_bytes()
    } else {
        u16::try_from(count).ok()?.to_le_bytes()
    });
    out.extend([0; 4]);
    out.extend(directory);
    out.extend(values);
    out.extend_from_slice(&data[..4]);
    out.extend(put32(u32::try_from(new_start).ok()?));
    out.extend([0; 4]);
    Some(out)
}

/// Reads the tags of the trailers `scan` found. `iptc_count` numbers IPTC
/// outside APP13 as the reference's `IPTC2`, `IPTC3`, ...
pub(super) fn extract(
    input: &mut (impl Read + Seek),
    trailers: &[Trailer],
    output: &mut Metadata,
    iptc_count: &mut usize,
) -> Result<Vec<String>, Error> {
    let mut warnings = Vec::new();
    for trailer in trailers {
        let len = usize::try_from(trailer.end - trailer.start)
            .map_err(|_| Error::LimitExceeded("JPEG trailer"))?;
        let data = read_at(input, trailer.start, len)?;
        match trailer.kind {
            Kind::Afcp => afcp(&data, trailer.start, output, iptc_count, &mut warnings),
            Kind::FotoStation => foto_station(&data, output, iptc_count, &mut warnings),
            Kind::PhotoMechanic => photo_mechanic(&data[..data.len() - 12], output),
        }
    }
    Ok(warnings)
}

fn trailer_iptc(
    data: &[u8],
    output: &mut Metadata,
    iptc_count: &mut usize,
    warnings: &mut Vec<String>,
) {
    let first = output.tags.len();
    warnings.extend(iptc::extract(data, output));
    *iptc_count += 1;
    let location: Box<str> = format!("IPTC{}", *iptc_count + 1).into();
    for tag in &mut output.tags[first..] {
        tag.location = Some(location.clone());
    }
}

fn afcp(
    data: &[u8],
    start: u64,
    output: &mut Metadata,
    iptc_count: &mut usize,
    warnings: &mut Vec<String>,
) {
    let big = data[3] == b'!';
    let u16_at = |at: usize| {
        let bytes = [data[at], data[at + 1]];
        if big {
            u16::from_be_bytes(bytes)
        } else {
            u16::from_le_bytes(bytes)
        }
    };
    let u32_at = |at: usize| {
        let bytes: [u8; 4] = data[at..at + 4].try_into().expect("4 bytes");
        if big {
            u32::from_be_bytes(bytes)
        } else {
            u32::from_le_bytes(bytes)
        }
    };
    let count = usize::from(u16_at(6));
    for index in 0..count {
        let entry = 12 + 12 * index;
        let value = (entry + 12 <= data.len())
            .then(|| (u32_at(entry + 4), u64::from(u32_at(entry + 8))))
            .and_then(|(size, offset)| {
                let from = usize::try_from(offset.checked_sub(start)?).ok()?;
                data.get(from..from.checked_add(usize::try_from(size).ok()?)?)
            });
        let Some(value) = value else {
            warnings.push("Bad AFCP directory".into());
            return;
        };
        match &data[entry..entry + 4] {
            b"IPTC" => trailer_iptc(value, output, iptc_count, warnings),
            b"TEXT" => output.tags.push(Tag::new(
                Group::Afcp,
                "Text",
                String::from_utf8_lossy(value).into_owned().into(),
            )),
            // shortcut: the Nail and PrVw images are not extracted yet
            _ => {}
        }
    }
}

fn foto_station(
    data: &[u8],
    output: &mut Metadata,
    iptc_count: &mut usize,
    warnings: &mut Vec<String>,
) {
    let mut records = Vec::new();
    let mut at = data.len();
    while at >= 10 {
        let footer = &data[at - 10..at];
        let size = usize::try_from(u32::from_be_bytes(
            footer[2..6].try_into().expect("4 bytes"),
        ))
        .unwrap_or(usize::MAX);
        if size < 10 || size > at {
            break;
        }
        records.push((
            u16::from_be_bytes([footer[0], footer[1]]),
            &data[at - size..at - 10],
        ));
        at -= size;
    }
    // the reference reads the records from the last one back
    for (tag, record) in records {
        match tag {
            1 => trailer_iptc(record, output, iptc_count, warnings),
            2 => soft_edit(record, output),
            3 => output.tags.push(Tag::new(
                Group::FotoStation,
                "ThumbnailImage",
                Value::Bytes(record.to_vec()),
            )),
            4 => output.tags.push(Tag::new(
                Group::FotoStation,
                "PreviewImage",
                Value::Bytes(record.to_vec()),
            )),
            _ => {}
        }
    }
}

fn number_tag(group: Group, name: &str, value: f64, display: Option<String>) -> Tag {
    let mut tag = Tag::new(group, name, Value::Float(value));
    tag.display = Some(display.unwrap_or_else(|| number::perl(value)));
    tag
}

fn soft_edit(record: &[u8], output: &mut Metadata) {
    for (index, word) in record.as_chunks::<4>().0.iter().enumerate() {
        let raw = f64::from(i32::from_be_bytes(*word));
        let percent = |value: f64| Some(format!("{}%", number::perl(value)));
        let (name, value, display) = match index {
            0 => ("OriginalImageWidth", raw, None),
            1 => ("OriginalImageHeight", raw, None),
            2 => ("ColorPlanes", raw, None),
            3 => ("XYResolution", raw / 1000.0, None),
            4 => (
                "Rotation",
                if raw == 0.0 { 0.0 } else { 360.0 - raw / 100.0 },
                None,
            ),
            6 => ("CropLeft", raw / 1000.0, percent(raw / 1000.0)),
            7 => ("CropTop", raw / 1000.0, percent(raw / 1000.0)),
            8 => ("CropRight", raw / 1000.0, percent(raw / 1000.0)),
            9 => ("CropBottom", raw / 1000.0, percent(raw / 1000.0)),
            11 => ("CropRotation", -raw / 100.0 + 0.0, None),
            _ => continue,
        };
        output
            .tags
            .push(number_tag(Group::FotoStation, name, value, display));
    }
}

fn photo_mechanic(data: &[u8], output: &mut Metadata) {
    let (fields, _) = iptc::fields(data);
    for field in fields.iter().filter(|field| field.record == 2) {
        let Ok(word) = <[u8; 4]>::try_from(field.data) else {
            continue;
        };
        let raw = f64::from(i32::from_be_bytes(word));
        let crop = |name| (name, raw / 655.36, Some(format!("{:.3}%", raw / 655.36)));
        let lookup = |names: &[&str]| {
            Some(
                names
                    .get(raw as usize)
                    .filter(|_| raw >= 0.0)
                    .map_or_else(|| format!("Unknown ({raw})"), |name| (*name).to_owned()),
            )
        };
        let (name, value, display) = match field.id {
            209 => crop("RawCropLeft"),
            210 => crop("RawCropTop"),
            211 => crop("RawCropRight"),
            212 => crop("RawCropBottom"),
            213 => ("ConstrainedCropWidth", raw, None),
            214 => ("ConstrainedCropHeight", raw, None),
            215 => ("FrameNum", raw, None),
            216 => ("Rotation", raw, lookup(&["0", "90", "180", "270"])),
            217 => ("CropLeft", raw, None),
            218 => ("CropTop", raw, None),
            219 => ("CropRight", raw, None),
            220 => ("CropBottom", raw, None),
            221 => ("Tagged", raw, lookup(&["No", "Yes"])),
            222 => (
                "ColorClass",
                raw,
                lookup(&[
                    "0 (None)",
                    "1 (Winner)",
                    "2 (Winner alt)",
                    "3 (Superior)",
                    "4 (Superior alt)",
                    "5 (Typical)",
                    "6 (Typical alt)",
                    "7 (Extras)",
                    "8 (Trash)",
                ]),
            ),
            223 => ("Rating", raw, None),
            236 => crop("PreviewCropLeft"),
            237 => crop("PreviewCropTop"),
            238 => crop("PreviewCropRight"),
            239 => crop("PreviewCropBottom"),
            _ => continue,
        };
        output
            .tags
            .push(number_tag(Group::PhotoMechanic, name, value, display));
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    /// A big-endian AFCP block at `start` with one `TEXT` entry.
    fn afcp(start: u32) -> Vec<u8> {
        let mut out = b"AXS!\x01\x00\x00\x01\0\0\0\0TEXT".to_vec();
        out.extend(2u32.to_be_bytes());
        out.extend((start + 24).to_be_bytes());
        out.extend(b"hi");
        out.extend(b"AXS!");
        out.extend(start.to_be_bytes());
        out.extend([0; 4]);
        out
    }

    #[test]
    fn finds_trailers_from_the_end() {
        let mut file = vec![0xff, 0xd9];
        file.extend(afcp(2));
        let mut mechanic = b"\x1c\x02\xdd\x00\x04\0\0\0\x01".to_vec();
        mechanic.extend(9u32.to_be_bytes());
        mechanic.extend(b"cbipcbbl");
        file.extend(&mechanic);
        let found = scan(&mut Cursor::new(&file), 2, file.len() as u64).unwrap();
        let kinds: Vec<_> = found.iter().map(|t| (t.kind, t.start)).collect();
        assert_eq!(kinds, [(Kind::PhotoMechanic, 40), (Kind::Afcp, 2)]);

        let mut output = Metadata::default();
        extract(&mut Cursor::new(&file), &found, &mut output, &mut 0).unwrap();
        let tagged = output
            .tags
            .iter()
            .find(|tag| tag.name() == "Tagged")
            .unwrap();
        assert_eq!(tagged.display_value(), "Yes");
        assert!(output.tags.iter().any(|tag| tag.name() == "Text"));
    }

    #[test]
    fn afcp_moves_its_offsets() {
        assert_eq!(afcp_at(&afcp(100), 100, 130).unwrap(), afcp(130));
    }
}
