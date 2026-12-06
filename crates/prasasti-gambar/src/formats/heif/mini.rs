//! SlimHEIF (mif3) keeps its metadata and coded images in one bit-framed box.

use std::borrow::Cow;
use std::io::{Read, Seek, Write};
use std::ops::Range;

use crate::formats::{
    blocks::{self, Family, Loaded, compress, decompress},
    boxes::{self, BoxHeader},
};
use crate::{
    Diagnostic, Edit, EditOutcome, Error, Group, Metadata, ReadOptions, Tag, Value, WriteOptions,
    WriteReport, iptc, xmp,
};

const CHUNKS: [(Family, usize); 3] = [(Family::Icc, 3), (Family::Exif, 9), (Family::Xmp, 10)];
const BAD: Error = Error::InvalidContainer("invalid SlimHEIF mini header");
const ORIENTATIONS: [&str; 8] = [
    "Horizontal (normal)",
    "Mirror horizontal",
    "Rotate 180",
    "Mirror vertical",
    "Mirror horizontal and rotate 270 CW",
    "Rotate 90 CW",
    "Mirror horizontal and rotate 90 CW",
    "Rotate 270 CW",
];

struct Bits<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl Bits<'_> {
    fn take(&mut self, count: usize) -> Result<u32, Error> {
        let mut result = 0;
        for _ in 0..count {
            let byte = self.bytes.get(self.pos / 8).ok_or(BAD)?;
            result = (result << 1) | u32::from((byte >> (7 - self.pos % 8)) & 1);
            self.pos += 1;
        }
        Ok(result)
    }

    fn flag(&mut self) -> Result<bool, Error> {
        self.take(1).map(|bit| bit != 0)
    }

    fn skip(&mut self, count: usize) {
        self.pos += count;
    }
}

#[derive(Default)]
struct Writer {
    bytes: Vec<u8>,
    pos: usize,
}

impl Writer {
    fn put(&mut self, value: u32, width: usize) {
        for bit in (0..width).rev() {
            if self.pos.is_multiple_of(8) {
                self.bytes.push(0);
            }
            *self.bytes.last_mut().expect("storage for bit") |=
                (((value >> bit) & 1) as u8) << (7 - self.pos % 8);
            self.pos += 1;
        }
    }

    fn copy(&mut self, source: &[u8], span: Range<usize>) -> Result<(), Error> {
        let len = span.end - span.start;
        let mut bits = Bits {
            bytes: source,
            pos: span.start,
        };
        for _ in 0..len {
            self.put(bits.take(1)?, 1);
        }
        Ok(())
    }
}

struct Mini {
    header: Vec<u8>,
    dimensions: (u32, u32),
    orientation: u32,
    chroma: u32,
    flags_end: usize,
    size_flags: Range<usize>,
    codec_flags: Range<usize>,
    config_sizes: Range<usize>,
    metadata_width: usize,
    gain: Option<GainMap>,
    compressed: bool,
    ranges: [Range<u64>; 11],
}

struct GainMap {
    icc: u32,
    meta: u32,
    spans: Range<usize>,
}

fn size_if(bits: &mut Bits<'_>, flag: bool, width: usize) -> Result<u32, Error> {
    if flag {
        Ok(bits.take(width)? + 1)
    } else {
        Ok(0)
    }
}

fn subsampling(bits: &mut Bits<'_>, chroma: u32) {
    if matches!(chroma, 1 | 2) {
        bits.skip(1);
    }
    if chroma == 1 {
        bits.skip(1);
    }
}

fn depth(bits: &mut Bits<'_>, float: bool) -> Result<(), Error> {
    if float {
        bits.skip(2);
    } else if bits.flag()? {
        bits.skip(3);
    }
    Ok(())
}

impl Mini {
    fn load(input: &mut (impl Read + Seek), item: &BoxHeader) -> Result<Self, Error> {
        let header = blocks::bytes(
            input,
            item.data.start..item.data.end.min(item.data.start + 128),
            &mut 128,
        )?;
        let mut bits = Bits {
            bytes: &header,
            pos: 0,
        };
        if bits.take(2)? != 0 {
            return Err(Error::InvalidContainer("unsupported SlimHEIF mini version"));
        }
        let explicit_codec = bits.flag()?;
        let float = bits.flag()?;
        bits.skip(1);
        let alpha = bits.flag()?;
        let cicp = bits.flag()?;
        let hdr = bits.flag()?;
        let icc = bits.flag()?;
        let exif = bits.flag()?;
        let xmp = bits.flag()?;
        let flags_end = bits.pos;
        let chroma = bits.take(2)?;
        let orientation = bits.take(3)? + 1;
        let dimension_width = if bits.flag()? { 15 } else { 7 };
        let dimensions = (
            bits.take(dimension_width)? + 1,
            bits.take(dimension_width)? + 1,
        );
        subsampling(&mut bits, chroma);
        depth(&mut bits, float)?;
        if alpha {
            bits.skip(1);
        }
        if cicp {
            bits.skip(if chroma == 0 { 16 } else { 24 });
        }
        if explicit_codec {
            bits.skip(64);
        }
        let mut gainmap_icc = false;
        let gainmap = hdr && bits.flag()?;
        if gainmap {
            bits.skip(dimension_width * 2 + 9);
            let gainmap_chroma = bits.take(2)?;
            subsampling(&mut bits, gainmap_chroma);
            let float = bits.flag()?;
            depth(&mut bits, float)?;
            gainmap_icc = bits.flag()?;
            if bits.flag()? {
                bits.skip(25);
            }
        }
        let size_flags = flags_end..bits.pos;
        let wide = (icc || exif || xmp || gainmap) && bits.flag()?;
        let metadata_width = if wide { 20 } else { 10 };
        let start = bits.pos;
        let config_width = if bits.flag()? { 12 } else { 3 };
        let item_width = if bits.flag()? { 28 } else { 15 };
        let codec_flags = start..bits.pos;
        let icc_size = size_if(&mut bits, icc, metadata_width)?;
        let gain_icc_size = size_if(&mut bits, gainmap_icc, metadata_width)?;
        let mut gain_meta_size = 0;
        let mut gain_image_size = 0;
        let mut gain_config_size = 0;
        let mut gain = None;
        if gainmap {
            gain_meta_size = bits.take(metadata_width)?;
            let start = bits.pos;
            gain_image_size = bits.take(item_width)?;
            if gain_image_size != 0 {
                gain_config_size = bits.take(config_width)?;
            }
            gain = Some(GainMap {
                icc: gain_icc_size,
                meta: gain_meta_size,
                spans: start..bits.pos,
            });
        }
        let start = bits.pos;
        let config_size = bits.take(config_width)?;
        let image_size = bits.take(item_width)? + 1;
        let alpha_size = if alpha { bits.take(item_width)? } else { 0 };
        let alpha_config = if alpha_size != 0 {
            bits.take(config_width)?
        } else {
            0
        };
        let config_sizes = start..bits.pos;
        let compressed = (exif || xmp) && bits.flag()?;
        let exif_size = size_if(&mut bits, exif, metadata_width)?;
        let xmp_size = size_if(&mut bits, xmp, metadata_width)?;
        let mut at = item.data.start + bits.pos.div_ceil(8) as u64;
        let ranges = [
            config_size,
            alpha_config,
            gain_config_size,
            icc_size,
            gain_icc_size,
            gain_meta_size,
            alpha_size,
            gain_image_size,
            image_size,
            exif_size,
            xmp_size,
        ]
        .map(|size| {
            let start = at;
            at += u64::from(size);
            start..at
        });
        if at != item.data.end {
            return Err(Error::InvalidContainer("unexpected SlimHEIF mini box size"));
        }
        Ok(Self {
            header,
            dimensions,
            orientation,
            chroma,
            flags_end,
            size_flags,
            codec_flags,
            config_sizes,
            metadata_width,
            gain,
            compressed,
            ranges,
        })
    }

    fn payload(
        &self,
        input: &mut (impl Read + Seek),
        family: Family,
        budget: &mut u64,
    ) -> Result<Loaded, Error> {
        let index = CHUNKS
            .iter()
            .find(|(kind, _)| *kind == family)
            .expect("mini family")
            .1;
        let span = self.ranges[index].clone();
        if span.is_empty() {
            return Ok(Loaded::Read(None));
        }
        let data = blocks::bytes(input, span, budget)?;
        if self.compressed && family != Family::Icc {
            match decompress(&data, budget) {
                Ok(data) => Ok(Loaded::Read(Some(data))),
                Err(Error::InvalidContainer("invalid zlib metadata")) => {
                    let name = if family == Family::Exif {
                        "EXIF"
                    } else {
                        "XMP"
                    };
                    Ok(Loaded::Unavailable(format!("Error inflating {name}")))
                }
                Err(error) => Err(error),
            }
        } else {
            Ok(Loaded::Read(Some(data)))
        }
    }

    fn encode_header(&self, sizes: [u32; 3], orientation: u32) -> Result<Vec<u8>, Error> {
        let [icc, exif, xmp] = sizes;
        let mut bits = Writer::default();
        bits.copy(&self.header, 0..8)?;
        for size in sizes {
            bits.put(u32::from(size != 0), 1);
        }
        debug_assert_eq!(self.flags_end, 11);
        let at = self.size_flags.start + 2;
        bits.copy(&self.header, self.size_flags.start..at)?;
        bits.put(orientation - 1, 3);
        bits.copy(&self.header, at + 3..self.size_flags.end)?;
        let wide = self.metadata_width == 20 || sizes.iter().any(|size| *size > 1024);
        let width = if wide { 20 } else { 10 };
        if sizes.iter().any(|size| *size > 1 << width) {
            return Err(Error::LimitExceeded("SlimHEIF mini metadata bytes"));
        }
        if sizes != [0; 3] || self.gain.is_some() {
            bits.put(u32::from(wide), 1);
        }
        bits.copy(&self.header, self.codec_flags.clone())?;
        if icc != 0 {
            bits.put(icc - 1, width);
        }
        if let Some(gain) = &self.gain {
            if gain.icc != 0 {
                bits.put(gain.icc - 1, width);
            }
            bits.put(gain.meta, width);
            bits.copy(&self.header, gain.spans.clone())?;
        }
        bits.copy(&self.header, self.config_sizes.clone())?;
        if exif != 0 || xmp != 0 {
            bits.put(u32::from(self.compressed), 1);
            if exif != 0 {
                bits.put(exif - 1, width);
            }
            if xmp != 0 {
                bits.put(xmp - 1, width);
            }
        }
        Ok(bits.bytes)
    }
}

pub(super) fn read(
    input: &mut (impl Read + Seek),
    item: &BoxHeader,
    output: &mut Metadata,
    options: &ReadOptions,
    budget: &mut u64,
) -> Result<(), Error> {
    let mini = Mini::load(input, item)?;
    for (name, value, display) in [
        (
            "ChromaSubsampling",
            mini.chroma,
            Some(["4:0:0", "4:2:0", "4:2:2", "4:4:4"][mini.chroma as usize]),
        ),
        (
            "Orientation",
            mini.orientation,
            Some(ORIENTATIONS[mini.orientation as usize - 1]),
        ),
        ("ImageWidth", mini.dimensions.0, None),
        ("ImageHeight", mini.dimensions.1, None),
    ] {
        let mut tag = Tag::new(Group::Mini, name, value.into());
        tag.display = display.map(str::to_owned);
        output.tags.push(tag);
    }
    for (family, index) in CHUNKS {
        let offset = mini.ranges[index].start;
        match mini.payload(input, family, budget)? {
            Loaded::Read(Some(data)) => family.extract(&data, offset, output, options),
            Loaded::Unavailable(message) => output.diagnostics.push(Diagnostic {
                offset,
                message,
                location: None,
            }),
            Loaded::Read(None) => {}
        }
    }
    Ok(())
}

pub(super) struct Rewrite {
    header: Vec<u8>,
    payloads: [Range<u64>; 11],
    replacements: [Option<Vec<u8>>; 11],
}

impl Rewrite {
    pub(super) fn write(
        self,
        input: &mut (impl Read + Seek),
        output: &mut impl Write,
    ) -> Result<(), Error> {
        output.write_all(&self.header)?;
        for (range, replacement) in self.payloads.into_iter().zip(self.replacements) {
            if let Some(bytes) = replacement {
                output.write_all(&bytes)?;
            } else {
                boxes::copy(input, output, range)?;
            }
        }
        Ok(())
    }
}

fn is_orientation(edit: &Edit) -> bool {
    edit.selector().is_some_and(|selector| {
        matches!(selector.group, None | Some(Group::Mini | Group::QuickTime))
            && selector.name.eq_ignore_ascii_case("Orientation")
    })
}

fn orientation_number(value: &Value) -> Option<f64> {
    value
        .to_string()
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
}

fn orientation_set(value: &Value) -> Option<f64> {
    orientation_number(value).or_else(|| match value {
        Value::Text(text) => {
            iptc::label_index(ORIENTATIONS.into_iter(), text).map(|index| (index + 1) as f64)
        }
        _ => None,
    })
}

pub(super) fn rewrite(
    input: &mut (impl Read + Seek),
    item: &BoxHeader,
    edits: &[Edit],
    options: &WriteOptions,
    budget: &mut u64,
) -> Result<(Option<Rewrite>, WriteReport), Error> {
    let mini = Mini::load(input, item)?;
    let mut orientation = mini.orientation;
    let mut orientation_outcome = None;
    let mut normalized = Cow::Borrowed(edits);
    let mut header_only = vec![false; edits.len()];
    for (index, edit) in edits
        .iter()
        .enumerate()
        .filter(|(_, edit)| is_orientation(edit))
    {
        let selector = edit.selector().expect("orientation selector");
        header_only[index] = selector.group.is_some();
        let old = f64::from(mini.orientation - 1);
        let raw = match edit {
            Edit::Set(_, value) => {
                let number = orientation_set(value).ok_or_else(|| Error::InvalidValue {
                    tag: selector.clone(),
                    reason: "expected an orientation number or label",
                })?;
                if !header_only[index] && value.as_u64().is_none() {
                    normalized.to_mut()[index] =
                        Edit::set(selector.clone(), Value::Signed(number.trunc() as i64));
                }
                number - 1.0
            }
            Edit::AddItems(_, value) | Edit::RemoveItems(_, value) => {
                let amount = orientation_number(value).ok_or_else(|| Error::InvalidValue {
                    tag: selector.clone(),
                    reason: "expected a numeric orientation shift",
                })?;
                let next = if matches!(edit, Edit::AddItems(..)) {
                    old + amount
                } else {
                    old - amount
                };
                if next >= 0.0 { next } else { old }
            }
            _ => old,
        };
        orientation = raw.trunc().rem_euclid(8.0) as u32 + 1;
        orientation_outcome = Some(index);
    }
    let mut original = [None, None, None];
    let (changes, mut report) = blocks::rewrite_available(
        &normalized,
        &header_only,
        &[Family::Exif, Family::Icc, Family::Xmp],
        options,
        false,
        xmp::Carrier::Embedded,
        |family| {
            let index = CHUNKS
                .iter()
                .position(|(known, _)| *known == family)
                .expect("mini family");
            let loaded = mini.payload(input, family, budget)?;
            if let Loaded::Read(data) = &loaded {
                original[index] = data.clone();
            }
            Ok(loaded)
        },
    )?;
    let mut replacements = std::array::from_fn(|_| None);
    for (family, bytes) in changes {
        let index = CHUNKS
            .iter()
            .position(|(known, _)| *known == family)
            .expect("mini family");
        if original[index].as_deref() != Some(&bytes) {
            replacements[CHUNKS[index].1] = Some(
                if mini.compressed && family != Family::Icc && !bytes.is_empty() {
                    compress(&bytes)?
                } else {
                    bytes
                },
            );
        }
    }
    if let Some(index) = orientation_outcome
        && orientation != mini.orientation
    {
        report.outcomes[index] = EditOutcome::Applied;
    }
    if orientation == mini.orientation && replacements.iter().all(Option::is_none) {
        report.outcomes.fill(EditOutcome::Absent);
        return Ok((None, report));
    }
    let sizes: [u64; 11] = std::array::from_fn(|index| {
        let range = &mini.ranges[index];
        replacements[index]
            .as_ref()
            .map_or(range.end - range.start, |data| data.len() as u64)
    });
    let metadata_sizes = CHUNKS.map(|(_, index)| u32::try_from(sizes[index]).unwrap_or(u32::MAX));
    let mini_header = mini.encode_header(metadata_sizes, orientation)?;
    let mut header = boxes::header(
        b"mini",
        mini_header.len() as u64 + sizes.iter().sum::<u64>(),
    )?;
    header.extend(mini_header);
    let rewrite = Rewrite {
        header,
        payloads: mini.ranges,
        replacements,
    };
    Ok((Some(rewrite), report))
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use md5::{Digest, Md5};

    use crate::{EditPlan, Group, TagSelector, read_bytes};

    use super::*;

    #[test]
    fn warns_on_corrupt_compressed_xmp_and_preserves_it_during_other_edits() {
        let mut source = include_bytes!("../../../tests/data/slim-compressed.avif").to_vec();
        let mut input = Cursor::new(&source);
        let entries = boxes::scan(&mut input, 0..source.len() as u64).unwrap();
        let mini = Mini::load(&mut input, &entries[1]).unwrap();
        let compressed = mini.ranges[10].clone();
        assert_eq!(source[compressed.start as usize], 0x78);
        source[compressed.start as usize] = 0;

        let title = TagSelector::qualified(Group::Xmp, "Title");
        let artist = TagSelector::named("Artist");
        let orientation = TagSelector::qualified(Group::Mini, "Orientation");
        let check = |bytes: &[u8], expected_artist: &str, expected_orientation| {
            let info = read_bytes(bytes, &Default::default()).unwrap();
            assert_eq!(info.diagnostics()[0].message, "Error inflating XMP");
            assert!(info.get(&title).is_none());
            assert_eq!(info.get(&artist).unwrap().display_value(), expected_artist);
            assert_eq!(
                info.get(&orientation).unwrap().value().as_u64(),
                Some(expected_orientation)
            );
        };
        check(&source, "Base", 1);
        for (edits, expected_artist, expected_orientation, digest) in [
            (
                EditPlan::from([Edit::set(title.clone(), "New")]),
                "Base",
                1,
                "f03f1a09b59ade38ba3bdf001ebf1042",
            ),
            (
                EditPlan::from([Edit::set(artist.clone(), "New")]),
                "New",
                1,
                "179d4f52e195eb86cad99ff8f47a0dcc",
            ),
            (
                EditPlan::from([
                    Edit::set(title.clone(), "New"),
                    Edit::set(orientation.clone(), 6u32),
                ]),
                "Base",
                6,
                "9149cb75edea5d214119a430a5d6b734",
            ),
        ] {
            let mut output = Vec::new();
            let options = WriteOptions::default();
            let report =
                crate::rewrite(&mut Cursor::new(&source), &mut output, &edits, &options).unwrap();
            assert_eq!(report.warnings(), ["Error inflating XMP"]);
            assert_eq!(report.changed(), source != output);
            let actual: String = Md5::digest(&output)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            assert_eq!(actual, digest);
            check(&output, expected_artist, expected_orientation);
        }
    }

    #[test]
    fn edits_mini_orientation_and_routes_the_exif_copy() {
        let basic = include_bytes!("../../../tests/data/slim.avif").as_slice();
        let compressed = include_bytes!("../../../tests/data/slim-compressed.avif").as_slice();
        let named = TagSelector::named("Orientation");
        let mini = TagSelector::qualified(Group::Mini, "Orientation");
        let exif = TagSelector::qualified(Group::Ifd0, "Orientation");
        for (source, edit, header, ifd0, digest) in [
            (
                basic,
                Edit::set(named.clone(), "Rotate 90 CW"),
                6,
                Some(6),
                "85c60664648e71309867ce918e61c64d",
            ),
            (
                basic,
                Edit::set(exif.clone(), 6u32),
                1,
                Some(6),
                "59ae36a5cc2795d21eecf4d1bdafcc3e",
            ),
            (
                compressed,
                Edit::set(mini.clone(), 6u32),
                6,
                None,
                "6eb687265198c4c55cc38385b5244d84",
            ),
            (
                compressed,
                Edit::add_items(
                    TagSelector::qualified(Group::QuickTime, "Orientation"),
                    2u32,
                ),
                3,
                None,
                "7e8841e591dd0f47cb9114bc36ec6d50",
            ),
            (
                basic,
                Edit::remove(mini.clone()),
                1,
                None,
                "890855475af24e8c2130b97e4d44c2fd",
            ),
        ] {
            let mut output = Vec::new();
            let report = crate::rewrite(
                &mut Cursor::new(source),
                &mut output,
                &EditPlan::from([edit]),
                &WriteOptions::default(),
            )
            .unwrap();
            assert_eq!(report.changed(), source != output);
            let actual: String = Md5::digest(&output)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            assert_eq!(actual, digest);
            let saved = read_bytes(&output, &ReadOptions::default()).unwrap();
            assert_eq!(saved.get(&mini).unwrap().value().as_u64(), Some(header));
            assert_eq!(saved.get(&exif).and_then(|tag| tag.value().as_u64()), ifd0);
            if source == compressed {
                assert_eq!(
                    saved
                        .get(&TagSelector::named("Artist"))
                        .unwrap()
                        .display_value(),
                    "Base"
                );
                assert_eq!(
                    saved
                        .get(&TagSelector::named("Title"))
                        .unwrap()
                        .display_value(),
                    "Base"
                );
            }
        }
    }

    #[test]
    fn streams_a_mini_image_larger_than_the_metadata_budget() {
        // heif-enc --mini -A -q 60 on an 8x8 RGB gradient.
        let compact = include_bytes!("../../../tests/data/slim.avif");
        let mut input = Cursor::new(compact);
        let entries = boxes::scan(&mut input, 0..compact.len() as u64).unwrap();
        let box_header = &entries[1];
        let mini = Mini::load(&mut input, box_header).unwrap();
        let config = &compact[mini.ranges[0].start as usize..mini.ranges[0].end as usize];
        let coded = &compact[mini.ranges[8].start as usize..mini.ranges[8].end as usize];

        // Add a valid AV1 Padding OBU with a 16 MiB payload and trailing bits.
        let padding_size = 16 * 1024 * 1024;
        let padding_header = b"\x7a\x80\x80\x80\x08\x80";
        let image_size = coded.len() + padding_header.len() + padding_size - 1;
        assert!(image_size as u64 > ReadOptions::default().max_metadata_bytes);
        let mut header = Writer::default();
        header
            .copy(&mini.header, 0..mini.codec_flags.end - 1)
            .unwrap();
        header.put(1, 1);
        header
            .copy(
                &mini.header,
                mini.config_sizes.start..mini.config_sizes.end - 15,
            )
            .unwrap();
        header.put(u32::try_from(image_size - 1).unwrap(), 28);
        let mut data = compact[..box_header.span.start as usize].to_vec();
        data.extend(
            boxes::header(
                b"mini",
                (header.bytes.len() + config.len() + image_size) as u64,
            )
            .unwrap(),
        );
        data.extend(header.bytes);
        data.extend(config);
        let media_start = data.len();
        data.extend(coded);
        data.extend(padding_header);
        data.resize(media_start + image_size, 0);

        let title = TagSelector::qualified(Group::Xmp, "Title");
        let plan = EditPlan::from([Edit::set(title.clone(), "Streamed")]);
        let mut output = Vec::new();
        let report = crate::rewrite(
            &mut Cursor::new(&data),
            &mut output,
            &plan,
            &WriteOptions::default(),
        )
        .unwrap();
        assert!(report.changed());
        let saved = read_bytes(&output, &ReadOptions::default()).unwrap();
        assert_eq!(saved.get(&title).unwrap().display_value(), "Streamed");
        let mut input = Cursor::new(&output);
        let entries = boxes::scan(&mut input, 0..output.len() as u64).unwrap();
        let edited = Mini::load(&mut input, &entries[1]).unwrap();
        let range =
            |index: usize| edited.ranges[index].start as usize..edited.ranges[index].end as usize;
        assert_eq!(&output[range(0)], config);
        assert_eq!(&output[range(8)], &data[media_start..]);
    }
}
