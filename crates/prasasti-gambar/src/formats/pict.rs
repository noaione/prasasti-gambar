//! Apple PICT picture frame and resolution, as files (512-byte header) or resources.

use std::io::{self, BufReader, Read, Seek, SeekFrom};

use super::blocks;
use crate::{ByteOrder, Diagnostic, Error, Group, Metadata, ReadOptions, Tag, Value};

#[path = "pict_opcodes.rs"]
mod opcodes;

/// Width, height and the optional extended version 2 resolution.
pub(super) type Header = (i64, i64, Option<(f64, f64)>, u64, bool);

/// Parses the picture header at offset 0 or 512, as the reference tries both.
/// The first opcode signature found decides, valid or not.
pub(super) fn parse(probe: &[u8]) -> Option<Header> {
    let found = |at| {
        let data = probe.get(at..)?;
        matches!(data.get(10..12), Some([0x11, 0x01] | [0x00, 0x11]))
            .then(|| header(data, at as u64))
    };
    found(0).or_else(|| found(512)).flatten()
}

fn header(data: &[u8], start: u64) -> Option<Header> {
    let order = ByteOrder::Big;
    let word = |at: usize| Some(order.u16(data.get(at..at + 2)?));
    let signed = |at| word(at).map(|value| i64::from(value as i16));
    let (top, left, bottom, right) = (signed(2)?, signed(4)?, signed(6)?, signed(8)?);
    let (mut width, mut height) = (right - left, bottom - top);
    let version = word(10)?;
    let resolution = match version {
        0x1101 => None,
        0x0011 => {
            let version = data.get(12..40)?;
            if version.starts_with(b"\x02\xff\x0c\x00\xff\xff") {
                None
            } else if version.starts_with(b"\x02\xff\x0c\x00\xff\xfe") {
                let fixed = |at| f64::from(order.u32(&version[at..]) as i32) / 65536.0;
                Some((fixed(8), fixed(12)))
            } else {
                return None;
            }
        }
        _ => return None,
    };
    if width <= 0 || height <= 0 {
        return None;
    }
    if let Some((x, y)) = resolution {
        if x == 0.0 || y == 0.0 {
            return None;
        }
        // extended bounds are in 72-dpi units, rounded with Perl's truncating int
        width = (width as f64 * x / 72.0 + 0.5).trunc() as i64;
        height = (height as f64 * y / 72.0 + 0.5).trunc() as i64;
    }
    let wide = version == 0x0011;
    Some((
        width,
        height,
        resolution,
        start + if wide { 40 } else { 12 },
        wide,
    ))
}

pub(super) fn read(
    input: &mut (impl Read + Seek),
    (width, height, resolution, start, wide): Header,
    options: &ReadOptions,
) -> Result<Metadata, Error> {
    let mut output = blocks::file("PICT", "PICT", "image/pict");
    let mut push = |name, value| output.tags.push(Tag::new(Group::File, name, value));
    push("ImageWidth", Value::Signed(width));
    push("ImageHeight", Value::Signed(height));
    if let Some((x, y)) = resolution {
        for (name, value) in [("XResolution", x), ("YResolution", y)] {
            push(
                name,
                if value.fract() == 0.0 {
                    Value::Signed(value as i64)
                } else {
                    Value::Float(value)
                },
            );
        }
    }
    if options.unknown_tags {
        walk(input, start, wide, options.max_metadata_bytes, &mut output)?;
    }
    Ok(output)
}

#[derive(Clone, Copy)]
enum Payload {
    Fixed(u64),
    Region,
    Pattern,
    Sized16,
    Sized32,
    Comment,
    FontName,
    Text(u64),
    Bitmap(bool, bool),
    QuickTime,
    Unsupported,
}

fn opcode(id: u16) -> Option<(&'static str, Payload)> {
    let find = |id| {
        opcodes::OPCODES
            .binary_search_by_key(&id, |&(id, ..)| id)
            .ok()
            .map(|index| (opcodes::OPCODES[index].1, opcodes::OPCODES[index].2))
    };
    find(id).or_else(|| {
        let &(first, _) = opcodes::RESERVED
            .iter()
            .find(|&&(first, last)| (first..=last).contains(&id))?;
        find(first)
    })
}

fn walk(
    input: &mut (impl Read + Seek),
    start: u64,
    wide: bool,
    budget: u64,
    output: &mut Metadata,
) -> Result<(), Error> {
    let end = input.seek(SeekFrom::End(0))?;
    input.seek(SeekFrom::Start(start))?;
    let mut picture = Picture {
        input: BufReader::new(input),
        at: start,
        consumed: start,
        end,
        budget,
    };
    let mut warning = |offset, message| {
        output.diagnostics.push(Diagnostic {
            location: None,
            offset,
            message,
        })
    };
    while picture.at < end {
        if wide && !picture.at.is_multiple_of(2) {
            picture.at += 1;
        }
        let at = picture.at;
        let id = if wide {
            picture.word()
        } else {
            picture.bytes::<1>().map(|[byte]| u16::from(byte))
        };
        let id = match id {
            Ok(id) => id,
            Err(Error::InvalidContainer(_)) => break,
            Err(error) => return Err(error),
        };
        if id == 0xff {
            return Ok(());
        }
        let Some((name, payload)) = opcode(id) else {
            break;
        };
        match picture.payload(payload, wide) {
            Ok(None) => {}
            Ok(Some(preview)) => {
                output
                    .tags
                    .push(Tag::new(Group::File, "PreviewImage", Value::Bytes(preview)))
            }
            Err(Error::InvalidContainer(_)) => {
                warning(at, format!("Error reading {name} information"));
                break;
            }
            Err(error) => return Err(error),
        }
    }
    warning(picture.at, "End of picture not found".into());
    Ok(())
}

struct Picture<'a, R> {
    input: BufReader<&'a mut R>,
    at: u64,
    consumed: u64,
    end: u64,
    budget: u64,
}

const BAD_OPCODE: Error = Error::InvalidContainer("invalid PICT opcode");

impl<R: Read + Seek> Picture<'_, R> {
    fn skip(&mut self, size: u64) -> Result<(), Error> {
        self.at = self
            .at
            .checked_add(size)
            .filter(|&at| at <= self.end)
            .ok_or(BAD_OPCODE)?;
        Ok(())
    }

    fn read(&mut self, dest: &mut [u8]) -> Result<(), Error> {
        let at = self.at;
        self.skip(dest.len() as u64)?;
        self.budget = self
            .budget
            .checked_sub(dest.len() as u64)
            .ok_or(Error::LimitExceeded("metadata bytes"))?;
        self.input
            .seek_relative(i64::try_from(at - self.consumed).map_err(|_| BAD_OPCODE)?)?;
        self.consumed = self.at;
        match self.input.read_exact(dest) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Err(BAD_OPCODE),
            Err(error) => Err(error.into()),
        }
    }

    fn bytes<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        let mut bytes = [0; N];
        self.read(&mut bytes)?;
        Ok(bytes)
    }

    fn word(&mut self) -> Result<u16, Error> {
        self.bytes().map(u16::from_be_bytes)
    }

    fn long(&mut self) -> Result<u64, Error> {
        self.bytes()
            .map(|bytes| u64::from(u32::from_be_bytes(bytes)))
    }

    fn region(&mut self) -> Result<(), Error> {
        let size = self
            .word()?
            .checked_sub(2)
            .filter(|&size| size >= 8)
            .ok_or(BAD_OPCODE)?;
        self.skip(u64::from(size))
    }

    fn pixmap(&mut self) -> Result<(u16, u64, u16), Error> {
        let map = self.bytes::<46>()?;
        let word = |at| ByteOrder::Big.u16(&map[at..]);
        let rows = i32::from(word(6) as i16) - i32::from(word(2) as i16);
        Ok((
            word(0) & 0x3fff,
            u64::try_from(rows).map_err(|_| BAD_OPCODE)?,
            word(12),
        ))
    }

    fn colors(&mut self) -> Result<(), Error> {
        self.skip(6)?;
        let count = u64::from(self.word()?) + 1;
        self.skip(8 * count)
    }

    fn pixels(&mut self, (row_bytes, rows, packing): (u16, u64, u16)) -> Result<(), Error> {
        let length = u64::from(row_bytes) * rows;
        if packing == 1 || row_bytes < 8 {
            self.skip(length)?;
        } else if packing == 2 {
            self.skip((3 * length + 2) / 4)?;
        } else {
            for _ in 0..rows {
                let size = if row_bytes > 250 {
                    u64::from(self.word()?)
                } else {
                    u64::from(self.bytes::<1>()?[0])
                };
                self.skip(size)?;
            }
        }
        Ok(())
    }

    fn payload(&mut self, kind: Payload, wide: bool) -> Result<Option<Vec<u8>>, Error> {
        match kind {
            Payload::Fixed(size) => self.skip(size)?,
            Payload::Region => self.region()?,
            Payload::Sized16 | Payload::Sized32 | Payload::Comment => {
                if matches!(kind, Payload::Comment) {
                    self.skip(2)?;
                }
                let size = if matches!(kind, Payload::Sized32) {
                    self.long()?
                } else {
                    u64::from(self.word()?)
                };
                self.skip(size)?;
            }
            Payload::Text(prefix) => {
                self.skip(prefix)?;
                let size = self.bytes::<1>()?[0];
                self.skip(u64::from(size))?;
            }
            Payload::FontName => {
                let size = self.word()?.checked_sub(3).ok_or(BAD_OPCODE)?;
                self.skip(2)?;
                let length = u16::from(self.bytes::<1>()?[0]);
                if length > size {
                    return Err(BAD_OPCODE);
                }
                self.skip(u64::from(size))?;
            }
            Payload::Pattern => {
                let kind = self.word()?;
                self.skip(8)?;
                if kind == 2 {
                    self.skip(6)?;
                } else {
                    let map = self.pixmap()?;
                    self.colors()?;
                    self.pixels(map)?;
                }
            }
            Payload::Bitmap(region, direct) => {
                if direct {
                    self.skip(4)?;
                }
                let map = if wide || direct {
                    let map = self.pixmap()?;
                    if !direct {
                        self.colors()?;
                    }
                    Some(map)
                } else {
                    self.skip(10)?;
                    None
                };
                self.skip(18)?;
                if region {
                    self.region()?;
                }
                if let Some(map) = map {
                    self.pixels(map)?;
                } else {
                    let size = self.word()?;
                    self.skip(u64::from(size))?;
                }
            }
            Payload::QuickTime => return self.preview(),
            Payload::Unsupported => return Err(BAD_OPCODE),
        }
        Ok(None)
    }

    fn preview(&mut self) -> Result<Option<Vec<u8>>, Error> {
        let length = self.long()?;
        let end = self
            .at
            .checked_add(length)
            .filter(|&end| end <= self.end)
            .ok_or(BAD_OPCODE)?;
        let outer_end = std::mem::replace(&mut self.end, end);
        let result = self.quicktime_image();
        self.end = outer_end;
        self.at = end;
        result
    }

    fn quicktime_image(&mut self) -> Result<Option<Vec<u8>>, Error> {
        let header = self.bytes::<68>()?;
        let matte = u64::from(ByteOrder::Big.u32(&header[38..]));
        let mask = u64::from(ByteOrder::Big.u32(&header[64..]));
        if matte != 0 {
            let description = self.long()?.checked_sub(4).ok_or(BAD_OPCODE)?;
            self.skip(description)?;
            self.skip(matte)?;
        }
        self.skip(mask)?;
        let description = self.bytes::<86>()?;
        let size = u64::from(ByteOrder::Big.u32(&description));
        self.skip(size.checked_sub(86).ok_or(BAD_OPCODE)?)?;
        let name = &description[51..82];
        if name.split(|&byte| byte == 0).next() != Some(b"Photo - JPEG") {
            return Ok(None);
        }
        let size = self.end - self.at;
        if size > self.budget {
            return Err(Error::LimitExceeded("metadata bytes"));
        }
        let mut preview =
            vec![0; usize::try_from(size).map_err(|_| Error::LimitExceeded("metadata bytes"))?];
        self.read(&mut preview)?;
        if matches!(preview.as_slice(), [_, 0xd8, 0xff, 0xdb, ..]) {
            preview[0] = 0xff;
        }
        Ok((preview != b"none").then_some(preview))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_file_and_resource_headers() {
        let mut resource = vec![0, 0, 0, 0, 0, 0, 0, 10, 0, 20, 0x11, 0x01];
        assert_eq!(parse(&resource), Some((20, 10, None, 12, false)));
        let mut file = vec![0; 512];
        file.append(&mut resource);
        assert_eq!(parse(&file), Some((20, 10, None, 524, false)));
        // an empty frame is not a picture
        assert_eq!(parse(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 20, 0x11, 0x01]), None);
    }
}
