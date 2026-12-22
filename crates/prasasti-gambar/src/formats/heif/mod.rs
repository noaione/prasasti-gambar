//! HEIF and AVIF metadata items in ISO base media files.

mod items;
mod mini;
pub(super) mod tracks;

use std::io::{Read, Seek, SeekFrom, Write};

use super::{
    blocks,
    boxes::{self, BoxHeader},
};
use crate::{
    Edit, Error, Group, Metadata, ReadOptions, Tag, Value, WriteOptions, WriteReport, exif,
};

const BRANDS: &[[u8; 4]] = &[
    *b"mif1", *b"mif2", *b"mif3", *b"msf1", *b"msf3", *b"heic", *b"heix", *b"hevc", *b"hevx",
    *b"avif", *b"avis",
];

const XMP_UUID: &[u8; 16] = b"\xbe\x7a\xcf\xcb\x97\xa9\x42\xe8\x9c\x71\x99\x94\x91\xe3\xaf\xac";

pub(crate) fn detect(head: &[u8]) -> bool {
    head.get(4..8) == Some(b"ftyp")
        && head
            .get(8..12)
            .is_some_and(|brand| BRANDS.iter().any(|known| known == brand))
}

fn text(data: &[u8]) -> String {
    String::from_utf8_lossy(data).into_owned()
}

pub(super) fn quicktime(
    output: &mut Metadata,
    location: Option<&str>,
    name: &str,
    value: impl Into<Value>,
    display: Option<&str>,
) {
    let mut tag = Tag::new(Group::QuickTime, name, value.into());
    tag.display = display.map(str::to_owned);
    tag.location = location.map(Into::into);
    output.tags.push(tag);
}

fn file_type(data: &[u8]) -> Result<Metadata, Error> {
    let major = data
        .get(..4)
        .ok_or(Error::InvalidContainer("truncated HEIF brand"))?;
    if major == b"msf3" {
        if let Some(brand) = data
            .get(4..)
            .filter(|brand| brand.len() == 4 && brand.iter().all(u8::is_ascii_alphanumeric))
        {
            let brand = text(brand);
            let mut output = blocks::file(
                "MSF3",
                &brand.to_ascii_uppercase(),
                &format!("image/{brand}"),
            );
            quicktime(
                &mut output,
                None,
                "MajorBrand",
                "msf3",
                Some("Multi-Sequence Format v3"),
            );
            quicktime(&mut output, None, "CompatibleBrand", brand, None);
            return Ok(output);
        }
        let (kind, mime) = match data.get(4..8) {
            Some(b"avif" | b"avis" | b"avio" | b"miaf") => ("AVIF", "image/avif"),
            Some(b"heic") => ("HEIC", "image/heic"),
            Some(b"hevc") => ("HEICS", "image/heic-sequence"),
            Some(b"mif1" | b"heix") => ("HEIF", "image/heif"),
            Some(b"msf1") => ("HEIFS", "image/heif-sequence"),
            _ => ("MP4", "video/mp4"),
        };
        let mut output = blocks::file(kind, kind, mime);
        quicktime(
            &mut output,
            None,
            "MajorBrand",
            "msf3",
            Some("Multi-Sequence Format v3"),
        );
        brands(&mut output, data);
        return Ok(output);
    }
    let avif = major == b"avif"
        || major == b"avis"
        || (major == b"mif3" && data.get(4..8) == Some(b"avif"));
    let kind = match major {
        b"mif3" => "MIF3",
        _ if avif => "AVIF",
        b"heic" | b"heix" => "HEIC",
        _ => "HEIF",
    };
    let mime = if avif {
        "image/avif"
    } else if kind == "HEIC" {
        "image/heic"
    } else {
        "image/heif"
    };
    let mut output = blocks::file(kind, if avif { "AVIF" } else { kind }, mime);
    let display = match major {
        b"mif1" => Some("High Efficiency Image Format still image (.HEIF)"),
        b"mif3" => Some("Multi-Image Format v3"),
        b"avif" => Some("AV1 Image File Format (.AVIF)"),
        _ => None,
    };
    quicktime(&mut output, None, "MajorBrand", text(major), display);
    if major == b"mif3" {
        if let Some(brand) = data.get(4..8) {
            quicktime(&mut output, None, "CompatibleBrand", text(brand), None);
        }
    } else {
        brands(&mut output, data);
    }
    Ok(output)
}

/// MinorVersion and CompatibleBrands of an `ftyp` box.
pub(crate) fn brands(output: &mut Metadata, data: &[u8]) {
    if let Some(version) = data.get(4..8) {
        quicktime(
            output,
            None,
            "MinorVersion",
            format!(
                "{:x}.{:x}.{:x}",
                u16::from_be_bytes([version[0], version[1]]),
                version[2],
                version[3]
            ),
            None,
        );
        let list = data[8..]
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|value| !value.contains(&0))
            .map(|value| text(value).into())
            .collect::<Vec<_>>();
        if !list.is_empty() {
            quicktime(output, None, "CompatibleBrands", Value::List(list), None);
            output.tags.last_mut().expect("brand tag").list = true;
        }
    }
}

fn read_boxes(input: &mut (impl Read + Seek)) -> Result<(Vec<BoxHeader>, u64), Error> {
    let size = input.seek(SeekFrom::End(0))?;
    Ok((boxes::scan(input, 0..size)?, size))
}

pub(crate) fn read(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
) -> Result<Metadata, Error> {
    let (list, _) = read_boxes(input)?;
    let mut budget = options.max_metadata_bytes;
    let (ftyp, rest) = list.split_first().ok_or(Error::UnsupportedFormat)?;
    let data = blocks::bytes(input, ftyp.data.clone(), &mut budget)?;
    let mut output = file_type(&data)?;
    let sequence = data.starts_with(b"msf3");
    let mut deferred = Vec::new();
    let mut last_mdat = None;
    let mut media_bytes = 0;
    let mut seconds = 0.0;
    for item in rest {
        match &item.id {
            b"SEAL" => {
                let data = blocks::bytes(input, item.data.clone(), &mut budget)?;
                crate::xmp::extract_seal(&data, &mut output);
            }
            b"mini" => mini::read(input, item, &mut output, options, &mut budget)?,
            b"meta" => {
                let meta = items::Meta::read(input, item, &mut budget)?;
                meta.extract(&mut output, options, sequence)?;
                deferred.push(meta);
            }
            b"moov" if sequence => {
                seconds = tracks::read(input, item, &mut output, &mut budget, None)?
            }
            b"uuid" if sequence && item.data.end - item.data.start >= 16 => {
                let start = item.data.start + 16;
                if blocks::bytes(input, item.data.start..start, &mut budget)? == XMP_UUID {
                    let data = blocks::bytes(input, start..item.data.end, &mut budget)?;
                    blocks::Family::Xmp.extract(&data, start, &mut output, options);
                }
            }
            b"mdat" => {
                last_mdat = Some(item);
                media_bytes += item.data.end - item.data.start;
            }
            _ => {}
        }
    }
    if let Some(item) = last_mdat {
        quicktime(
            &mut output,
            None,
            "MediaDataSize",
            Value::Unsigned(item.data.end - item.data.start),
            None,
        );
        quicktime(
            &mut output,
            None,
            "MediaDataOffset",
            Value::Unsigned(item.data.start),
            None,
        );
    }
    let mut secondary = Metadata::default();
    let mut documents = items::ItemDocuments::default();
    for meta in deferred {
        documents.next_meta();
        meta.extract_items(
            input,
            &mut output,
            &mut secondary,
            &mut documents,
            options,
            &mut budget,
        )?;
        meta.extract_properties(&mut secondary, options, Some(&mut documents))?;
    }
    if let Some(index) = output
        .tags
        .iter()
        .position(|tag| tag.group() == Group::File && tag.name() == "ExifByteOrder")
        && let Some(dimensions) = output
            .tags
            .iter()
            .position(|tag| tag.group() == Group::File && tag.name() == "ImageWidth")
        && index > dimensions
    {
        let order = output.tags.remove(index);
        output.tags.insert(dimensions, order);
    }
    exif::composites(&mut output);
    tracks::bitrate(&mut output, media_bytes, seconds);
    output.tags.extend(secondary.tags);
    output.diagnostics.extend(secondary.diagnostics);
    Ok(output)
}

pub(crate) fn rewrite(
    input: &mut (impl Read + Seek),
    output: &mut impl Write,
    edits: &[Edit],
    options: &WriteOptions,
) -> Result<WriteReport, Error> {
    let (list, len) = read_boxes(input)?;
    if edits.is_empty() {
        boxes::copy(input, output, 0..len)?;
        return Ok(WriteReport {
            outcomes: Vec::new(),
            warnings: Vec::new(),
        });
    }
    let mut budget = ReadOptions::default().max_metadata_bytes;
    if let Some(ftyp) = list
        .first()
        .filter(|item| item.data.end - item.data.start >= 4)
        && blocks::bytes(input, ftyp.data.start..ftyp.data.start + 4, &mut budget)? == b"msf3"
    {
        return Err(Error::UnsafeRewrite("Can't currently write msf3 files"));
    }
    if let Some(item) = list.iter().find(|item| &item.id == b"mini") {
        let (replacement, report) = mini::rewrite(input, item, edits, options, &mut budget)?;
        if let Some(rewrite) = replacement {
            boxes::copy(input, output, 0..item.span.start)?;
            rewrite.write(input, output)?;
            boxes::copy(input, output, item.span.end..len)?;
        } else {
            boxes::copy(input, output, 0..len)?;
        }
        return Ok(report);
    }
    let mut metas = list.iter().filter(|item| &item.id == b"meta");
    let item = metas
        .next()
        .ok_or(Error::InvalidContainer("missing HEIF meta box"))?;
    if metas.next().is_some()
        || list
            .iter()
            .any(|item| matches!(&item.id, b"moov" | b"moof" | b"sidx" | b"mfra"))
    {
        return Err(Error::UnsafeRewrite(
            "HEIF with tracks, indices or multiple meta boxes",
        ));
    }
    items::Meta::read(input, item, &mut budget)?.rewrite(
        input,
        output,
        &list,
        edits,
        options,
        &mut budget,
    )
}
