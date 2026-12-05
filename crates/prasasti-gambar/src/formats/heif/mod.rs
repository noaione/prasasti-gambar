//! HEIF and AVIF metadata items in ISO base media files.

mod items;
mod mini;

use std::io::{Read, Seek, SeekFrom, Write};

use super::{
    blocks,
    boxes::{self, BoxHeader},
};
use crate::{
    Edit, Error, Group, Metadata, ReadOptions, Tag, Value, WriteOptions, WriteReport, exif,
};

const BRANDS: &[[u8; 4]] = &[
    *b"mif1", *b"mif2", *b"mif3", *b"msf1", *b"heic", *b"heix", *b"hevc", *b"hevx", *b"avif",
    *b"avis",
];

pub(crate) fn detect(head: &[u8]) -> bool {
    head.get(4..8) == Some(b"ftyp")
        && head
            .get(8..12)
            .is_some_and(|brand| BRANDS.iter().any(|known| known == brand))
}

fn text(data: &[u8]) -> String {
    String::from_utf8_lossy(data).into_owned()
}

fn quicktime(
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
    let mut deferred = Vec::new();
    let mut last_mdat = None;
    for item in rest {
        match &item.id {
            b"mini" => mini::read(input, item, &mut output, options, &mut budget)?,
            b"meta" => {
                let meta = items::Meta::read(input, item, &mut budget)?;
                meta.extract(&mut output, options)?;
                deferred.push(meta);
            }
            b"mdat" => last_mdat = Some(item),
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
