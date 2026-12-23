//! The `jbrd` box of a JPEG XL file made from a JPEG, after ExifTool 13.70's
//! `JXL.pm`. The JPEG's main EXIF and XMP stay in their boxes and the rest of
//! its metadata is in a Brotli stream here. Reading and writing go through the
//! JPEG's header rebuilt from both, so they behave as they do on the JPEG.
//!
//! Unlike ExifTool, the header is rebuilt in its original order, so an edit
//! moves nothing else; see `docs/exiftool-bugs.md`.

use std::io::{Cursor, Read, Seek, Write};
use std::ops::Range;

use super::{BoxHeader, JXL, brotli, encode, is_box, lookup, metadata, removes_reconstruction};
use crate::formats::{
    blocks::{self, Family},
    boxes, jpeg, jumbf,
};
use crate::{
    Diagnostic, Edit, EditOutcome, Error, Group, Metadata, ReadOptions, WriteOptions, WriteReport,
    xmp,
};

/// The stand-in for the image of a rebuilt JPEG: a scan, its data and the end
/// marker.
const DUMMY_SCAN: &[u8] =
    b"\xff\xda\x00\x0c\x03\x01\x00\x02\x11\x03\x11\x00\x3f\x00\xb3\x00\x1f\xff\xd9";
/// Starts the APP14 segment standing in for a marker that has no segment here.
const PLACEHOLDER: &[u8] = b"jbrd\0";
/// The longest scan stood in for.
const MAX_PADDING: usize = 1 << 26;
const DAMAGED: Error = Error::InvalidContainer("damaged JPEG reconstruction data");

/// The choices of a two-bit selector: how many bits follow, and what to add.
type Choices = [(u32, u32); 4];
const APP_KIND: Choices = [(0, 0), (0, 1), (1, 2), (2, 4)];
const RUN_COUNT: Choices = [(0, 0), (2, 1), (4, 4), (16, 20)];
const RUN: Choices = [(0, 0), (3, 1), (5, 9), (28, 41)];
const TAIL: Choices = [(0, 0), (8, 1), (16, 257), (22, 65793)];

/// Reads a bit stream, least significant bit first.
struct Bits<'a> {
    data: &'a [u8],
    at: usize,
}

impl Bits<'_> {
    fn get(&mut self, count: u32) -> Result<u32, Error> {
        let mut value = 0;
        for bit in 0..count {
            let byte = self.data.get(self.at / 8).ok_or(DAMAGED)?;
            value |= u32::from((byte >> (self.at % 8)) & 1) << bit;
            self.at += 1;
        }
        Ok(value)
    }

    fn select(&mut self, choices: Choices) -> Result<u32, Error> {
        let (count, add) = choices[self.get(2)? as usize];
        Ok(self.get(count)? + add)
    }

    fn skip(&mut self, count: usize) {
        self.at += count;
    }
}

#[derive(Default)]
struct BitWriter {
    data: Vec<u8>,
    at: usize,
}

impl BitWriter {
    fn push(&mut self, value: u32, count: u32) {
        for bit in 0..count {
            if self.at.is_multiple_of(8) {
                self.data.push(0);
            }
            self.data[self.at / 8] |= (((value >> bit) & 1) as u8) << (self.at % 8);
            self.at += 1;
        }
    }

    /// The first choice that holds `value`.
    fn select(&mut self, choices: Choices, value: usize) -> Result<(), Error> {
        for (index, (count, add)) in (0..).zip(choices) {
            if let Some(rest) = u32::try_from(value).ok().and_then(|v| v.checked_sub(add))
                && u64::from(rest) < 1 << count
            {
                self.push(index, 2);
                self.push(rest, count);
                return Ok(());
            }
        }
        Err(Error::UnsafeRewrite(
            "too large for JPEG reconstruction data",
        ))
    }

    fn copy(&mut self, source: &[u8], range: Range<usize>) {
        for at in range {
            self.push(u32::from((source[at / 8] >> (at % 8)) & 1), 1);
        }
    }
}

/// What is kept for a marker of the original JPEG.
enum Stored {
    /// An APP segment: the marker, length and data.
    App(Vec<u8>),
    /// An ICC segment of this stored length, whose data is in the codestream.
    Icc(usize),
    /// The main EXIF and XMP, which are in their boxes.
    Exif,
    Xmp,
    /// A comment segment: the marker, length and data.
    Comment(Vec<u8>),
    /// Any other marker.
    Other,
}

/// What a `jbrd` box holds of the original JPEG.
struct Jbrd {
    data: Vec<u8>,
    grey: u32,
    markers: Vec<(u8, Stored)>,
    /// The bit positions where the comment lengths end, the tail length
    /// starts and ends, and the bit stream ends.
    marks: [usize; 4],
    intermarkers: Vec<u8>,
    tail: Vec<u8>,
}

impl Jbrd {
    /// `Process_jbrd`.
    fn parse(data: Vec<u8>, budget: &mut u64) -> Result<Self, Error> {
        let mut bits = Bits { data: &data, at: 0 };
        let grey = bits.get(1)?;
        let mut markers = Vec::new();
        while markers.last() != Some(&0xd9) {
            // placeholders number the markers in 16 bits
            if markers.len() > usize::from(u16::MAX) {
                return Err(DAMAGED);
            }
            markers.push(0xc0 + bits.get(6)? as u8);
        }
        let count = |wanted: fn(u8) -> bool| markers.iter().filter(|&&m| wanted(m)).count();
        let mut apps = Vec::new();
        for _ in 0..count(|marker| marker & 0xf0 == 0xe0) {
            let kind = bits.select(APP_KIND)?;
            apps.push((kind, bits.get(16)? as usize + 1));
        }
        let mut comments = Vec::new();
        for _ in 0..count(|marker| marker == 0xfe) {
            comments.push(bits.get(16)? as usize + 1);
        }
        let comments_end = bits.at;
        // quantization, component and Huffman tables, scans and restarts
        let tables = bits.get(2)? as usize + 1;
        bits.skip(4 * tables);
        let components = match bits.get(2)? {
            3 => {
                let components = bits.get(2)? as usize + 1;
                bits.skip(8 * components);
                components
            }
            0 => 1,
            _ => 3,
        };
        bits.skip(2 * components);
        for _ in 0..bits.select([(0, 4), (3, 2), (4, 10), (6, 26)])? {
            bits.skip(4);
            let mut values = 0;
            for _ in 0..17 {
                values += bits.select([(0, 0), (0, 1), (3, 2), (8, 0)])?;
            }
            for _ in 0..values {
                bits.select([(2, 0), (2, 4), (4, 8), (8, 1)])?;
            }
        }
        let scans = count(|marker| marker == 0xda);
        for _ in 0..scans {
            let components = bits.get(2)? as usize + 1;
            bits.skip(20 + 6 * components);
            bits.select([(0, 0), (0, 1), (0, 2), (3, 3)])?;
        }
        if markers.contains(&0xdd) {
            bits.skip(16);
        }
        for _ in 0..scans {
            for _ in 0..bits.select(RUN_COUNT)? {
                bits.select(RUN)?;
            }
            for _ in 0..bits.select(RUN_COUNT)? {
                bits.select([(0, 1), (2, 2), (4, 5), (8, 20)])?;
                bits.select(RUN)?;
            }
        }
        let mut inter = 0;
        for _ in 0..count(|marker| marker == 0xff) {
            inter += bits.get(16)? as usize;
        }
        let tail_start = bits.at;
        let tail = bits.select(TAIL)? as usize;
        let tail_end = bits.at;
        if bits.get(1)? == 1 {
            let padding = bits.get(24)? as usize;
            bits.skip(padding);
        }
        let marks = [comments_end, tail_start, tail_end, bits.at];

        let compressed = data.get(marks[3].div_ceil(8)..).ok_or(DAMAGED)?;
        let kept = apps.iter().filter(|(kind, _)| *kind == 0);
        let total =
            kept.map(|(_, len)| len).sum::<usize>() + comments.iter().sum::<usize>() + inter + tail;
        let plain = if total == 0 {
            Vec::new()
        } else if total as u64 > *budget {
            return Err(Error::LimitExceeded("JPEG reconstruction data"));
        } else {
            brotli(compressed, budget)?
        };
        if plain.len() != total {
            return Err(DAMAGED);
        }
        let mut rest = plain.as_slice();
        let mut take = |len: usize| {
            let (part, left) = rest.split_at(len);
            rest = left;
            part.to_vec()
        };
        // the payload holds every APP segment before the first comment
        let mut apps = apps
            .into_iter()
            .map(|(kind, len)| match kind {
                0 => Ok(Stored::App(take(len))),
                1 => Ok(Stored::Icc(len)),
                2 => Ok(Stored::Exif),
                3 => Ok(Stored::Xmp),
                _ => Err(DAMAGED),
            })
            .collect::<Result<Vec<_>, _>>()?
            .into_iter();
        let mut comments = (comments.into_iter())
            .map(|len| Stored::Comment(take(len)))
            .collect::<Vec<_>>()
            .into_iter();
        let markers = (markers.into_iter())
            .map(|marker| {
                let stored = match marker {
                    0xe0..=0xef => apps.next(),
                    0xfe => comments.next(),
                    _ => None,
                };
                (marker, stored.unwrap_or(Stored::Other))
            })
            .collect();
        let intermarkers = take(inter);
        let tail = take(tail);
        Ok(Self {
            data,
            grey,
            markers,
            marks,
            intermarkers,
            tail,
        })
    }

    /// Where the header ends: at the first scan.
    fn scan(&self) -> usize {
        let scan = self.markers.iter().position(|(marker, _)| *marker == 0xda);
        scan.unwrap_or(self.markers.len() - 1)
    }

    fn header(&self) -> &[(u8, Stored)] {
        &self.markers[..self.scan()]
    }

    /// The JPEG's header and trailer around a stand-in scan, returned with the
    /// scan. `exif` is the TIFF structure and `xmp` the packet of the metadata
    /// boxes.
    fn jpeg(&self, exif: Option<&[u8]>, xmp: Option<&[u8]>) -> Result<(Vec<u8>, Vec<u8>), Error> {
        let app1 = |header: &[u8], data: &[u8]| {
            let len = u16::try_from(2 + header.len() + data.len()).map_err(|_| {
                Error::UnsafeRewrite("a metadata box too large for a recoverable JPEG")
            })?;
            Ok::<_, Error>([&[0xff, 0xe1], &len.to_be_bytes()[..], header, data].concat())
        };
        let mut exif = exif.map(|data| app1(jpeg::EXIF_ID, data)).transpose()?;
        let mut xmp = xmp.map(|data| app1(jpeg::XMP_ID, data)).transpose()?;
        let mut segments = Vec::new();
        for (index, (_, stored)) in self.header().iter().enumerate() {
            segments.extend(match stored {
                Stored::App(segment) | Stored::Comment(segment) => {
                    Some([&[0xff], segment.as_slice()].concat())
                }
                Stored::Exif => exif.take(),
                Stored::Xmp => xmp.take(),
                Stored::Icc(_) | Stored::Other => {
                    let mut segment = vec![0xff, 0xee, 0, 9];
                    segment.extend(PLACEHOLDER);
                    // bounded by `parse`
                    segment.extend((index as u16).to_be_bytes());
                    Some(segment)
                }
            });
        }
        // a box that no marker stands for goes where a JPEG has it
        let at = segments.iter().take_while(|s| s[1] == 0xe0).count();
        for missing in [xmp, exif].into_iter().flatten() {
            segments.insert(at, missing);
        }
        let mut out = vec![0xff, 0xd8];
        out.extend(segments.concat());
        // pad the scan so that offsets into the trailer hold, here and after
        // an edit moves it
        let shortest = out.len() + DUMMY_SCAN.len();
        let padding = tail_start(&segments, &self.tail)
            .and_then(|start| start.checked_sub(shortest))
            .unwrap_or(0);
        if padding > MAX_PADDING {
            return Err(Error::LimitExceeded("JPEG scan before a trailer"));
        }
        let (data, end) = DUMMY_SCAN.split_at(DUMMY_SCAN.len() - 2);
        let mut scan = data.to_vec();
        scan.resize(data.len() + padding, 0);
        scan.extend(end);
        out.extend(&scan);
        out.extend(&self.tail);
        Ok((out, scan))
    }

    /// `Write_jbrd`: this box again for the edited JPEG, and the TIFF
    /// structure and XMP packet that go in the boxes after it.
    fn rebuild(&self, jpeg: &[u8], scan: &[u8]) -> Result<Rebuilt, Error> {
        const BROKEN: Error =
            Error::UnsafeRewrite("the edited JPEG cannot be stored as reconstruction data");
        let mut stream = Stream::default();
        let (mut exif, mut xmp) = (None, None);
        stream.bits.push(self.grey, 1);
        let header = self.header();
        let mut placed = vec![false; header.len()];
        let mut at = 2;
        loop {
            let Some(&[0xff, marker]) = jpeg.get(at..at + 2) else {
                return Err(BROKEN);
            };
            at += 2;
            match marker {
                0xda if jpeg[at - 2..].starts_with(scan) => break,
                0xe0..=0xef | 0xfe => {}
                _ => return Err(BROKEN),
            }
            let len = jpeg.get(at..at + 2).ok_or(BROKEN)?;
            let len = usize::from(u16::from_be_bytes([len[0], len[1]]));
            let segment = jpeg.get(at - 1..at + len).filter(|_| len >= 2);
            let segment = segment.ok_or(BROKEN)?;
            let body = &segment[3..];
            at += len;
            if marker == 0xee && body.len() == 7 && body.starts_with(PLACEHOLDER) {
                let index = usize::from(u16::from_be_bytes([body[5], body[6]]));
                let (marker, stored) = header.get(index).ok_or(BROKEN)?;
                stream.stored(*marker, stored)?;
                placed[index] = true;
            } else if marker == 0xfe {
                stream.comment(marker, segment);
            } else if exif.is_none() && marker == 0xe1 && body.starts_with(jpeg::EXIF_ID) {
                let tiff = &body[jpeg::EXIF_ID.len()..];
                // the box kinds store the segment length
                stream.app(marker, 2, segment.len() - 1)?;
                exif = Some(tiff.to_vec());
            } else if xmp.is_none() && marker == 0xe1 && body.starts_with(jpeg::XMP_ID) {
                stream.app(marker, 3, segment.len() - 1)?;
                xmp = Some(body[jpeg::XMP_ID.len()..].to_vec());
            } else {
                stream.stored(marker, &Stored::App(segment.to_vec()))?;
            }
        }
        // the writer drops no placeholder on purpose; losing one would lose a
        // table or the ICC profile
        for (index, (marker, stored)) in header.iter().enumerate() {
            if !placed[index] && matches!(stored, Stored::Icc(_) | Stored::Other) {
                stream.stored(*marker, stored)?;
            }
        }
        // the writer leaves what comes after the first scan alone
        for (marker, stored) in &self.markers[self.scan()..] {
            stream.stored(*marker, stored)?;
        }
        let tail = &jpeg[at - 2 + scan.len()..];
        let mut payload = stream.payload;
        payload.extend(stream.comments);
        payload.extend(&self.intermarkers);
        payload.extend(tail);
        let mut bits = stream.bits;
        bits.copy(&stream.app_bits.data, 0..stream.app_bits.at);
        bits.copy(&stream.comment_bits.data, 0..stream.comment_bits.at);
        bits.copy(&self.data, self.marks[0]..self.marks[1]);
        bits.select(TAIL, tail.len())?;
        bits.copy(&self.data, self.marks[2]..self.marks[3]);
        let mut jbrd = bits.data;
        if payload.is_empty() {
            // an empty Brotli stream
            jbrd.push(0x3b);
        } else {
            let mut writer = ::brotli::CompressorWriter::new(&mut jbrd, 4096, 11, 22);
            writer.write_all(&payload)?;
        }
        Ok(Rebuilt { jbrd, exif, xmp })
    }
}

/// The parts of a new `jbrd` box that follow its segments.
#[derive(Default)]
struct Stream {
    bits: BitWriter,
    app_bits: BitWriter,
    comment_bits: BitWriter,
    payload: Vec<u8>,
    comments: Vec<u8>,
}

impl Stream {
    fn marker(&mut self, marker: u8) {
        self.bits.push(u32::from(marker - 0xc0), 6);
    }

    fn app(&mut self, marker: u8, kind: usize, len: usize) -> Result<(), Error> {
        self.marker(marker);
        self.app_bits.select(APP_KIND, kind)?;
        self.app_bits.push(len as u32, 16);
        Ok(())
    }

    fn comment(&mut self, marker: u8, segment: &[u8]) {
        self.marker(marker);
        self.comment_bits.push(segment.len() as u32 - 1, 16);
        self.comments.extend(segment);
    }

    /// A marker kept as it was.
    fn stored(&mut self, marker: u8, stored: &Stored) -> Result<(), Error> {
        match stored {
            Stored::App(segment) => {
                self.app(marker, 0, segment.len() - 1)?;
                self.payload.extend(segment);
            }
            Stored::Icc(len) => self.app(marker, 1, len - 1)?,
            Stored::Comment(segment) => self.comment(marker, segment),
            Stored::Other => self.marker(marker),
            // only one segment of each can be in a box, and that is before
            // the first scan
            Stored::Exif | Stored::Xmp => {}
        }
        Ok(())
    }
}

struct Rebuilt {
    jbrd: Vec<u8>,
    exif: Option<Vec<u8>>,
    xmp: Option<Vec<u8>>,
}

/// Where the trailer starts in the original file, as offsets into it tell.
fn tail_start(segments: &[Vec<u8>], tail: &[u8]) -> Option<usize> {
    mpf_tail_start(segments, tail).or_else(|| afcp_tail_start(tail))
}

/// MPF places images relative to its own segment.
fn mpf_tail_start(segments: &[Vec<u8>], tail: &[u8]) -> Option<usize> {
    let mut at: usize = 2;
    for segment in segments {
        if segment[1] == 0xe2 && segment.get(4..8) == Some(b"MPF\0") {
            let (_, images) = jpeg::image_starts(&segment[8..])?;
            let offsets = images.iter().map(|&(_, start, _)| start as usize);
            let offsets: Vec<_> = offsets.filter(|&start| start > 0).collect();
            let first = *offsets.iter().min()?;
            // a pointer past the trailer says nothing
            let images_at = |from: usize| {
                offsets.iter().all(|&offset| {
                    (tail.get(from.saturating_add(offset - first)..))
                        .is_none_or(|data| data.starts_with(b"\xff\xd8"))
                })
            };
            let found = (0..tail.len()).find(|&from| images_at(from))?;
            // past the marker, length and `MPF\0`
            return (at + 8).checked_add(first)?.checked_sub(found);
        }
        at += segment.len();
    }
    None
}

/// AFCP stores the position of its header in the file.
fn afcp_tail_start(tail: &[u8]) -> Option<usize> {
    let footer = tail.windows(3).rposition(|word| word == b"AXS")?;
    let start = jpeg::trailer::afcp_start(tail.get(footer..)?)?;
    let kind = tail.get(footer..footer + 4)?;
    let header = tail.windows(4).position(|word| word == kind)?;
    usize::try_from(start).ok()?.checked_sub(header)
}

/// Whether a stored segment is an APP1 whose data starts with `id`.
fn is_app1(app: &[u8], id: &[u8]) -> bool {
    app.first() == Some(&0xe1) && app.get(3..).is_some_and(|data| data.starts_with(id))
}

/// Where the parts of a file with reconstruction data are.
pub(super) struct Layout {
    /// The first box of the image.
    image: usize,
    jbrd: usize,
    /// The metadata boxes of the JPEG: all those before the image, and after
    /// it the first of a kind that has none before, as jixel writes XMP.
    deferred: Vec<usize>,
    exif: Option<usize>,
    xmp: Option<usize>,
}

impl Layout {
    /// `None` without a `jbrd` box before the image: the reference ignores one
    /// anywhere else.
    pub(super) fn find(
        input: &mut (impl Read + Seek),
        list: &[BoxHeader],
    ) -> Result<Option<Self>, Error> {
        if !list.iter().any(|item| &item.id == b"jbrd") {
            return Ok(None);
        }
        let (mut jbrd, mut image) = (None, None);
        let (mut deferred, mut exif, mut xmp) = (Vec::new(), None, None);
        for (index, item) in list.iter().enumerate() {
            let last_part = &item.id == b"jxlp"
                && !item.data.is_empty()
                && blocks::bytes(input, item.data.start..item.data.start + 1, &mut 1)?[0] & 0x80
                    != 0;
            if image.is_none() && (&item.id == b"jxlc" || last_part) {
                image = Some(index);
            } else if &item.id == b"jbrd" && image.is_none() {
                jbrd = Some(index);
            } else if let Some((family, _)) = lookup(input, item, true)? {
                let slot = match family {
                    Family::Exif => &mut exif,
                    _ => &mut xmp,
                };
                if image.is_none() || slot.is_none() {
                    deferred.push(index);
                    *slot = Some(index);
                }
            }
        }
        Ok(image.zip(jbrd).map(|(image, jbrd)| Self {
            image,
            jbrd,
            deferred,
            exif,
            xmp,
        }))
    }

    pub(super) fn defers(&self, index: usize) -> bool {
        self.deferred.contains(&index)
    }

    pub(super) fn deferred(&self) -> &[usize] {
        &self.deferred
    }

    pub(super) fn image(&self) -> usize {
        self.image
    }
}

/// The reconstruction data and what the metadata boxes hold.
struct Parts {
    jbrd: Jbrd,
    /// The TIFF structure of the `Exif` box, and whether it is compressed.
    exif: Option<(Vec<u8>, bool)>,
    xmp: Option<(Vec<u8>, bool)>,
}

fn contents(
    input: &mut (impl Read + Seek),
    list: &[BoxHeader],
    index: Option<usize>,
    budget: &mut u64,
) -> Result<Option<(Vec<u8>, bool)>, Error> {
    let Some(item) = index.map(|index| &list[index]) else {
        return Ok(None);
    };
    let Some((family, prefix)) = lookup(input, item, true)? else {
        return Ok(None);
    };
    let (data, ..) = metadata(input, item, family, prefix, true, budget)?;
    Ok(Some((data, &item.id == b"brob")))
}

fn parts(
    input: &mut (impl Read + Seek),
    list: &[BoxHeader],
    layout: &Layout,
    budget: &mut u64,
) -> Result<Parts, Error> {
    let data = blocks::bytes(input, list[layout.jbrd].data.clone(), budget)?;
    Ok(Parts {
        jbrd: Jbrd::parse(data, budget)?,
        exif: contents(input, list, layout.exif, budget)?,
        xmp: contents(input, list, layout.xmp, budget)?,
    })
}

impl Parts {
    fn jpeg(&self) -> Result<(Vec<u8>, Vec<u8>), Error> {
        self.jbrd.jpeg(
            self.exif.as_ref().map(|(data, _)| data.as_slice()),
            self.xmp.as_ref().map(|(data, _)| data.as_slice()),
        )
    }
}

/// Adds the metadata of the rebuilt JPEG. `false` when it cannot be rebuilt,
/// which leaves the metadata boxes to be read on their own.
pub(super) fn read(
    input: &mut (impl Read + Seek),
    list: &[BoxHeader],
    layout: &Layout,
    output: &mut Metadata,
    options: &ReadOptions,
) -> bool {
    let mut budget = options.max_metadata_bytes;
    let read = parts(input, list, layout, &mut budget)
        .and_then(|parts| parts.jpeg())
        .and_then(|(data, _)| jpeg::read(&mut Cursor::new(data), options));
    match read {
        Ok(found) => {
            output.tags.extend(found.tags.into_iter().filter(|tag| {
                tag.group() != Group::Composite
                    && !(tag.group() == Group::File
                        && matches!(tag.name(), "FileType" | "FileTypeExtension" | "MIMEType"))
            }));
            output.diagnostics.extend(found.diagnostics);
            true
        }
        Err(error) => {
            output.diagnostics.push(Diagnostic {
                location: None,
                offset: list[layout.jbrd].span.start,
                message: error.to_string(),
            });
            false
        }
    }
}

/// Edits the rebuilt JPEG, then stores it again.
pub(super) fn rewrite(
    input: &mut (impl Read + Seek),
    output: &mut impl Write,
    list: &[BoxHeader],
    layout: &Layout,
    len: u64,
    edits: &[Edit],
    options: &WriteOptions,
) -> Result<WriteReport, Error> {
    // shortcut: the reference also edits a second box of a kind after the
    // image on its own; no encoder writes one there
    for (index, item) in list.iter().enumerate().skip(layout.image) {
        if !layout.defers(index) && lookup(input, item, true)?.is_some() {
            return Err(Error::UnsafeRewrite(
                "metadata after the image of a JPEG reconstruction",
            ));
        }
    }
    let mut budget = ReadOptions::default().max_metadata_bytes;
    let parts = parts(input, list, layout, &mut budget)?;
    let mut outcomes = vec![EditOutcome::Absent; edits.len()];
    let (mut kept, mut positions) = (Vec::new(), Vec::new());
    let mut removes_jumb = false;
    let mut has_jumb = vec![false; list.len()];
    let mut has_gain = vec![false; list.len()];
    for (index, item) in list.iter().enumerate() {
        has_jumb[index] = is_box(input, item, b"jumb")?;
        has_gain[index] = is_box(input, item, b"jhgm")?;
    }
    let mut removes_gain = false;
    for (index, edit) in edits.iter().enumerate() {
        // ICC is in the codestream, and JUMBF is left alone as elsewhere
        if jumbf::removes_all(edit)
            || matches!(edit, Edit::Set(selector, _) | Edit::Remove(selector)
                if crate::icc::writes(selector))
        {
            continue;
        }
        if edit.is_clear_all() && !edit.keeps_block(crate::KeepBlock::Jumbf) {
            removes_jumb = has_jumb.contains(&true);
            if removes_jumb {
                outcomes[index] = EditOutcome::Applied;
            }
        }
        if edit.is_clear_all() && options.remove_gain_maps && has_gain.contains(&true) {
            removes_gain = true;
            outcomes[index] = EditOutcome::Applied;
        }
        kept.push(edit.clone());
        positions.push(index);
    }
    let (source, scan) = parts.jpeg()?;
    let mut edited = Vec::new();
    let mut options = options.clone();
    // compressed XMP is not padded
    options.compact_xmp = parts.xmp.as_ref().is_some_and(|(_, brob)| *brob);
    let report = jpeg::rewrite(&mut Cursor::new(&source), &mut edited, &kept, &options)?;
    for (index, outcome) in positions.into_iter().zip(&report.outcomes) {
        if *outcome == EditOutcome::Applied {
            outcomes[index] = EditOutcome::Applied;
        }
    }
    let changed = report.changed();
    let warnings = report.warnings;
    let report = WriteReport { outcomes, warnings };
    if !report.changed() {
        boxes::copy(input, output, 0..len)?;
        return Ok(report);
    }
    // the boxes of the JPEG, rewritten where the reference puts them
    let mut replaced = Vec::new();
    if changed {
        let rebuilt = parts.jbrd.rebuild(&edited, &scan)?;
        boxes::append(&mut replaced, b"jbrd", &rebuilt.jbrd)?;
        for (family, data, old) in [
            (Family::Exif, rebuilt.exif, &parts.exif),
            (Family::Xmp, rebuilt.xmp, &parts.xmp),
        ] {
            if let Some(data) = data {
                let compressed = old.as_ref().is_some_and(|(_, brob)| *brob);
                replaced.extend(encode(family, &data, true, compressed, b"\0\0\0\0")?);
            }
        }
    }
    output.write_all(JXL)?;
    for (index, item) in list.iter().enumerate() {
        if changed && index == layout.image {
            output.write_all(&replaced)?;
        }
        let ours = changed && (index == layout.jbrd || layout.defers(index));
        let dropped = removes_jumb && has_jumb[index] || removes_gain && has_gain[index];
        if !(ours || dropped) {
            boxes::copy(input, output, item.span.clone())?;
        }
    }
    Ok(report)
}

/// Removes `jbrd`, which leaves a plain JPEG XL file, then applies the other
/// edits to it. The extended EXIF and XMP kept in `jbrd` move to their boxes;
/// the rest of what it holds is for the JPEG only.
pub(super) fn remove(
    input: &mut (impl Read + Seek),
    output: &mut impl Write,
    list: &[BoxHeader],
    layout: &Layout,
    edits: &[Edit],
    options: &WriteOptions,
) -> Result<WriteReport, Error> {
    let mut budget = ReadOptions::default().max_metadata_bytes;
    // damaged data holds nothing that could be moved
    let parts = parts(input, list, layout, &mut budget).ok();
    let mut warnings = Vec::new();
    let mut merged = Vec::new();
    if let Some(parts) = &parts {
        let segments = parts.jbrd.markers.iter();
        let apps = segments.filter_map(|(_, stored)| match stored {
            Stored::App(app) => Some(app),
            _ => None,
        });
        // a second EXIF block, with a TIFF header of its own, is not part of
        // the first
        let moved = |app: &[u8]| {
            is_app1(app, jpeg::XMP_EXTENSION_ID)
                || is_app1(app, jpeg::EXIF_ID) && !jpeg::is_tiff(&app[3 + jpeg::EXIF_ID.len()..])
        };
        let lost = !parts.jbrd.tail.is_empty()
            || (parts.jbrd.markers.iter()).any(|(_, s)| matches!(s, Stored::Comment(_)))
            || apps.clone().any(|app| {
                !(moved(app) || app.get(3..).is_some_and(|data| data.starts_with(b"JFIF\0")))
            });
        if lost {
            warnings
                .push("Removed comments, APP segments or a trailer that only the JPEG had".into());
        }
        let extensions = |id: &'static [u8]| {
            (apps.clone())
                .filter(move |app| is_app1(app, id) && moved(app))
                .map(|app| &app[3..])
        };
        if let (Some(index), Some((tiff, compressed))) = (layout.exif, &parts.exif) {
            let mut data = tiff.clone();
            for more in extensions(jpeg::EXIF_ID) {
                data.extend(&more[jpeg::EXIF_ID.len()..]);
            }
            if data.len() > tiff.len() {
                let data = encode(Family::Exif, &data, true, *compressed, b"\0\0\0\0")?;
                merged.push((index, data));
            }
        }
        let extended: Vec<_> = extensions(jpeg::XMP_EXTENSION_ID)
            .map(|data| (0, data.to_vec()))
            .collect();
        if let (Some(index), Some((packet, compressed))) = (layout.xmp, &parts.xmp)
            && !extended.is_empty()
        {
            let main = [(0, [jpeg::XMP_ID, packet].concat())];
            let joined = jpeg::join_extended_xmp(&main, &extended, &mut warnings)?;
            // one packet again
            let (rewritten, _) = xmp::apply(
                joined.as_deref(),
                &[],
                &[],
                &xmp::toolkit(options),
                xmp::Carrier::Rejoined,
                &mut warnings,
            )?;
            if let Some(rewritten) = rewritten {
                let data = encode(Family::Xmp, &rewritten.packet, true, *compressed, b"")?;
                merged.push((index, data));
            }
        }
    }
    let mut plain = JXL.to_vec();
    for (index, item) in list.iter().enumerate() {
        if &item.id == b"jbrd" {
            continue;
        }
        match merged.iter().find(|(at, _)| *at == index) {
            Some((_, data)) => plain.extend(data),
            None => boxes::copy(input, &mut plain, item.span.clone())?,
        }
    }
    let (rest, positions): (Vec<_>, Vec<_>) = (edits.iter().enumerate())
        .filter(|(_, edit)| !removes_reconstruction(edit))
        .map(|(index, edit)| (edit.clone(), index))
        .unzip();
    let report = super::rewrite(&mut Cursor::new(plain), output, &rest, options)?;
    let mut outcomes = vec![EditOutcome::Applied; edits.len()];
    for (index, outcome) in positions.into_iter().zip(report.outcomes) {
        outcomes[index] = outcome;
    }
    warnings.extend(report.warnings);
    Ok(WriteReport { outcomes, warnings })
}
