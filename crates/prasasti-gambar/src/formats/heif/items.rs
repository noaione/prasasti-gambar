//! Item tables and relocation for item-based HEIF/AVIF.

use std::collections::BTreeMap;
use std::io::{Cursor, Read, Seek, Write};
use std::ops::Range;

use super::{quicktime, text};
use crate::formats::{
    blocks::{self, Family, Loaded, compress, decompress},
    boxes::{self, BoxHeader, u32be},
    jpeg2000::exif_start,
};
use crate::number::general;
use crate::{
    Diagnostic, Edit, Error, Group, Metadata, ReadOptions, Tag, Value, WriteOptions, WriteReport,
    exif, icc, xmp,
};

const MALFORMED: Error = Error::InvalidContainer("invalid HEIF item table");

fn take<'a>(bytes: &mut &'a [u8], size: usize) -> Result<&'a [u8], Error> {
    let (value, rest) = bytes.split_at_checked(size).ok_or(MALFORMED)?;
    *bytes = rest;
    Ok(value)
}

fn uint(bytes: &mut &[u8], width: usize) -> Result<u64, Error> {
    if width > 8 {
        return Err(MALFORMED);
    }
    Ok(take(bytes, width)?
        .iter()
        .fold(0, |value, &byte| (value << 8) | u64::from(byte)))
}

fn put(out: &mut Vec<u8>, width: usize, value: u64) -> Result<(), Error> {
    if width > 8 || (width != 8 && value >= 1 << (width * 8)) {
        return Err(Error::LimitExceeded("HEIF item table integer"));
    }
    out.extend(&value.to_be_bytes()[8 - width..]);
    Ok(())
}

fn c_string<'a>(bytes: &mut &'a [u8]) -> Result<&'a [u8], Error> {
    let end = bytes.iter().position(|&byte| byte == 0).ok_or(MALFORMED)?;
    Ok(&take(bytes, end + 1)?[..end])
}

fn range(bytes: &[u8], span: Range<u64>) -> &[u8] {
    &bytes[span.start as usize..span.end as usize]
}

struct Extent {
    index: u64,
    offset: u64,
    length: u64,
}

struct Location {
    id: u64,
    method: u64,
    reference: u64,
    base: u64,
    extents: Vec<Extent>,
}

struct Locations {
    header: [u8; 6],
    id_width: usize,
    offset_width: usize,
    length_width: usize,
    base_width: usize,
    index_width: usize,
    entries: Vec<Location>,
}

impl Locations {
    fn parse(mut data: &[u8]) -> Result<Self, Error> {
        let header: [u8; 6] = take(&mut data, 6)?.try_into().expect("6 bytes");
        let version = header[0];
        if version > 2 {
            return Err(MALFORMED);
        }
        let mut table = Self {
            header,
            id_width: if version < 2 { 2 } else { 4 },
            offset_width: (header[4] >> 4) as usize,
            length_width: (header[4] & 15) as usize,
            base_width: (header[5] >> 4) as usize,
            index_width: if version == 0 {
                0
            } else {
                (header[5] & 15) as usize
            },
            entries: Vec::new(),
        };
        let count = uint(&mut data, table.id_width)?;
        for _ in 0..count {
            let id = uint(&mut data, table.id_width)?;
            let method = if version == 0 { 0 } else { uint(&mut data, 2)? };
            let reference = uint(&mut data, 2)?;
            let base = uint(&mut data, table.base_width)?;
            let count = uint(&mut data, 2)?;
            if count != 0 && table.index_width + table.offset_width + table.length_width == 0 {
                return Err(MALFORMED);
            }
            let mut extents = Vec::new();
            for _ in 0..count {
                extents.push(Extent {
                    index: uint(&mut data, table.index_width)?,
                    offset: uint(&mut data, table.offset_width)?,
                    length: uint(&mut data, table.length_width)?,
                });
                // without lengths only one extent can cover the item, and
                // some Xiaomi files store one but count more
                if table.length_width == 0 {
                    break;
                }
            }
            table.entries.push(Location {
                id,
                method,
                reference,
                base,
                extents,
            });
        }
        if !data.is_empty() {
            return Err(MALFORMED);
        }
        Ok(table)
    }

    fn encode(&self) -> Result<Vec<u8>, Error> {
        let mut data = self.header.to_vec();
        put(&mut data, self.id_width, self.entries.len() as u64)?;
        for item in &self.entries {
            put(&mut data, self.id_width, item.id)?;
            if self.header[0] != 0 {
                put(&mut data, 2, item.method)?;
            }
            put(&mut data, 2, item.reference)?;
            put(&mut data, self.base_width, item.base)?;
            put(&mut data, 2, item.extents.len() as u64)?;
            for extent in &item.extents {
                put(&mut data, self.index_width, extent.index)?;
                put(&mut data, self.offset_width, extent.offset)?;
                put(&mut data, self.length_width, extent.length)?;
            }
        }
        Ok(data)
    }
}

#[derive(Default)]
enum Encoding {
    #[default]
    Plain,
    Deflate,
    Unsupported(String),
}

#[derive(Default)]
struct Info {
    family: Option<Family>,
    encoding: Encoding,
    protection: u64,
}

impl Info {
    fn encoding_warning(&self) -> Option<String> {
        let Encoding::Unsupported(encoding) = &self.encoding else {
            return None;
        };
        Some(format!(
            "Can't currently decode {encoding} encoded application/rdf+xml metadata"
        ))
    }
}

pub(super) struct Meta {
    parent: BoxHeader,
    data: Vec<u8>,
    children: Vec<BoxHeader>,
    locations: Option<Locations>,
    info: BTreeMap<u64, Info>,
    references: BTreeMap<u64, Vec<u64>>,
    primary: Option<u64>,
}

#[derive(Default)]
pub(super) struct ItemDocuments {
    count: usize,
    numbers: BTreeMap<u64, usize>,
    directories: exif::DirectoryAddresses,
}

impl ItemDocuments {
    pub(super) fn next_meta(&mut self) {
        self.numbers.clear();
    }

    fn add(&mut self, id: u64) -> usize {
        self.count += 1;
        self.numbers.insert(id, self.count);
        self.count
    }
}

impl Meta {
    pub(super) fn read(
        input: &mut (impl Read + Seek),
        parent: &BoxHeader,
        budget: &mut u64,
    ) -> Result<Self, Error> {
        let data = blocks::bytes(input, parent.data.clone(), budget)?;
        if data.get(..4) != Some(&[0; 4]) {
            return Err(MALFORMED);
        }
        let children = boxes::scan(&mut Cursor::new(&data), 4..data.len() as u64)?;
        let mut meta = Self {
            parent: parent.clone(),
            data,
            children,
            locations: None,
            info: BTreeMap::new(),
            references: BTreeMap::new(),
            primary: None,
        };
        for child in &meta.children {
            let mut bytes = range(&meta.data, child.data.clone());
            match &child.id {
                b"pitm" => {
                    let version = take(&mut bytes, 4)?[0];
                    meta.primary = Some(uint(&mut bytes, if version == 0 { 2 } else { 4 })?);
                }
                b"iloc" => {
                    if meta.locations.replace(Locations::parse(bytes)?).is_some() {
                        return Err(MALFORMED);
                    }
                }
                b"iinf" => {
                    let version = take(&mut bytes, 4)?[0];
                    let count = uint(&mut bytes, if version == 0 { 2 } else { 4 })?;
                    let begin = if version == 0 { 6 } else { 8 };
                    let children = boxes::scan(
                        &mut Cursor::new(range(&meta.data, child.data.clone())),
                        begin..begin + bytes.len() as u64,
                    )?;
                    if children.len() as u64 != count {
                        return Err(MALFORMED);
                    }
                    for entry in children.iter().filter(|entry| &entry.id == b"infe") {
                        let mut bytes = range(
                            &meta.data,
                            child.data.start + entry.data.start..child.data.start + entry.data.end,
                        );
                        let version = take(&mut bytes, 4)?[0];
                        if version > 3 {
                            continue;
                        }
                        let id = uint(&mut bytes, if version == 3 { 4 } else { 2 })?;
                        let protection = uint(&mut bytes, 2)?;
                        let kind = if version >= 2 {
                            take(&mut bytes, 4)?
                        } else {
                            b"mime"
                        };
                        let _ = c_string(&mut bytes)?;
                        let mut info = Info {
                            protection,
                            ..Info::default()
                        };
                        if kind == b"Exif" {
                            info.family = Some(Family::Exif);
                        } else if kind == b"mime"
                            && !bytes.is_empty()
                            && c_string(&mut bytes)? == b"application/rdf+xml"
                        {
                            let encoding = if bytes.is_empty() {
                                &[][..]
                            } else {
                                c_string(&mut bytes)?
                            };
                            info.family = Some(Family::Xmp);
                            info.encoding = match encoding {
                                b"" => Encoding::Plain,
                                b"deflate" => Encoding::Deflate,
                                other => Encoding::Unsupported(text(other)),
                            };
                        }
                        meta.info.insert(id, info);
                    }
                }
                b"iref" => {
                    let version = take(&mut bytes, 4)?[0];
                    let width = if version == 0 { 2 } else { 4 };
                    let entries = boxes::scan(&mut Cursor::new(bytes), 0..bytes.len() as u64)?;
                    for entry in entries
                        .iter()
                        .filter(|entry| matches!(&entry.id, b"cdsc" | b"dimg"))
                    {
                        let mut data = range(bytes, entry.data.clone());
                        let from = uint(&mut data, width)?;
                        let count = uint(&mut data, 2)?;
                        for _ in 0..count {
                            meta.references
                                .entry(from)
                                .or_default()
                                .push(uint(&mut data, width)?);
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(meta)
    }

    fn child(&self, id: &[u8; 4]) -> Option<&BoxHeader> {
        self.children.iter().find(|item| &item.id == id)
    }

    fn primary(&self) -> Option<u64> {
        self.primary.or_else(|| self.info.keys().next().copied())
    }

    /// The IDs of the entity groups, which share their numbers with items.
    fn group_ids(&self) -> Result<Vec<u64>, Error> {
        let Some(child) = self.child(b"grpl") else {
            return Ok(Vec::new());
        };
        let data = range(&self.data, child.data.clone());
        boxes::scan(&mut Cursor::new(data), 0..data.len() as u64)?
            .iter()
            .filter(|group| !matches!(&group.id, b"free" | b"skip"))
            .map(|group| {
                // the ID follows the version and flags of the full box
                let body = range(data, group.data.clone());
                let id = body.get(4..8).ok_or(MALFORMED)?;
                Ok(u64::from(u32be(id)))
            })
            .collect()
    }

    fn is_primary_metadata(&self, id: u64) -> bool {
        self.references.get(&id).is_none_or(|targets| {
            self.primary()
                .is_some_and(|primary| targets.contains(&primary))
        })
    }

    fn is_primary_property(&self, id: u64, property: &[u8; 4]) -> bool {
        let Some(primary) = self.primary() else {
            return false;
        };
        if id == primary {
            return true;
        }
        if matches!(property, b"ispe" | b"pixi" | b"irot" | b"imir" | b"pasp") {
            return false;
        }
        self.references
            .get(&primary)
            .is_some_and(|ids| ids.contains(&id))
            || (!matches!(property, b"hvcC" | b"colr")
                && self
                    .references
                    .get(&id)
                    .is_some_and(|ids| ids.contains(&primary)))
    }

    fn payload(
        &self,
        input: &mut (impl Read + Seek),
        item: &Location,
        budget: &mut u64,
    ) -> Result<(Loaded, u64), Error> {
        if item.reference != 0 || item.method > 1 {
            return Err(Error::UnsafeRewrite("external or derived HEIF item data"));
        }
        let idat = if item.method == 1 {
            Some(self.child(b"idat").ok_or(MALFORMED)?.data.clone())
        } else {
            None
        };
        let mut at = 0;
        let mut out = Vec::new();
        for (index, extent) in item.extents.iter().enumerate() {
            let start = item.base.checked_add(extent.offset).ok_or(MALFORMED)?;
            let end = start.checked_add(extent.length).ok_or(MALFORMED)?;
            if index == 0 {
                at = start;
            }
            if let Some(idat) = &idat {
                if end > idat.end - idat.start {
                    return Err(MALFORMED);
                }
                *budget = budget
                    .checked_sub(extent.length)
                    .ok_or(Error::LimitExceeded("HEIF item bytes"))?;
                out.extend(range(&self.data, idat.start + start..idat.start + end));
                if index == 0 {
                    at += self.parent.data.start + idat.start;
                }
            } else {
                out.extend(blocks::bytes(input, start..end, budget)?);
            }
        }
        if self
            .info
            .get(&item.id)
            .is_some_and(|info| matches!(info.encoding, Encoding::Deflate))
            && !out.is_empty()
        {
            return match decompress(&out, budget) {
                Ok(data) => Ok((Loaded::Read(Some(data)), at)),
                Err(Error::InvalidContainer("invalid zlib metadata")) => Ok((
                    Loaded::Unavailable("Error inflating XMP metadata".into()),
                    at,
                )),
                Err(error) => Err(error),
            };
        }
        Ok((Loaded::Read(Some(out)), at))
    }

    pub(super) fn extract(
        &self,
        output: &mut Metadata,
        options: &ReadOptions,
        sequence: bool,
    ) -> Result<(), Error> {
        if let Some(child) = self.child(b"hdlr") {
            let data = range(&self.data, child.data.clone());
            if let Some(kind) = data.get(8..12) {
                quicktime(
                    output,
                    None,
                    "HandlerType",
                    text(kind),
                    (kind == b"pict").then_some("Picture"),
                );
            }
            if sequence && let Some(name) = super::tracks::description(data) {
                quicktime(output, None, "HandlerDescription", name, None);
            }
        }
        if let Some(primary) = self.primary {
            quicktime(
                output,
                Some("Meta"),
                "PrimaryItemReference",
                Value::Unsigned(primary),
                None,
            );
        }
        self.extract_properties(output, options, None)
    }

    pub(super) fn extract_properties(
        &self,
        output: &mut Metadata,
        options: &ReadOptions,
        mut documents: Option<&mut ItemDocuments>,
    ) -> Result<(), Error> {
        if let Some(child) = self.child(b"iprp") {
            let data = range(&self.data, child.data.clone());
            let reader = &mut Cursor::new(data);
            let children = boxes::scan(reader, 0..data.len() as u64)?;
            let Some(container) = children.iter().find(|item| &item.id == b"ipco") else {
                return Ok(());
            };
            let properties = boxes::scan(reader, container.data.clone())?;
            let mut selected = Vec::new();
            let mut associations = BTreeMap::<usize, Vec<u64>>::new();
            for child in children.iter().filter(|child| &child.id == b"ipma") {
                let mut data = range(data, child.data.clone());
                let header = take(&mut data, 4)?;
                let id_width = if header[0] == 0 { 2 } else { 4 };
                let property_width = if header[3] & 1 == 0 { 1 } else { 2 };
                let count = uint(&mut data, 4)?;
                for _ in 0..count {
                    let id = uint(&mut data, id_width)?;
                    let count = uint(&mut data, 1)?;
                    for _ in 0..count {
                        let index = uint(&mut data, property_width)?
                            & if property_width == 1 { 127 } else { 32767 };
                        if index != 0 {
                            let index = usize::try_from(index - 1).map_err(|_| MALFORMED)?;
                            let property = properties.get(index).ok_or(MALFORMED)?;
                            if documents.is_some() {
                                associations.entry(index).or_default().push(id);
                            } else if self.is_primary_property(id, &property.id)
                                && !selected.contains(&index)
                            {
                                selected.push(index);
                            }
                        }
                    }
                }
            }
            // Without item associations, use the first spatial extent as the reference does.
            if documents.is_some() {
                selected.extend(associations.keys().copied());
            } else if selected.is_empty()
                && let Some(index) = properties.iter().position(|item| &item.id == b"ispe")
            {
                selected.push(index);
            }
            for index in selected {
                let property = properties.get(index).ok_or(MALFORMED)?;
                let bytes = range(data, property.data.clone());
                let document = if let Some(documents) = documents.as_deref_mut() {
                    if !matches!(
                        &property.id,
                        b"ispe"
                            | b"colr"
                            | b"av1C"
                            | b"hvcC"
                            | b"irot"
                            | b"imir"
                            | b"pixi"
                            | b"pasp"
                            | b"clap"
                            | b"clli"
                            | b"auxC"
                    ) {
                        continue;
                    }
                    let related = &associations[&index];
                    if related
                        .iter()
                        .any(|id| self.is_primary_property(*id, &property.id))
                    {
                        continue;
                    }
                    Some(
                        related
                            .iter()
                            .filter_map(|id| documents.numbers.get(id))
                            .copied()
                            .min()
                            .unwrap_or_else(|| {
                                documents.add(*related.iter().min().expect("associated item"))
                            }),
                    )
                } else {
                    None
                };
                let first_tag = output.tags.len();
                match (&property.id, bytes) {
                    (b"ispe", [0, 0, 0, 0, rest @ ..]) if rest.len() == 8 => {
                        let w = u32be(rest);
                        let h = u32be(&rest[4..]);
                        if document.is_none() {
                            output.tags.extend([
                                Tag::new(Group::File, "ImageWidth", w.into()),
                                Tag::new(Group::File, "ImageHeight", h.into()),
                            ]);
                        }
                        quicktime(
                            output,
                            None,
                            "ImageSpatialExtent",
                            format!("{w} {h}"),
                            Some(&format!("{w}x{h}")),
                        );
                    }
                    (
                        b"colr",
                        [b'p', b'r', b'o', b'f', body @ ..] | [b'r', b'I', b'C', b'C', body @ ..],
                    ) => {
                        Family::Icc.extract(
                            body,
                            self.parent.data.start + child.data.start + property.data.start + 4,
                            output,
                            options,
                        );
                    }
                    (b"av1C", [version, _, format, _, ..]) => {
                        quicktime(
                            output,
                            None,
                            "AV1ConfigurationVersion",
                            u32::from(version & 127),
                            None,
                        );
                        let chroma = (format >> 2) & 7;
                        let display = match chroma {
                            0 => Some("YUV 4:4:4"),
                            2 => Some("YUV 4:2:2"),
                            3 => Some("YUV 4:2:0"),
                            7 => Some("Monochrome 4:0:0"),
                            _ => None,
                        };
                        quicktime(output, None, "ChromaFormat", u32::from(chroma), display);
                        let pos = usize::from(format & 3);
                        quicktime(
                            output,
                            None,
                            "ChromaSamplePosition",
                            pos as u32,
                            Some(["Unknown", "Vertical", "Colocated", "(reserved)"][pos]),
                        );
                    }
                    (b"hvcC", header) if header.len() >= 22 => hevc(output, header),
                    (b"colr", [kind @ .., p0, p1, t0, t1, m0, m1, full]) if kind == b"nclx" => {
                        quicktime(output, None, "ColorProfiles", "nclx", None);
                        let primaries = u16::from_be_bytes([*p0, *p1]);
                        let transfer = u16::from_be_bytes([*t0, *t1]);
                        let matrix = u16::from_be_bytes([*m0, *m1]);
                        for (name, value, display) in [
                            (
                                "ColorPrimaries",
                                primaries,
                                match primaries {
                                    1 => Some("BT.709"),
                                    2 => Some("Unspecified"),
                                    6 => Some("BT.601"),
                                    9 => Some("BT.2020, BT.2100"),
                                    12 => Some("SMPTE EG 432-1"),
                                    _ => None,
                                },
                            ),
                            (
                                "TransferCharacteristics",
                                transfer,
                                match transfer {
                                    1 => Some("BT.709"),
                                    2 => Some("Unspecified"),
                                    6 => Some("BT.601"),
                                    8 => Some("Linear"),
                                    13 => Some("sRGB or sYCC"),
                                    16 => Some("SMPTE ST 2084, ITU BT.2100 PQ"),
                                    18 => Some("BT.2100 HLG, ARIB STD-B67"),
                                    _ => None,
                                },
                            ),
                            (
                                "MatrixCoefficients",
                                matrix,
                                match matrix {
                                    0 => Some("Identity matrix"),
                                    1 => Some("BT.709"),
                                    2 => Some("Unspecified"),
                                    6 => Some("BT.601"),
                                    9 => Some("BT.2020 non-constant luminance, BT.2100 YCbCr"),
                                    _ => None,
                                },
                            ),
                        ] {
                            quicktime(output, None, name, u32::from(value), display);
                        }
                        let full = full >> 7;
                        quicktime(
                            output,
                            None,
                            "VideoFullRangeFlag",
                            u32::from(full),
                            Some(if full != 0 { "Full" } else { "Limited" }),
                        );
                    }
                    (b"irot", [angle]) => {
                        let rotation = angle & 3;
                        quicktime(
                            output,
                            None,
                            "Rotation",
                            u32::from(rotation),
                            Some(
                                [
                                    "Horizontal (normal)",
                                    "Rotate 270 CW",
                                    "Rotate 180",
                                    "Rotate 90 CW",
                                ][rotation as usize],
                            ),
                        );
                    }
                    (b"imir", [axis]) => quicktime(
                        output,
                        None,
                        "Mirroring",
                        u32::from(axis & 1),
                        Some(if axis & 1 == 0 {
                            "Vertical"
                        } else {
                            "Horizontal"
                        }),
                    ),
                    (b"pixi", [0, 0, 0, 0, count, body @ ..])
                        if usize::from(*count) == body.len() =>
                    {
                        let depths = body.iter().map(u8::to_string).collect::<Vec<_>>().join(" ");
                        quicktime(output, None, "ImagePixelDepth", depths, None);
                    }
                    (b"pasp", bytes) if bytes.len() >= 8 => quicktime(
                        output,
                        None,
                        "PixelAspectRatio",
                        format!("{} {}", u32be(bytes), u32be(&bytes[4..])),
                        None,
                    ),
                    (b"clap", bytes) if bytes.len() >= 8 => {
                        let aperture = bytes
                            .as_chunks::<8>()
                            .0
                            .iter()
                            .map(
                                |pair| match (u32be(pair) as i32, u32be(&pair[4..]) as i32) {
                                    (0, 0) => "undef".to_owned(),
                                    (_, 0) => "inf".to_owned(),
                                    (n, d) => general(f64::from(n) / f64::from(d), 10),
                                },
                            )
                            .collect::<Vec<_>>()
                            .join(" ");
                        quicktime(output, None, "CleanAperture", aperture, None);
                    }
                    (b"clli", [max_high, max_low, average_high, average_low]) => {
                        for (name, bytes) in [
                            ("MaxContentLightLevel", [*max_high, *max_low]),
                            ("MaxPicAverageLightLevel", [*average_high, *average_low]),
                        ] {
                            quicktime(
                                output,
                                None,
                                name,
                                u32::from(u16::from_be_bytes(bytes)),
                                None,
                            );
                        }
                    }
                    (b"auxC", [0, 0, 0, 0, name @ ..]) => {
                        let mut name = name;
                        if let Ok(name) = c_string(&mut name) {
                            quicktime(output, None, "AuxiliaryImageType", text(name), None);
                        }
                    }
                    _ => {}
                }
                if let Some(document) = document {
                    for tag in &mut output.tags[first_tag..] {
                        tag.document = Some(Box::new([document]));
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) fn extract_items(
        &self,
        input: &mut (impl Read + Seek),
        output: &mut Metadata,
        secondary: &mut Metadata,
        documents: &mut ItemDocuments,
        options: &ReadOptions,
        budget: &mut u64,
    ) -> Result<(), Error> {
        let Some(locations) = &self.locations else {
            return Ok(());
        };
        for (&id, info) in &self.info {
            let Some(family) = info.family else {
                continue;
            };
            if info.protection != 0 {
                continue;
            }
            if let Some(message) = info.encoding_warning() {
                output.diagnostics.push(Diagnostic {
                    offset: self.parent.data.start,
                    message,
                    location: None,
                });
                continue;
            }
            let Some(location) = locations.entries.iter().find(|item| item.id == id) else {
                continue;
            };
            if location.method > 1 || location.reference != 0 {
                continue;
            }
            let (loaded, at) = self.payload(input, location, budget)?;
            let data = match loaded {
                Loaded::Read(Some(data)) => data,
                Loaded::Read(None) => continue,
                Loaded::Unavailable(message) => {
                    output.diagnostics.push(Diagnostic {
                        offset: at,
                        message,
                        location: None,
                    });
                    continue;
                }
            };
            if data.is_empty() {
                continue;
            }
            let start = if family == Family::Exif {
                exif_start(&data).ok_or(MALFORMED)?
            } else {
                0
            };
            let (target, document) = if self.primary.is_some() && !self.is_primary_metadata(id) {
                let item = *self.references[&id].iter().min().expect("described item");
                (&mut *secondary, Some(documents.add(item)))
            } else {
                (&mut *output, None)
            };

            // QuickTime adds the item position to BASE, and ProcessDirectory
            // also adds the item's DataPos, Base and DirStart.
            let item_base = u128::from(at);
            let tiff_base = 2 * item_base + start as u128;
            let item_address = tiff_base + item_base + start as u128;
            let name = match family {
                Family::Exif => "EXIF",
                _ => "XMP",
            };
            if start < data.len()
                && let Some(previous) = documents.directories.visit(item_address, name)
            {
                target.diagnostics.push(Diagnostic {
                    offset: at + start as u64,
                    message: format!("{name} pointer references previous {previous} directory"),
                    location: None,
                });
                continue;
            }

            let first = target.tags.len();
            if family == Family::Exif {
                blocks::extract_exif(
                    &data[start..],
                    at + start as u64,
                    target,
                    options,
                    Some((&mut documents.directories, tiff_base)),
                );
            } else {
                family.extract(&data, at, target, options);
            }
            if let Some(document) = document {
                for tag in &mut target.tags[first..] {
                    tag.document = Some(Box::new([document]));
                }
            }
        }
        Ok(())
    }

    pub(super) fn rewrite(
        mut self,
        input: &mut (impl Read + Seek),
        output: &mut impl Write,
        list: &[BoxHeader],
        edits: &[Edit],
        options: &WriteOptions,
        budget: &mut u64,
    ) -> Result<WriteReport, Error> {
        let mut selected = Vec::new();
        let mut original = edits;
        // HEIF's item-property ICC is permanent. ExifTool only writes ICC in mini boxes.
        let has_icc_edit = edits
            .iter()
            .any(|edit| matches!(edit, Edit::Set(tag, _) | Edit::Remove(tag) if icc::writes(tag)));
        if has_icc_edit {
            selected.extend(edits.iter().enumerate().filter(|(_, edit)| {
                !matches!(edit, Edit::Set(tag, _) | Edit::Remove(tag) if icc::writes(tag))
            }));
        }
        let filtered: Vec<_> = selected.iter().map(|(_, edit)| (*edit).clone()).collect();
        if has_icc_edit {
            original = &filtered;
        }
        let mut edited = BTreeMap::new();
        let (changes, mut report) = blocks::rewrite_available(
            original,
            &[],
            &[Family::Exif, Family::Xmp],
            options,
            false,
            xmp::Carrier::Embedded,
            |family| {
                let mut candidates = self.info.iter().filter(|(id, info)| {
                    info.family == Some(family) && self.is_primary_metadata(**id)
                });
                let Some((&id, info)) = candidates.next() else {
                    return Ok(Loaded::Read(None));
                };
                if candidates.next().is_some() || info.protection != 0 {
                    return Err(Error::UnsafeRewrite(
                        "multiple or protected HEIF metadata items",
                    ));
                }
                if let Some(warning) = info.encoding_warning() {
                    return Ok(Loaded::Unavailable(warning));
                }
                let item = self
                    .locations
                    .as_ref()
                    .and_then(|table| table.entries.iter().find(|item| item.id == id))
                    .ok_or(MALFORMED)?;
                if item.method != 0 || item.reference != 0 || item.extents.len() != 1 {
                    return Err(Error::UnsafeRewrite(
                        "HEIF metadata item is not a single file extent",
                    ));
                }
                let (loaded, at) = self.payload(input, item, budget)?;
                let data = match loaded {
                    Loaded::Read(Some(data)) => data,
                    other => return Ok(other),
                };
                let start = if family == Family::Exif && !data.is_empty() {
                    exif_start(&data).ok_or(MALFORMED)?
                } else {
                    0
                };
                let extent = &item.extents[0];
                let end = at.checked_add(extent.length).ok_or(MALFORMED)?;
                edited.insert(
                    id,
                    (
                        family,
                        at..end,
                        data[..start].to_vec(),
                        matches!(info.encoding, Encoding::Deflate),
                    ),
                );
                Ok(Loaded::Read(
                    Some(data[start..].to_vec()).filter(|data| !data.is_empty()),
                ))
            },
        )?;
        if has_icc_edit {
            let mut outcomes = vec![crate::EditOutcome::Absent; edits.len()];
            for ((index, _), outcome) in selected.into_iter().zip(report.outcomes) {
                outcomes[index] = outcome;
            }
            report.outcomes = outcomes;
        }
        if !report.changed() {
            boxes::copy(input, output, 0..list.last().ok_or(MALFORMED)?.span.end)?;
            return Ok(report);
        }
        let mut locations = self.locations.take().ok_or(MALFORMED)?;
        let mut last_id = self
            .info
            .keys()
            .copied()
            .chain(locations.entries.iter().map(|item| item.id))
            .max()
            .unwrap_or(0);
        let groups = self.group_ids()?;
        let mut new_items = Vec::new();
        let mut patches = Vec::new();
        for (family, data) in changes {
            let old = edited.iter().find(|(_, (kind, ..))| *kind == family);
            let mut bytes = Vec::new();
            if !data.is_empty() {
                if let Some((_, (_, _, prefix, _))) =
                    old.filter(|(_, (_, span, _, _))| !span.is_empty())
                {
                    bytes.extend(prefix);
                } else if family == Family::Exif {
                    bytes.extend(b"\0\0\0\x06Exif\0\0");
                }
                bytes.extend(data);
            }
            if let Some((&id, (_, span, _, compressed))) = old {
                if *compressed {
                    bytes = compress(&bytes)?;
                }
                patches.push(Patch {
                    span: span.clone(),
                    id,
                    bytes,
                });
            } else if !bytes.is_empty() {
                loop {
                    last_id = last_id.checked_add(1).ok_or(MALFORMED)?;
                    if !groups.contains(&last_id) {
                        break;
                    }
                }
                new_items.push((last_id, family));
                locations.entries.push(Location {
                    id: last_id,
                    method: 0,
                    reference: 0,
                    base: 0,
                    extents: vec![Extent {
                        index: 0,
                        offset: 0,
                        length: bytes.len() as u64,
                    }],
                });
                patches.push(Patch {
                    span: 0..0,
                    id: last_id,
                    bytes,
                });
            }
        }
        self.write_plan(input, output, list, locations, &new_items, patches)?;
        Ok(report)
    }
}

fn hevc(output: &mut Metadata, data: &[u8]) {
    const PROFILES: &[&str] = &[
        "No Profile",
        "Main",
        "Main 10",
        "Main Still Picture",
        "Format Range Extensions",
        "High Throughput",
        "Multiview Main",
        "Scalable Main",
        "3D Main",
        "Screen Content Coding Extensions",
        "Scalable Format Range Extensions",
        "High Throughput Screen Content Coding Extensions",
    ];
    let level = data[12];
    let print_level = format!("{level} (level {:.1})", f32::from(level) / 30.0);
    let compatibility = u32be(&data[2..]);
    let print_compatibility = PROFILES
        .iter()
        .enumerate()
        .rev()
        .filter_map(|(index, profile)| {
            (compatibility & (1 << (31 - index)) != 0).then_some(*profile)
        })
        .collect::<Vec<_>>()
        .join(", ");
    let flags = data[6..12]
        .iter()
        .map(u8::to_string)
        .collect::<Vec<_>>()
        .join(" ");
    fn tag(output: &mut Metadata, name: &str, value: u32, display: Option<&str>) {
        quicktime(output, None, name, value, display);
    }
    let profile_space = data[1] >> 6;
    let tier = (data[1] >> 5) & 1;
    let profile = data[1] & 31;
    tag(output, "HEVCConfigurationVersion", u32::from(data[0]), None);
    tag(
        output,
        "GeneralProfileSpace",
        u32::from(profile_space),
        (profile_space == 0).then_some("Conforming"),
    );
    tag(
        output,
        "GeneralTierFlag",
        u32::from(tier),
        Some(if tier == 0 { "Main Tier" } else { "High Tier" }),
    );
    tag(
        output,
        "GeneralProfileIDC",
        u32::from(profile),
        PROFILES.get(usize::from(profile)).copied(),
    );
    tag(
        output,
        "GenProfileCompatibilityFlags",
        compatibility,
        Some(if print_compatibility.is_empty() {
            "(none)"
        } else {
            &print_compatibility
        }),
    );
    quicktime(output, None, "ConstraintIndicatorFlags", flags, None);
    tag(
        output,
        "GeneralLevelIDC",
        u32::from(level),
        Some(&print_level),
    );
    tag(
        output,
        "MinSpatialSegmentationIDC",
        u32::from(u16::from_be_bytes([data[13], data[14]]) & 0x0fff),
        None,
    );
    tag(output, "ParallelismType", u32::from(data[15] & 3), None);
    let chroma = data[16] & 3;
    tag(
        output,
        "ChromaFormat",
        u32::from(chroma),
        Some(["Monochrome", "4:2:0", "4:2:2", "4:4:4"][usize::from(chroma)]),
    );
    tag(output, "BitDepthLuma", u32::from(data[17] & 7) + 8, None);
    tag(output, "BitDepthChroma", u32::from(data[18] & 7) + 8, None);
    let rate = f64::from(u16::from_be_bytes([data[19], data[20]])) / 256.0;
    quicktime(output, None, "AverageFrameRate", Value::Float(rate), None);
    let frame_rate = data[21] >> 6;
    tag(
        output,
        "ConstantFrameRate",
        u32::from(frame_rate),
        [
            "Unknown",
            "Constant Frame Rate",
            "Each Temporal Layer is Constant Frame Rate",
        ]
        .get(usize::from(frame_rate))
        .copied(),
    );
    tag(
        output,
        "NumTemporalLayers",
        u32::from((data[21] >> 3) & 7),
        None,
    );
    let nested = (data[21] >> 2) & 1;
    tag(
        output,
        "TemporalIDNested",
        u32::from(nested),
        Some(if nested == 0 { "No" } else { "Yes" }),
    );
}

struct Patch {
    span: Range<u64>,
    id: u64,
    bytes: Vec<u8>,
}

enum Part {
    Copy(Range<u64>),
    New(u64, Vec<u8>),
}

impl Part {
    fn size(&self) -> u64 {
        match self {
            Self::Copy(span) => span.end - span.start,
            Self::New(_, bytes) => bytes.len() as u64,
        }
    }
}

impl Meta {
    fn encode(
        &self,
        locations: &Locations,
        primary: u64,
        added: &[(u64, Family)],
    ) -> Result<Vec<u8>, Error> {
        let iinf = self.child(b"iinf");
        let iref = self.child(b"iref");
        if !added.is_empty() && iinf.is_none() {
            return Err(Error::UnsafeRewrite("missing HEIF item information box"));
        }
        let mut inf = Vec::new();
        let mut refs = Vec::new();
        let ref_version = iref.map_or(u8::from(primary > u16::MAX.into()), |item| {
            self.data[item.data.start as usize]
        });
        for &(id, family) in added {
            let wide = id > u16::MAX.into();
            let mut data = vec![if wide { 3 } else { 2 }, 0, 0, 1];
            put(&mut data, if wide { 4 } else { 2 }, id)?;
            data.extend([0, 0]);
            data.extend(if family == Family::Exif {
                b"Exif\0".as_slice()
            } else {
                b"mime\0application/rdf+xml\0"
            });
            boxes::append(&mut inf, b"infe", &data)?;
            let width = if ref_version == 0 { 2 } else { 4 };
            data.clear();
            put(&mut data, width, id)?;
            data.extend([0, 1]);
            put(&mut data, width, primary)?;
            boxes::append(&mut refs, b"cdsc", &data)?;
        }
        let mut data = self.data[..4].to_vec();
        for child in &self.children {
            match &child.id {
                b"iloc" => boxes::append(&mut data, b"iloc", &locations.encode()?)?,
                b"iinf" if !added.is_empty() => {
                    let mut body = range(&self.data, child.data.clone()).to_vec();
                    let width = if body[0] == 0 { 2 } else { 4 };
                    let count = uint(&mut &body[4..], width)? + added.len() as u64;
                    let mut field = Vec::new();
                    put(&mut field, width, count)?;
                    body[4..4 + width].copy_from_slice(&field);
                    body.extend(&inf);
                    boxes::append(&mut data, b"iinf", &body)?;
                    if iref.is_none() {
                        let mut body = vec![ref_version, 0, 0, 0];
                        body.extend(&refs);
                        boxes::append(&mut data, b"iref", &body)?;
                    }
                }
                b"iref" if !refs.is_empty() => {
                    let mut body = range(&self.data, child.data.clone()).to_vec();
                    body.extend(&refs);
                    boxes::append(&mut data, b"iref", &body)?;
                }
                _ => data.extend(range(&self.data, child.span.clone())),
            }
            if !added.is_empty() && self.primary.is_none() && &child.id == b"hdlr" {
                let width = if primary > u16::MAX.into() { 4 } else { 2 };
                let mut body = vec![u8::from(width == 4), 0, 0, 0];
                put(&mut body, width, primary)?;
                boxes::append(&mut data, b"pitm", &body)?;
            }
        }
        let mut metadata = Vec::new();
        boxes::append(&mut metadata, b"meta", &data)?;
        Ok(metadata)
    }

    fn write_plan(
        &self,
        input: &mut (impl Read + Seek),
        output: &mut impl Write,
        list: &[BoxHeader],
        mut locations: Locations,
        added: &[(u64, Family)],
        mut patches: Vec<Patch>,
    ) -> Result<(), Error> {
        let primary = self
            .primary()
            .ok_or(Error::UnsafeRewrite("missing HEIF primary item"))?;
        patches.sort_by_key(|patch| patch.span.start);
        let provisional = self.encode(&locations, primary, added)?;
        let mut cursor = 0;
        let mut parts = Vec::new();
        let mut stashed = Vec::new();
        let mut mapped = Vec::new();
        let mut rewritten_items = BTreeMap::new();
        let mut first = true;
        for item in list {
            if item.span == self.parent.span {
                cursor += provisional.len() as u64;
                parts.push((Vec::new(), Vec::new()));
                continue;
            }
            if &item.id != b"mdat" {
                cursor += item.span.end - item.span.start;
                parts.push((Vec::new(), vec![Part::Copy(item.span.clone())]));
                continue;
            }
            let mut contents = Vec::new();
            let mut old = item.data.start;
            let mut applicable = Vec::new();
            let mut others = Vec::new();
            for mut patch in std::mem::take(&mut patches) {
                if patch.span == (0..0) && first {
                    patch.span = old..old;
                    applicable.push(patch);
                } else if patch.span.start >= item.data.start && patch.span.end <= item.data.end {
                    applicable.push(patch);
                } else {
                    others.push(patch);
                }
            }
            patches = others;
            for patch in applicable {
                if patch.span.start < old {
                    return Err(Error::UnsafeRewrite("overlapping HEIF metadata extents"));
                }
                if old != patch.span.start {
                    contents.push(Part::Copy(old..patch.span.start));
                }
                contents.push(Part::New(patch.id, patch.bytes));
                old = patch.span.end;
            }
            if old < item.data.end {
                contents.push(Part::Copy(old..item.data.end));
            }
            let size = contents.iter().map(Part::size).sum();
            let header = boxes::header(b"mdat", size)?;
            cursor += header.len() as u64;
            for part in &contents {
                match part {
                    Part::Copy(span) => mapped.push((span.clone(), cursor)),
                    Part::New(id, bytes) => {
                        rewritten_items.insert(*id, (cursor, bytes.len() as u64));
                    }
                }
                cursor += part.size();
            }
            parts.push((header, contents));
            first = false;
        }
        if !patches.is_empty() {
            return Err(Error::UnsafeRewrite("HEIF metadata outside media data"));
        }
        let map = |start: u64, length: u64| -> Result<u64, Error> {
            let end = start.checked_add(length).ok_or(MALFORMED)?;
            mapped
                .iter()
                .find_map(|(span, new)| {
                    (start >= span.start && end <= span.end).then(|| new + start - span.start)
                })
                .ok_or(Error::UnsafeRewrite(
                    "HEIF item overlaps a metadata edit or falls outside media data",
                ))
        };
        for item in &mut locations.entries {
            if item.reference != 0 || item.method == 1 {
                continue;
            }
            if item.method != 0 {
                return Err(Error::UnsafeRewrite("derived HEIF item offsets"));
            }
            if let Some((at, length)) = rewritten_items.get(&item.id) {
                let extent = item.extents.first_mut().ok_or(MALFORMED)?;
                if locations.offset_width != 0 {
                    if item.base != 0 {
                        item.base = *at;
                        extent.offset = 0;
                    } else {
                        extent.offset = *at;
                    }
                } else {
                    item.base = *at;
                }
                extent.length = *length;
                continue;
            }
            if item.extents.is_empty() {
                continue;
            }
            stashed.clear();
            for extent in &item.extents {
                let old = item.base.checked_add(extent.offset).ok_or(MALFORMED)?;
                stashed.push(map(old, extent.length)?);
            }
            if item.base != 0 || (locations.offset_width == 0 && locations.base_width != 0) {
                let old_offset = item.extents[0].offset;
                item.base = stashed[0].checked_sub(old_offset).unwrap_or(stashed[0]);
            }
            for (extent, new) in item.extents.iter_mut().zip(stashed.iter()) {
                extent.offset = new.checked_sub(item.base).ok_or(MALFORMED)?;
            }
        }
        let meta = self.encode(&locations, primary, added)?;
        debug_assert_eq!(meta.len(), provisional.len());
        for (item, (header, parts)) in list.iter().zip(parts) {
            if item.span == self.parent.span {
                output.write_all(&meta)?;
            } else {
                output.write_all(&header)?;
                for part in parts {
                    match part {
                        Part::Copy(span) => boxes::copy(input, output, span)?,
                        Part::New(_, bytes) => output.write_all(&bytes)?,
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // version 0, 4-byte offsets, no lengths: item 1 counts two extents and
    // stores one
    #[test]
    fn reads_one_extent_when_extents_have_no_length() {
        let data = [0, 0, 0, 0, 0x40, 0, 0, 1, 0, 1, 0, 0, 0, 2, 0, 0, 1, 0];
        let table = Locations::parse(&data).unwrap();
        assert_eq!(table.entries[0].extents.len(), 1);
        assert_eq!(table.entries[0].extents[0].offset, 256);
    }
}
