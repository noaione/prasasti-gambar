//! Camera maker notes. Each vendor folder holds hand-written helpers and a
//! `tables.rs` generated from the reference by `tools/gen_makernotes.py`;
//! this module holds what the generated code reads and writes with.

mod apple;
mod canon;
mod canonraw;
pub(crate) mod canonvrd;
mod casio;
mod convert;
pub(crate) use convert::print_fraction;
mod composite_tables;
mod detect;
pub(crate) mod flir;
mod fujifilm;
mod ge;
mod hasselblad;
mod jvc;
mod kodak;
mod layout;
mod lens;
mod minolta;
mod minoltaraw;
mod motorola;
mod nikon;
mod olympus;
mod panasonic;
mod pentax;
mod phaseone;
mod plist;
mod ricoh;
mod samsung;
mod sanyo;
mod sigma;
use canon::LENS_TYPE as CANON_LENSES;
pub(crate) use lens::{KeyTable, lens_id};
pub(crate) use sigma::LENS_TYPE as SIGMA_LENSES;
use sony::LENS_TYPE2 as SONY_E_LENSES;
mod sony;
mod vendors;

use std::fmt::Display;
use std::sync::LazyLock;

use crate::exif::Kind;
use crate::{ByteOrder, Group, Metadata, Rational, ReadOptions, Tag, Value};
use layout::{Base, Layout, Note, Order};

/// The TIFF block a maker note's values may point into: whole, or the
/// pieces a streamed TIFF file loaded for it.
#[derive(Clone, Copy)]
pub(crate) enum TiffBytes<'a> {
    Whole(&'a [u8]),
    Pieces(&'a Pieces),
}

impl<'a> TiffBytes<'a> {
    /// `len` bytes at `start` of the TIFF block; a missing piece is
    /// remembered so the file can load it.
    pub fn get(self, start: usize, len: usize) -> Option<&'a [u8]> {
        let end = start.checked_add(len)?;
        match self {
            Self::Whole(block) => block.get(start..end),
            Self::Pieces(pieces) => pieces.get(start, end),
        }
    }
}

/// Byte ranges of a TIFF file read from a stream, by offset.
#[derive(Default)]
pub(crate) struct Pieces {
    loaded: Vec<(usize, Vec<u8>)>,
    wanted: std::cell::RefCell<Vec<(usize, usize)>>,
}

impl Pieces {
    fn get(&self, start: usize, end: usize) -> Option<&[u8]> {
        let found = self
            .loaded
            .iter()
            .find_map(|(at, bytes)| bytes.get(start.checked_sub(*at)?..end.checked_sub(*at)?));
        if found.is_none() {
            self.wanted.borrow_mut().push((start, end));
        }
        found
    }

    /// The ranges asked for and not loaded, sorted and without repeats.
    pub fn wanted(&self) -> Vec<(usize, usize)> {
        let mut wanted = self.wanted.take();
        wanted.sort_unstable();
        wanted.dedup();
        wanted
    }

    pub fn load(&mut self, start: usize, bytes: Vec<u8>) {
        self.loaded.push((start, bytes));
    }
}

/// What a maker note reads beyond itself.
#[derive(Clone)]
pub(crate) struct Parent<'a> {
    pub make: String,
    pub model: String,
    /// The TIFF block, for values outside the note; `None` when the note
    /// was moved out of it.
    pub block: Option<TiffBytes<'a>>,
    /// The TIFF file's type, as `ERF`; empty for EXIF in other files.
    pub tiff_type: &'static str,
    /// IFD0 Software, which some conditions read.
    pub software: String,
    /// The containing EXIF's byte order.
    pub exif_order: ByteOrder,
}

/// Reads a maker note. `data` is the MakerNote field, `at` its offset in
/// the TIFF block and `tiff` the TIFF block's offset in the file.
pub(crate) fn extract(
    data: &[u8],
    at: u64,
    tiff: i64,
    order: ByteOrder,
    parent: &Parent<'_>,
    output: &mut Metadata,
    options: &ReadOptions,
) {
    let model = &parent.model;
    let Some(note) = detect::detect(data, &parent.make, model) else {
        return;
    };
    let Some(layout) = note.locate(data, at, tiff, order, parent) else {
        return;
    };
    // the reference reports the note's byte order when it differs from EXIF's
    if note.table.is_some() && layout.order != parent.exif_order {
        let mut tag = Tag::new(
            Group::File,
            "MakerNoteByteOrder",
            match layout.order {
                ByteOrder::Little => "II",
                ByteOrder::Big => "MM",
            }
            .into(),
        );
        tag.display = Some(
            match layout.order {
                ByteOrder::Little => "Little-endian (Intel, II)",
                ByteOrder::Big => "Big-endian (Motorola, MM)",
            }
            .into(),
        );
        output.tags.push(tag);
    }
    // shortcut: FixOffsets and Validate are not applied, add them with the
    // vendors that need them
    if let Some(table) = note.table {
        let first = output.tags.len();
        vendors::read(
            table,
            data,
            at,
            &layout,
            parent,
            output,
            options.unknown_tags,
        );
        for names in [
            ("PreviewImageStart", "PreviewImageLength", "PreviewImage"),
            // an Olympus Composite, filed in the start tag's groups
            (
                "ZoomedPreviewStart",
                "ZoomedPreviewLength",
                "ZoomedPreviewImage",
            ),
        ] {
            preview(output, first, &layout, data, at, names);
        }
    }
}

/// Reads Nikon's NEFInfo (tag 0xc7d5 of a NEF or NRW): a `Nikon` header and
/// a TIFF block of its own, which its offsets count from.
pub(crate) fn nikon_nef_info(
    data: &[u8],
    parent: &Parent<'_>,
    output: &mut Metadata,
    options: &ReadOptions,
) {
    let Some(tiff) = data.strip_prefix(b"Nikon\0").and_then(|rest| rest.get(4..)) else {
        return;
    };
    let order = match tiff.get(..2) {
        Some(b"II") => ByteOrder::Little,
        Some(b"MM") => ByteOrder::Big,
        _ => return,
    };
    let layout = Layout {
        start: 8,
        base: 0,
        order,
        file: 0,
        entry_based: false,
        block: None,
        tiff_type: parent.tiff_type,
        software: &parent.software,
    };
    vendors::read(
        detect::Table::NikonNEFInfo,
        tiff,
        0,
        &layout,
        parent,
        output,
        options.unknown_tags,
    );
}

/// Reads the records of a Canon CRW file's CIFF heap (see `canonraw`).
pub(crate) fn canon_raw(
    records: &[u8],
    order: ByteOrder,
    parent: &Parent<'_>,
    output: &mut Metadata,
    options: &ReadOptions,
) {
    let layout = Layout {
        start: 0,
        base: 0,
        order,
        file: 0,
        entry_based: false,
        block: None,
        tiff_type: "",
        software: "",
    };
    vendors::read(
        detect::Table::CanonRawMain,
        records,
        0,
        &layout,
        parent,
        output,
        options.unknown_tags,
    );
}

/// Reads a PRD, WBG or RIF segment of a Minolta MRW file; other segments
/// are skipped.
pub(crate) fn minolta_raw(
    segment: &[u8],
    data: &[u8],
    parent: &Parent<'_>,
    output: &mut Metadata,
    options: &ReadOptions,
) {
    let table = match segment {
        b"\0PRD" => detect::Table::MinoltaRawPRD,
        b"\0WBG" => detect::Table::MinoltaRawWBG,
        b"\0RIF" => detect::Table::MinoltaRawRIF,
        _ => return,
    };
    let layout = Layout {
        start: 0,
        base: 0,
        order: ByteOrder::Big,
        file: 0,
        entry_based: false,
        block: None,
        tiff_type: "",
        software: "",
    };
    vendors::read(
        table,
        data,
        0,
        &layout,
        parent,
        output,
        options.unknown_tags,
    );
}

/// The reference's ProcessSR2 for an ARW or SR2 file: the SR2Private IFD
/// IFD0's DNGPrivateData points at, then the SR2SubIFD it locates, read
/// after Decrypt with the key it holds.
pub(crate) fn sony_sr2(
    offset: u32,
    order: ByteOrder,
    parent: &Parent<'_>,
    output: &mut Metadata,
    options: &ReadOptions,
) {
    let Some(file) = parent.block else {
        return;
    };
    let start = offset as usize;
    let Some(count) = file
        .get(start, 2)
        .map(|count| usize::from(order.u16(count)))
    else {
        return;
    };
    let Some(ifd) = file.get(start + 2, count * 12) else {
        return;
    };
    let (mut sub, mut length, mut key) = (None, None, None);
    let mut tags = Tags::new(output, "SR2", &parent.make, options.unknown_tags);
    for entry in ifd.as_chunks::<12>().0 {
        let value = match (order.u16(&entry[2..]), order.u32(&entry[4..])) {
            (3, 1) => order.u32(&entry[8..]) & 0xffff,
            // SR2SubIFDKey is often stored as undefined[4], read as int32u
            (4, 1) | (7, 4) => order.u32(&entry[8..]),
            // shortcut: lists and the other SR2Private entries (IDC_IFD,
            // MRWInfo and more) are skipped, add them with a file that holds them
            _ => continue,
        };
        match order.u16(entry) {
            0x7200 => sub = Some(tags.add("SR2SubIFDOffset", value).raw_value().clone()),
            0x7201 => length = Some(tags.add("SR2SubIFDLength", value).raw_value().clone()),
            0x7221 => {
                tags.add("SR2SubIFDKey", value)
                    .set_print(format!("0x{value:08x}"));
                key = Some(value);
            }
            _ => {}
        }
    }
    drop(tags);
    let (Some(sub), Some(length), Some(key)) = (
        sub.and_then(|sub| sub.as_u64()),
        length.and_then(|length| length.as_u64()),
        key,
    ) else {
        return;
    };
    let (Ok(sub), Ok(length)) = (usize::try_from(sub), usize::try_from(length)) else {
        return;
    };
    let Some(data) = file.get(sub, length).filter(|_| sub != 0 && length != 0) else {
        return;
    };
    let mut data = data.to_vec();
    sony::decrypt(&mut data, key);
    let layout = Layout {
        start: 0,
        base: 0,
        order,
        file: 0,
        entry_based: false,
        block: None,
        tiff_type: parent.tiff_type,
        software: &parent.software,
    };
    vendors::read(
        detect::Table::SonySR2SubIFD,
        &data,
        sub as u64,
        &layout,
        parent,
        output,
        options.unknown_tags,
    );
}

pub(crate) use canon::original_decision_data as decision_data;

/// Canon's OriginalDecisionData composite, which needs the file itself.
pub(crate) fn original_decision_data(
    input: &mut (impl std::io::Read + std::io::Seek),
    output: &mut Metadata,
) -> std::io::Result<()> {
    let offset = output
        .tags
        .iter()
        .find(|tag| tag.name() == "OriginalDecisionDataOffset")
        .and_then(|tag| tag.value().as_f64());
    let Some(offset) = offset.filter(|&offset| offset > 0.0) else {
        return Ok(());
    };
    match canon::original_decision_data(input, offset as u64)? {
        Ok(data) => output.tags.push(Tag::new(
            Group::Composite,
            "OriginalDecisionData",
            Value::Bytes(data),
        )),
        Err(message) => output.diagnostics.push(crate::Diagnostic {
            location: None,
            offset: offset as u64,
            message,
        }),
    }
    Ok(())
}

/// The maker-note composites, with the reference's composite table keys.
pub(crate) fn composites(output: &Metadata, scale: Option<f64>) -> Vec<(&'static str, Tag)> {
    let find = |group: &str, name: &str| {
        output.tags.iter().find(|tag| {
            tag.group == Group::MakerNotes
                && tag.location.as_deref() == Some(group)
                && tag.name() == name
        })
    };
    let mut tags = canon::composites(output, scale);
    if let (Some(time), Some(rate)) = (find("Apple", "RunTimeValue"), find("Apple", "RunTimeScale"))
        && let (Some(time), Some(rate)) = (time.value().as_f64(), rate.value().as_f64())
        && rate != 0.0
    {
        let seconds = time / rate;
        let value = Value::Float(seconds);
        let mut tag = Tag::new(Group::Composite, "RunTimeSincePowerUp", value);
        tag.display = Some(crate::formats::duration(seconds));
        tags.push(("Apple-RunTimeSincePowerUp", tag));
    }
    if let (Some(year), Some(day)) = (
        find("Kodak", "YearCreated"),
        find("Kodak", "MonthDayCreated"),
    ) {
        let date = format!("{}:{}", year.value(), day.value());
        let tag = Tag::new(Group::Composite, "DateCreated", date.into());
        tags.push(("Kodak-DateCreated", tag));
    }
    if let (Some(as_shot), Some(black)) = (
        find("Samsung", "WB_RGGBLevelsUncorrected"),
        find("Samsung", "WB_RGGBLevelsBlack"),
    ) {
        let as_shot = convert::integers(as_shot.value());
        let black = convert::integers(black.value());
        let levels: Vec<_> = as_shot
            .into_iter()
            .zip(black)
            .map(|(gain, offset)| gain - offset)
            .collect();
        if levels.len() == 4 {
            tags.push((
                "Samsung-WB_RGGBLevels",
                Tag::new(Group::Composite, "WB_RGGBLevels", levels.into()),
            ));
        }
    }
    if let Some(mode) = find("Nikon", "FocusMode") {
        let manual = mode
            .value()
            .to_string()
            .get(..6)
            .is_some_and(|word| word.eq_ignore_ascii_case("manual"));
        let mut tag = Tag::new(
            Group::Composite,
            "AutoFocus",
            Value::Unsigned(u64::from(!manual)),
        );
        tag.display = Some(if manual { "Off" } else { "On" }.into());
        tags.push(("Nikon-AutoFocus", tag));
    }
    // Nikon's LensID: the raw lens data as hex bytes, named by its table
    let any = |name: &str| output.get(&crate::TagSelector::named(name));
    let nikon = [
        find("Nikon", "LensIDNumber"),
        any("LensFStops"),
        any("MinFocalLength"),
        any("MaxFocalLength"),
        any("MaxApertureAtMinFocal"),
        any("MaxApertureAtMaxFocal"),
        any("MCUVersion"),
        find("Nikon", "LensType"),
    ];
    if nikon.iter().all(Option::is_some) {
        let id = nikon
            .iter()
            .flatten()
            .map(|tag| format!("{:02X}", tag.raw_value().as_f64().unwrap_or(0.0) as i64))
            .collect::<Vec<_>>()
            .join(" ");
        let display = composite_tables::NIKON_LENS_IDS
            .get(&id)
            .map_or_else(|| format!("Unknown ({id})"), str::to_owned);
        let mut tag = Tag::new(Group::Composite, "LensID", id.into());
        tag.display = Some(display);
        tags.push(("Nikon-LensID", tag));
    }
    if let (Some(model), Some(scene), Some(kind)) =
        (any("Model"), any("SceneMode"), any("AdvancedSceneType"))
    {
        let value = format!("{} {} {}", model.value(), scene.value(), kind.value());
        let mut tag = Tag::new(Group::Composite, "AdvancedSceneMode", value.clone().into());
        tag.display = Some(advanced_scene_mode(&value));
        tags.push(("Panasonic-AdvancedSceneMode", tag));
    }
    if let (Some(extender), Some(lens), Some(aperture)) = (
        find("Olympus", "Extender"),
        find("Olympus", "LensType"),
        any("MaxApertureValue"),
    ) {
        let status = olympus::extender_status(
            &extender.value().to_string(),
            &lens.display_value(),
            aperture.value().as_f64().unwrap_or(0.0),
        );
        let mut tag = Tag::new(Group::Composite, "ExtenderStatus", Value::Unsigned(status));
        tag.display = Some(["Not attached", "Attached", "Removed"][status as usize].into());
        tags.push(("Olympus-ExtenderStatus", tag));
    }
    // the reference's formula from Minolta's WBInfoA100, which it notes may
    // read a magnification rather than a distance
    if let (Some(position), Some(focal)) = (
        find("Sony", "FocusPosition2"),
        any("FocalLengthIn35mmFormat"),
    ) && let Some(position) = position
        .value()
        .as_f64()
        .filter(|position| *position != 0.0)
    {
        let (value, display) = if position >= 255.0 {
            (Value::Text("inf".into()), "inf".to_owned())
        } else {
            let focal = focal.value().as_f64().unwrap_or(0.0);
            let distance = (2f64.powf(position / 16.0 - 5.0) + 1.0) * focal / 1000.0;
            (
                Value::Float(distance),
                format!("{} m", crate::number::general(distance, 4)),
            )
        };
        let mut tag = Tag::new(Group::Composite, "FocusDistance2", value);
        tag.display = Some(display);
        tags.push(("Sony-FocusDistance2", tag));
    }
    if let (Some(lens), Some(kind)) = (find("Nikon", "Lens"), find("Nikon", "LensType")) {
        let mut tag = Tag::new(
            Group::Composite,
            "LensSpec",
            format!("{} {}", lens.value(), kind.value()).into(),
        );
        tag.display = Some(format!("{} {}", lens.display_value(), kind.display_value()));
        tags.push(("Nikon-LensSpec", tag));
    }
    tags
}

/// The print of Panasonic's AdvancedSceneMode: the scene and scene type
/// after the model, or the shooting mode with the scene type.
fn advanced_scene_mode(value: &str) -> String {
    use composite_tables::{PANASONIC_SCENES, PANASONIC_SHOOTING_MODES};
    if let Some(name) = PANASONIC_SCENES.get(value) {
        return name.to_owned();
    }
    static LAST_TWO: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"^.* (\d+ \d+)").expect("scene pattern"));
    let value = LAST_TWO.replace(value, "$1").into_owned();
    if let Some(name) = PANASONIC_SCENES.get(&value) {
        return name.to_owned();
    }
    let words: Vec<&str> = value.split(' ').collect();
    if let Some(mode) = words
        .first()
        .and_then(|word| PANASONIC_SHOOTING_MODES.get(word))
    {
        let kind = words.get(1).copied().unwrap_or("");
        return match crate::number::numify(kind) {
            1.0 => mode.to_owned(),
            5.0 => format!("{mode} (intelligent auto)"),
            7.0 => format!("{mode} (intelligent auto plus)"),
            _ => format!("{mode} ({kind})"),
        };
    }
    format!("Unknown ({value})")
}

/// The reference's Composite PreviewImage from a maker note's start and
/// length, in their group; it comes after every other tag, so it replaces
/// a PreviewImage of the note itself.
fn preview(
    output: &mut Metadata,
    first: usize,
    layout: &Layout,
    note: &[u8],
    at: u64,
    (start_name, length_name, name): (&str, &str, &str),
) {
    let tags = &output.tags[first..];
    let find = |name: &str| tags.iter().rev().find(|tag| tag.name() == name);
    let (Some(start), Some(length)) = (find(start_name), find(length_name)) else {
        return;
    };
    let (Some(start), Some(length)) = (start.raw_value().as_u64(), length.raw_value().as_u64())
    else {
        return;
    };
    let location = tags
        .iter()
        .rev()
        .find(|tag| tag.name() == start_name)
        .and_then(|tag| tag.location.clone());
    // an image inside the note itself, else from the TIFF block
    let (Ok(offset), Ok(length)) = (
        usize::try_from(start as i64 - layout.file),
        usize::try_from(length),
    ) else {
        return;
    };
    let inside = offset
        .checked_sub(at as usize)
        .and_then(|at| note.get(at..at.checked_add(length)?));
    let Some(image) = inside.or_else(|| layout.block?.get(offset, length)) else {
        return;
    };
    if image.is_empty() || image == b"none" {
        return;
    }
    let mut image = image.to_vec();
    if image.get(1..4) == Some(&[0xd8, 0xff, 0xdb]) {
        // Some Minolta previews have a damaged first SOI byte.
        image[0] = 0xff;
    }
    let mut tag = Tag::new(Group::MakerNotes, name, Value::Bytes(image));
    tag.location = location;
    output.tags.push(tag);
}

/// The maker note moved from offset `from` to `to` of a rewritten TIFF
/// block, or `None` when this vendor's note cannot move. A Canon note keeps
/// its layout: its offsets count from the TIFF header, so each out-of-line
/// value shifts with the block, and the footer the reference writes after
/// it points at the new start.
pub(crate) fn relocate(
    data: &[u8],
    (from, to): (u64, u64),
    order: ByteOrder,
    make: &str,
    model: &str,
    source: Option<&[u8]>,
    embedded: bool,
) -> Option<Vec<u8>> {
    if !make.starts_with("Canon") {
        let note = detect::detect(data, make, model)?;
        if note.table == Some(detect::Table::MinoltaMain) {
            return relocate_minolta(data, from, to, order, source);
        }
        // shortcut: in a whole TIFF or RAW file the notes also point at image
        // data, which needs each maker's own rules
        return embedded.then(|| relocate_checked(data, from, to, order, &note, make, model))?;
    }
    let mut note = data.to_vec();
    // a footer from an earlier write points at the old start
    let footer = |at: u64| -> Option<Vec<u8>> {
        let marker = match order {
            ByteOrder::Little => b"II\x2a\0",
            ByteOrder::Big => b"MM\0\x2a",
        };
        Some([marker.as_slice(), &order.put32(u32::try_from(at).ok()?)].concat())
    };
    if note.ends_with(&footer(from)?) {
        note.truncate(note.len() - 8);
    }
    let count = usize::from(order.u16(note.get(..2)?));
    // the reference writes the gap its GetMakerNoteOffset expects after the
    // IFD, so the values move when the camera left a different one
    let end = 2 + 12 * count;
    let first = (0..count)
        .filter_map(|index| {
            let field = note.get(2 + 12 * index..14 + 12 * index)?;
            let size = usize::try_from(order.u32(&field[4..]))
                .ok()?
                .checked_mul(Kind::from_id(order.u16(&field[2..]))?.width())?;
            (size > 4).then(|| u64::from(order.u32(&field[8..])).checked_sub(from))?
        })
        .min();
    let gap = match layout::expected_gaps(make, model).1.first() {
        Some(&gap) if gap == 0 || (5..=32).contains(&gap) => gap as usize,
        _ => 4,
    };
    let mut shift = 0i64;
    if let Some(first) = first.and_then(|first| usize::try_from(first).ok())
        && first != end + gap
    {
        let values = note.get(first..)?.to_vec();
        note.truncate(end);
        note.resize(end + gap, 0);
        note.extend(values);
        shift = (end + gap) as i64 - first as i64;
    }
    for index in 0..count {
        let raw = 2 + 12 * index;
        let field = note.get(raw..raw + 12)?;
        let size = usize::try_from(order.u32(&field[4..]))
            .ok()?
            .checked_mul(Kind::from_id(order.u16(&field[2..]))?.width())?;
        if size <= 4 {
            continue;
        }
        let offset = u64::from(order.u32(&field[8..]));
        // a value outside the note would not move with it
        let start = offset.checked_sub(from)?;
        if start.checked_add_signed(shift)?.checked_add(size as u64)? > note.len() as u64 {
            return None;
        }
        let moved = u32::try_from(start.checked_add(to)?.checked_add_signed(shift)?).ok()?;
        note[raw + 8..raw + 12].copy_from_slice(&order.put32(moved));
    }
    note.extend(footer(to)?);
    Some(note)
}

/// Moves another maker's note. Offsets counted from the TIFF header follow it
/// and those counted from the note stay. Makers do not all do as their layout
/// says, so both are tried: the result is read back, and the note is refused
/// unless every tag is as it was.
fn relocate_checked(
    data: &[u8],
    from: u64,
    to: u64,
    order: ByteOrder,
    note: &layout::Note,
    make: &str,
    model: &str,
) -> Option<Vec<u8>> {
    let parent = Parent {
        make: make.into(),
        model: model.into(),
        block: None,
        tiff_type: "",
        software: String::new(),
        exif_order: order,
    };
    let read = |data: &[u8], at: u64| {
        let mut found = Metadata::default();
        let options = ReadOptions {
            unknown_tags: true,
            ..ReadOptions::default()
        };
        extract(data, at, 0, order, &parent, &mut found, &options);
        found.tags
    };
    // text, binary and unknown notes hold no offsets the reference moves
    if note.table.is_none() {
        return Some(data.to_vec());
    }
    let layout = note.locate(data, from, 0, order, &parent)?;
    let delta = i64::try_from(to).ok()? - i64::try_from(from).ok()?;
    let values = outside_values(data, &layout).unwrap_or_default();
    // a value outside the note would not move with it
    let inside = |start: u64, length: u64| {
        start >= from && start.saturating_add(length) <= from + data.len() as u64
    };
    for (at, size) in &values {
        let offset = i64::from(layout.order.u32(&data[*at..]));
        let position = u64::try_from(layout.base.checked_add(offset)?).ok()?;
        if !inside(position, *size) {
            return None;
        }
    }
    let old = read(data, from);
    let unchanged = |moved: &[u8], base: i64| {
        // the reader repairs a base that is off, which would hide offsets left
        // behind, so the base has to be where it should
        let found = note.locate(moved, to, 0, order, &parent)?;
        let new = read(moved, to);
        let same = found.base == base
            && found.start == layout.start
            && old.len() == new.len()
            && old.iter().zip(&new).all(|(a, b)| {
                let pointer = a.name().ends_with("Start") || a.name().ends_with("Offset");
                // a preview the note points at has to be inside it
                let preview = a
                    .name()
                    .strip_suffix("Start")
                    .and_then(|stem| {
                        let length = format!("{stem}Length");
                        old.iter().find(|tag| tag.name() == length)
                    })
                    .and_then(|tag| tag.value().as_u64())
                    .zip(a.value().as_u64());
                a.name() == b.name()
                    && !preview.is_some_and(|(length, at)| length > 0 && !inside(at, length))
                    && (a.value() == b.value()
                        || pointer
                            && a.value()
                                .as_u64()
                                .zip(b.value().as_u64())
                                .is_some_and(|(a, b)| a.checked_add_signed(delta) == Some(b)))
            });
        Some(same)
    };
    let stays = || {
        let base = layout.base.checked_add(delta)?;
        unchanged(data, base)?.then(|| data.to_vec())
    };
    let follows = || {
        let mut moved = data.to_vec();
        for (at, _) in &values {
            let offset = i64::from(layout.order.u32(&data[*at..]));
            let new = u32::try_from(offset.checked_add(delta)?).ok()?;
            moved[*at..*at + 4].copy_from_slice(&layout.order.put32(new));
        }
        unchanged(&moved, layout.base)?.then_some(moved)
    };
    if matches!(note.base, layout::Base::Start(_)) {
        stays().or_else(follows)
    } else {
        follows().or_else(stays)
    }
}

/// Where each value the note's IFD stores elsewhere has its offset, and the
/// value's size. `None` when the note is not an IFD.
fn outside_values(data: &[u8], layout: &Layout) -> Option<Vec<(usize, u64)>> {
    let ifd = data.get(layout.start..)?;
    let count = usize::from(layout.order.u16(ifd.get(..2)?));
    let mut found = Vec::new();
    for index in 0..count {
        let at = 2 + 12 * index;
        let field = ifd.get(at..at + 12)?;
        let (kind, items) = (layout.order.u16(&field[2..]), layout.order.u32(&field[4..]));
        // zero padding
        if kind == 0 && items == 0 {
            continue;
        }
        let size = u64::from(items).checked_mul(Kind::from_id(kind)?.width() as u64)?;
        if size > 4 {
            found.push((layout.start + at + 8, size));
        }
    }
    Some(found)
}

/// Minolta's original IFD keeps offsets relative to the containing TIFF,
/// including the preview pointer when the preview is stored inside the note.
fn relocate_minolta(
    data: &[u8],
    from: u64,
    to: u64,
    order: ByteOrder,
    source: Option<&[u8]>,
) -> Option<Vec<u8>> {
    let order = layout::guess_order(data, order)?;
    let count = usize::from(order.u16(data.get(..2)?));
    let end = 2 + 12 * count;
    if order.u32(data.get(end..end + 4)?) != 0 {
        return None;
    }
    let fields = data[2..end].as_chunks::<12>().0;
    // Older DiMAGE files store the preview value outside the MakerNote.
    // ExifTool writes it among the other out-of-line values in tag order.
    let repack = fields.iter().any(|field| {
        order.u16(field) == 0x0081
            && order.u16(&field[2..]) == Kind::Undefined as u16
            && order.u32(&field[4..]) > 4
            && u64::from(order.u32(&field[8..])) >= from + data.len() as u64
    });
    let mut note = if repack {
        data[..end + 4].to_vec()
    } else {
        data.to_vec()
    };
    let preview_length = fields
        .iter()
        .find(|&field| order.u16(field) == 0x0089)
        .filter(|field| order.u16(&field[2..]) == Kind::Long as u16 && order.u32(&field[4..]) == 1)
        .map(|field| order.u32(&field[8..]));
    for (index, field) in fields.iter().enumerate() {
        let id = order.u16(field);
        let kind = Kind::from_id(order.u16(&field[2..]))?;
        let count = order.u32(&field[4..]);
        if kind == Kind::Ifd {
            return None;
        }
        let size = if id == 0x0088 {
            if kind != Kind::Long || count != 1 || repack {
                return None;
            }
            u64::from(preview_length?)
        } else {
            let size = u64::from(count) * kind.width() as u64;
            if size <= 4 {
                continue;
            }
            size
        };
        let offset = u64::from(order.u32(&field[8..]));
        if id == 0x0088 && size == 0 && offset == 0 {
            continue;
        }
        let original_at = usize::try_from(offset.checked_sub(from)?).ok()?;
        let size = usize::try_from(size).ok()?;
        let original_end = original_at.checked_add(size)?;
        let inside = if repack {
            let value = if id == 0x0081 && original_at >= data.len() {
                let start = usize::try_from(offset).ok()?;
                source?.get(start..start.checked_add(size)?)?
            } else {
                data.get(original_at..original_end)?
            };
            let at = note.len();
            note.extend_from_slice(value);
            if !note.len().is_multiple_of(2) {
                note.push(0);
            }
            at
        } else {
            data.get(original_at..original_end)?;
            original_at
        };
        let moved = u32::try_from(to.checked_add(inside as u64)?).ok()?;
        let at = 10 + index * 12;
        note[at..at + 4].copy_from_slice(&order.put32(moved));
    }
    Some(note)
}

/// Typed reads from a block of maker-note bytes. Each returns `None` past
/// the end, which skips the tag as the reference does.
#[derive(Clone, Copy)]
pub(super) struct Block<'a> {
    data: &'a [u8],
    order: ByteOrder,
}

impl<'a> Block<'a> {
    pub fn new(data: &'a [u8], order: ByteOrder) -> Self {
        Self { data, order }
    }

    pub fn len(&self) -> usize {
        self.data.len()
    }

    fn at<const N: usize>(&self, at: usize) -> Option<&'a [u8; N]> {
        self.data.get(at..at.checked_add(N)?)?.try_into().ok()
    }

    pub fn u8(&self, at: usize) -> Option<i64> {
        self.at::<1>(at).map(|[byte]| (*byte).into())
    }

    pub fn i8(&self, at: usize) -> Option<i64> {
        self.at::<1>(at).map(|[byte]| (*byte as i8).into())
    }

    pub fn u16(&self, at: usize) -> Option<i64> {
        self.at::<2>(at).map(|bytes| self.order.u16(bytes).into())
    }

    pub fn i16(&self, at: usize) -> Option<i64> {
        self.at::<2>(at)
            .map(|bytes| (self.order.u16(bytes) as i16).into())
    }

    /// int16u with its bytes in the other order.
    pub fn u16_rev(&self, at: usize) -> Option<i64> {
        self.at::<2>(at)
            .map(|&[a, b]| self.order.u16(&[b, a]).into())
    }

    pub fn u32(&self, at: usize) -> Option<i64> {
        self.at::<4>(at).map(|bytes| self.order.u32(bytes).into())
    }

    pub fn i32(&self, at: usize) -> Option<i64> {
        self.at::<4>(at)
            .map(|bytes| (self.order.u32(bytes) as i32).into())
    }

    pub fn fixed32u(&self, at: usize) -> Option<f64> {
        self.u32(at)
            .map(|value| (value as f64 / 65536.0 * 100_000.0).round() / 100_000.0)
    }

    pub fn f32(&self, at: usize) -> Option<f64> {
        self.at::<4>(at)
            .map(|bytes| f64::from(f32::from_bits(self.order.u32(bytes))))
    }

    pub fn f64(&self, at: usize) -> Option<f64> {
        self.at::<8>(at)
            .map(|bytes| f64::from_bits(self.order.u64(bytes)))
    }

    /// The reference's GetRational32u: rounded to 7 significant digits.
    pub fn rational32u(&self, at: usize) -> Option<f64> {
        let (numerator, denominator) = (self.u16(at)?, self.u16(at + 2)?);
        // shortcut: a zero denominator reads as no value where the reference
        // shows inf or undef; upgrade if a note stores one
        (denominator != 0).then(|| {
            let value = numerator as f64 / denominator as f64;
            crate::number::general(value, 7).parse().unwrap_or(value)
        })
    }

    pub fn rational64s(&self, at: usize) -> Option<Rational> {
        Some(Rational::new(self.i32(at)?, self.i32(at + 4)?))
    }

    /// `count` values of `width` bytes each.
    pub fn values<T>(
        &self,
        at: usize,
        count: usize,
        width: usize,
        read: fn(&Self, usize) -> Option<T>,
    ) -> Option<Vec<T>> {
        (0..count)
            .map(|index| read(self, at + index * width))
            .collect()
    }

    /// A string of `len` bytes, up to its first NUL.
    pub fn text(&self, at: usize, len: usize) -> Option<String> {
        let bytes = self.bytes(at, len)?;
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        Some(String::from_utf8_lossy(&bytes[..end]).into_owned())
    }

    pub fn bytes(&self, at: usize, len: usize) -> Option<&'a [u8]> {
        self.data.get(at..at.checked_add(len)?)
    }

    /// The bytes from `at` to the end, for subdirectories and conditions.
    pub fn rest(&self, at: usize) -> Block<'a> {
        Self::new(self.data.get(at..).unwrap_or_default(), self.order)
    }

    pub fn data(&self) -> &'a [u8] {
        self.data
    }

    /// The same bytes read in a subdirectory's fixed byte order.
    pub fn with_order(&self, order: ByteOrder) -> Block<'a> {
        Self::new(self.data, order)
    }
}

/// One maker-note IFD entry.
pub(super) struct Entry<'a> {
    pub id: u16,
    kind: Kind,
    pub count: usize,
    pub block: Block<'a>,
    /// The value's TIFF block offset, where an IFD inside it starts from.
    position: i64,
    layout: Layout<'a>,
    source: &'a [u8],
    source_at: u64,
}

impl<'a> Entry<'a> {
    /// The entry's TIFF type.
    pub fn kind(&self) -> Kind {
        self.kind
    }

    /// Reads a sub-IFD referenced by an offset instead of by its bytes.
    pub fn pointed_ifd(&self) -> Vec<Entry<'a>> {
        if self.count != 1 || !matches!(self.kind, Kind::Ifd | Kind::Long) {
            return Vec::new();
        }
        let Some(start) = self.block.u32(0).and_then(|offset| {
            usize::try_from(self.layout.base + offset - self.source_at as i64).ok()
        }) else {
            return Vec::new();
        };
        entries(
            self.source,
            self.source_at,
            Layout {
                start,
                entry_based: false,
                ..self.layout
            },
        )
    }

    /// Loads a Samsung preview IFD whose pointer and byte order are independent
    /// of the bytes kept in the MakerNote.
    pub fn external_ifd(&self, shift: i64) -> Vec<Entry<'a>> {
        let Some((at, header)) = self.block.u32(0).and_then(|offset| {
            let at = usize::try_from(self.layout.base + offset + shift).ok()?;
            Some((at, self.layout.block?.get(at, 2)?))
        }) else {
            return Vec::new();
        };
        let Some(order) = layout::guess_order(header, self.layout.order) else {
            return Vec::new();
        };
        let length = 2 + 12 * usize::from(order.u16(header));
        let Some(fields) = self.layout.block.and_then(|block| block.get(at, length)) else {
            return Vec::new();
        };
        entries(
            fields,
            at as u64,
            Layout {
                start: 0,
                order,
                entry_based: false,
                ..self.layout
            },
        )
    }

    /// The IFDs a list of offsets points at, as the reference reads a
    /// SubIFD entry with MaxSubdirs: at most `max`, in order.
    pub fn pointed_ifds(&self, max: usize) -> Vec<Vec<Entry<'a>>> {
        if !matches!(self.kind, Kind::Ifd | Kind::Long) {
            return Vec::new();
        }
        (0..self.count.min(max))
            .filter_map(|index| {
                let offset = self.block.u32(index * 4)?;
                let start =
                    usize::try_from(self.layout.base + offset - self.source_at as i64).ok()?;
                Some(entries(
                    self.source,
                    self.source_at,
                    Layout {
                        start,
                        entry_based: false,
                        ..self.layout
                    },
                ))
            })
            .collect()
    }

    /// Older Olympus notes can omit the two-byte entry count from the field size.
    pub fn embedded_ifd(&self, start: usize, base: Option<i64>) -> Vec<Entry<'a>> {
        let Some(position) = self.position.checked_add(start as i64) else {
            return Vec::new();
        };
        let data = usize::try_from(self.position - self.source_at as i64)
            .ok()
            .and_then(|at| {
                self.source
                    .get(at..at.saturating_add(self.block.len()).saturating_add(2))
            })
            .unwrap_or(self.block.data);
        let Some(order) =
            layout::guess_order(data.get(start..).unwrap_or_default(), self.layout.order)
        else {
            return Vec::new();
        };
        entries(
            data,
            self.position as u64,
            Layout {
                start,
                order,
                base: base.map_or(self.layout.base, |delta| position + delta),
                entry_based: false,
                ..self.layout
            },
        )
    }

    /// The entries of an IFD `start` bytes into this value, in `order` or
    /// the parent's. Offsets keep the parent's base, or count from `base`
    /// bytes after the IFD start.
    pub fn ifd(&self, start: usize, order: Option<ByteOrder>, base: Option<i64>) -> Vec<Entry<'a>> {
        let Ok(at) = u64::try_from(self.position) else {
            return Vec::new();
        };
        let layout = Layout {
            start,
            order: order.unwrap_or(self.layout.order),
            base: base.map_or(self.layout.base, |delta| {
                self.position + start as i64 + delta
            }),
            entry_based: false,
            ..self.layout
        };
        entries(self.block.data, at, layout)
    }

    /// The bytes the reference keeps for a binary tag: an undefined value's
    /// own, or the text of the value it decodes to.
    pub fn binary(&self) -> Vec<u8> {
        match self.kind {
            Kind::Undefined => self.block.data.to_vec(),
            _ => self.value().to_string().into_bytes(),
        }
    }

    /// The value as its TIFF type decodes it; the reference reads
    /// undefined bytes as a string.
    pub fn value(&self) -> Value {
        match self.kind {
            Kind::Undefined => Value::Text(self.text()),
            kind => zero_denominators(kind.decode(self.block.data, self.block.order)),
        }
    }

    pub fn int(&self) -> Option<i64> {
        int(&self.value())
    }

    pub fn rational(&self) -> Option<Rational> {
        match self.value() {
            Value::Rational(value) => Some(value),
            _ => None,
        }
    }

    /// The value as the reference's string: an ASCII value up to its first
    /// NUL; undefined bytes keep theirs for conversions, and [`Tags::add`]
    /// drops them as the reference's JSON output does.
    pub fn text(&self) -> String {
        let bytes = self.block.data;
        if matches!(self.kind, Kind::Ascii) {
            let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
            return String::from_utf8_lossy(&bytes[..end]).into_owned();
        }
        let mut text = String::with_capacity(bytes.len());
        for chunk in bytes.utf8_chunks() {
            text.push_str(chunk.valid());
            text.extend(std::iter::repeat_n('?', chunk.invalid().len()));
        }
        text
    }

    /// The reference's name of the entry's TIFF type.
    pub fn format(&self) -> &'static str {
        self.kind.name()
    }
}

/// The entries of the IFD `layout` locates in `data`, the maker note at
/// TIFF offset `at`.
pub(super) fn entries<'a>(data: &'a [u8], at: u64, layout: Layout<'a>) -> Vec<Entry<'a>> {
    let order = layout.order;
    let ifd = data.get(layout.start..).unwrap_or_default();
    let Some(count) = ifd.get(..2).map(|bytes| usize::from(order.u16(bytes))) else {
        return Vec::new();
    };
    let fields = ifd.get(2..2 + count * 12).unwrap_or_default();
    // where offset 0 lands in `data`
    let origin = layout.base - at as i64;
    fields
        .as_chunks::<12>()
        .0
        .iter()
        .enumerate()
        .filter_map(|(index, raw)| {
            let kind = Kind::from_id(order.u16(&raw[2..]))?;
            let count = usize::try_from(order.u32(&raw[4..])).ok()?;
            let size = count.checked_mul(kind.width())?;
            let field = (layout.start + 2 + 12 * index + 8) as i64;
            let (value, position) = if size <= 4 {
                (&raw[8..8 + size], field + at as i64)
            } else {
                let offset = i64::from(order.u32(&raw[8..]));
                let start = if layout.entry_based {
                    // the reference counts these from the entry itself
                    offset + (layout.start + 2 + 12 * index) as i64
                } else {
                    offset + origin
                };
                let end = start.checked_add(size as i64)?;
                let value = if start >= 0 && end <= data.len() as i64 {
                    &data[start as usize..end as usize]
                } else {
                    let start = usize::try_from(start + at as i64).ok()?;
                    layout.block?.get(start, size)?
                };
                (value, start + at as i64)
            };
            Some(Entry {
                id: order.u16(raw),
                kind,
                count,
                block: Block::new(value, order),
                position,
                layout,
                source: data,
                source_at: at,
            })
        })
        .collect()
}

/// Adds the tags of one vendor group.
pub(super) struct Tags<'a> {
    output: &'a mut Metadata,
    first: usize,
    group: &'static str,
    /// The family 0 group of the tags added: MakerNotes but for CanonVRD.
    family: Group,
    pub make: &'a str,
    pub unknown: bool,
    /// Tags whose value the reference divides by a later member at output.
    late: Vec<(usize, &'static str)>,
}

impl Drop for Tags<'_> {
    /// The reference's `$val / ($$self{Member} || 1)` value conversions,
    /// with the print re-applied to the divided value.
    fn drop(&mut self) {
        for (index, member) in std::mem::take(&mut self.late) {
            // shortcut: the member as this note set it last; a later note of
            // the same file setting it again is not seen
            let divisor = self.output.tags[self.first..]
                .iter()
                .rev()
                .find(|tag| tag.name() == member)
                .and_then(|tag| tag.raw_value().as_f64())
                .filter(|divisor| *divisor != 0.0)
                .unwrap_or(1.0);
            let Some(tag) = self.output.tags.get_mut(index) else {
                continue;
            };
            let raw = tag.raw_value().to_string();
            let Some(value) = tag.raw_value().as_f64() else {
                continue;
            };
            let divided = crate::number::perl(value / divisor);
            if let Some(display) = &tag.display
                && let Some(rest) = display.strip_prefix(&raw)
            {
                tag.display = Some(format!("{divided}{rest}"));
            }
            tag.converted = Some(Value::Float(value / divisor));
        }
    }
}

impl<'a> Tags<'a> {
    /// Divides the tag just added by `member` once the note is read.
    pub fn divide_later(&mut self, member: &'static str) {
        self.late.push((self.output.tags.len() - 1, member));
    }

    pub fn with_group(&mut self, group: &'static str, read: impl FnOnce(&mut Self)) {
        let previous = std::mem::replace(&mut self.group, group);
        read(self);
        self.group = previous;
    }

    pub fn new(
        output: &'a mut Metadata,
        group: &'static str,
        make: &'a str,
        unknown: bool,
    ) -> Self {
        let first = output.tags.len();
        Self {
            output,
            first,
            group,
            family: Group::MakerNotes,
            make,
            unknown,
            late: Vec::new(),
        }
    }

    pub fn add(&mut self, name: &str, raw: impl Into<Value>) -> &mut Tag {
        let mut tag = Tag::new(self.family, name, printable(raw.into()));
        tag.location = Some(self.group.into());
        self.output.tags.push(tag);
        self.output.tags.last_mut().expect("just pushed")
    }

    pub fn has(&self, name: &str) -> bool {
        self.output.tags[self.first..]
            .iter()
            .any(|tag| tag.name() == name)
    }

    pub fn print_im(&mut self, entry: &Entry<'_>) {
        crate::exif::print_im(
            entry.block.data(),
            entry.position.max(0) as u64,
            entry.block.order,
            self.output,
            self.unknown,
        );
    }

    /// A warning the reference gives while reading the note.
    pub fn warn(&mut self, message: &str) {
        self.output.diagnostics.push(crate::Diagnostic {
            location: None,
            offset: 0,
            message: message.into(),
        });
    }

    /// An entry without a known tag, listed only when unknown tags are asked for.
    pub fn unknown(&mut self, entry: &Entry) {
        if self.unknown {
            let name = format!("{}_0x{:04x}", self.group, entry.id);
            self.add(&name, entry.value());
        }
    }
}

impl Tag {
    pub(super) fn set_priority(&mut self, priority: i16) -> &mut Self {
        self.priority = priority;
        self
    }

    pub(super) fn set_value(&mut self, value: impl Into<Value>) -> &mut Self {
        self.converted = Some(printable(value.into()));
        self
    }

    pub(super) fn set_print(&mut self, printed: impl Into<String>) -> &mut Self {
        self.display = Some(clean(&printed.into()));
        self
    }

    pub(super) fn set_lens(&mut self, lenses: KeyTable) -> &mut Self {
        self.lenses = Some(lenses);
        self
    }
}

/// The reference's rationals with a zero denominator, "undef" or "inf",
/// as conversions see them.
fn zero_denominators(value: Value) -> Value {
    match value {
        Value::Rational(rational) if rational.denominator == 0 => Value::Text(
            if rational.numerator == 0 {
                "undef"
            } else {
                "inf"
            }
            .into(),
        ),
        Value::List(items) => Value::List(items.into_iter().map(zero_denominators).collect()),
        value => value,
    }
}

/// Text as the reference's JSON output shows it, without NULs.
fn clean(text: &str) -> String {
    text.replace('\0', "")
}

/// A raw value as the reference keeps it: text without NULs, and rationals
/// as numbers of 10 significant digits.
fn printable(value: Value) -> Value {
    match value {
        Value::Text(text) => Value::Text(clean(&text)),
        Value::Rational(value) if value.denominator == 0 => {
            Value::Text(if value.numerator == 0 { "undef" } else { "inf" }.into())
        }
        Value::Rational(value) => {
            let rounded = crate::number::general(value.as_f64(), 10);
            Value::Float(rounded.parse().unwrap_or_else(|_| value.as_f64()))
        }
        Value::List(items) => Value::List(items.into_iter().map(printable).collect()),
        value => value,
    }
}

/// A lookup result, or the reference's `Unknown (value)`.
pub(super) fn label(found: Option<&str>, value: impl Display) -> String {
    found.map_or_else(|| format!("Unknown ({value})"), str::to_owned)
}

/// [`label`] for tables the reference prints in hex.
pub(super) fn label_hex(found: Option<&str>, value: i64) -> String {
    found.map_or_else(|| format!("Unknown (0x{value:x})"), str::to_owned)
}

/// A float the reference would use as an integer lookup key.
pub(super) fn whole(value: f64) -> Option<i64> {
    (value.fract() == 0.0).then_some(value as i64)
}

/// An IFD entry's integer value.
pub(super) fn int(value: &Value) -> Option<i64> {
    match value {
        Value::Unsigned(value) => i64::try_from(*value).ok(),
        Value::Signed(value) => Some(*value),
        _ => None,
    }
}

/// Names of the set bits, `[n]` for unnamed ones, or `(none)`.
pub(super) fn bits(value: i64, names: &[(u32, &str)]) -> String {
    let set: Vec<String> = (0..32)
        .filter(|bit| value >> bit & 1 != 0)
        .map(|bit| {
            names
                .iter()
                .find(|(known, _)| *known == bit)
                .map_or_else(|| format!("[{bit}]"), |(_, name)| (*name).to_owned())
        })
        .collect();
    if set.is_empty() {
        "(none)".into()
    } else {
        set.join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::detect::Table;
    use super::*;

    /// One int16u[4] entry whose value sits after the IFD, at `from + 18`.
    fn note(from: u32) -> Vec<u8> {
        let order = ByteOrder::Little;
        let mut note = [order.put16(1).as_slice(), &order.put16(1), &order.put16(3)].concat();
        note.extend(order.put32(4));
        note.extend(order.put32(from + 18));
        note.extend([0; 4]);
        note.extend([1, 0, 2, 0, 3, 0, 4, 0]);
        note
    }

    #[test]
    fn relocates_canon_offsets_and_footer() {
        let order = ByteOrder::Little;
        let moved = relocate(&note(100), (100, 136), order, "Canon", "", None, false).unwrap();
        assert_eq!(order.u32(&moved[10..]), 154);
        assert_eq!(&moved[26..], b"II\x2a\0\x88\0\0\0");
        // moving again replaces the footer instead of adding one
        let again = relocate(&moved, (136, 140), order, "Canon", "", None, false).unwrap();
        assert_eq!(again.len(), moved.len());
        assert_eq!(order.u32(&again[10..]), 158);
        assert_eq!(&again[30..], &order.put32(140));
    }

    #[test]
    fn relocation_writes_the_gap_the_model_expects() {
        let order = ByteOrder::Little;
        // the 350D's values start six bytes after its IFD, not four
        let moved = relocate(
            &note(100),
            (100, 136),
            order,
            "Canon",
            "Canon EOS 350D DIGITAL",
            None,
            false,
        )
        .unwrap();
        assert_eq!(order.u32(&moved[10..]), 156);
        assert_eq!(&moved[14..20], &[0; 6]);
        assert_eq!(&moved[20..28], &[1, 0, 2, 0, 3, 0, 4, 0]);
    }

    #[test]
    fn locates_notes_like_the_reference() {
        let camera = |make: &str| Parent {
            make: make.to_owned(),
            model: String::new(),
            block: None,
            tiff_type: "",
            software: String::new(),
            exif_order: ByteOrder::Little,
        };
        let little = ByteOrder::Little;
        let (nikon_camera, fuji_camera, canon_camera) =
            (camera("NIKON"), camera("FUJIFILM"), camera("Canon"));
        // a Nikon note carries a big-endian TIFF header at 10, its IFD at 18
        let mut nikon = b"Nikon\0\x02\x10\0\0MM\0\x2a\0\0\0\x08\0\x01".to_vec();
        nikon.resize(40, 0);
        let note = detect::detect(&nikon, "NIKON CORPORATION", "").unwrap();
        assert_eq!(note.table, Some(Table::NikonMain));
        let layout = note.locate(&nikon, 100, 12, little, &nikon_camera).unwrap();
        assert_eq!((layout.start, layout.base), (18, 110));
        assert!(matches!(layout.order, ByteOrder::Big));
        // FujiFilm points at its IFD with a little-endian offset at 8
        let mut fuji = b"FUJIFILM\x0c\0\0\0\x01\0".to_vec();
        fuji.resize(40, 0);
        let note = detect::detect(&fuji, "FUJIFILM", "").unwrap();
        let layout = note
            .locate(&fuji, 100, 12, ByteOrder::Big, &fuji_camera)
            .unwrap();
        assert_eq!((layout.start, layout.base), (12, 100));
        // a Canon note keeps the EXIF order and offsets
        let note = detect::detect(&note_bytes(), "Canon", "").unwrap();
        let layout = note
            .locate(&note_bytes(), 100, 12, little, &canon_camera)
            .unwrap();
        assert_eq!((layout.start, layout.base), (0, 0));
        assert!(matches!(layout.order, ByteOrder::Little));
        assert!(
            detect::detect(b"\0\0", "Nobody", "")
                .is_some_and(|note| note.table == Some(Table::UnknownMain))
        );
    }

    fn note_bytes() -> Vec<u8> {
        note(100)
    }

    #[test]
    fn locates_an_ifd_after_a_variable_maker_note_header() {
        let parent = Parent {
            make: "PENTAX Corporation".into(),
            model: "PENTAX K10D".into(),
            block: None,
            tiff_type: "",
            software: String::new(),
            exif_order: ByteOrder::Little,
        };
        let mut data = b"AOC\0MM\0\x01\0\x01\0\x03\0\0\0\x01\0\x07\0\0".to_vec();
        let detected = detect::detect(&data, &parent.make, &parent.model).unwrap();
        assert_eq!(detected.table, Some(Table::PentaxMain));
        let layout = detected
            .locate(&data, 100, 30, ByteOrder::Little, &parent)
            .unwrap();
        assert_eq!((layout.start, layout.base), (6, 0));
        assert!(matches!(layout.order, ByteOrder::Big));
        assert_eq!(entries(&data, 100, layout)[0].int(), Some(7));

        data[11] = 14;
        assert!(
            detected
                .locate(&data, 100, 30, ByteOrder::Little, &parent)
                .is_none()
        );

        let mut with_tiff = b"AOC\0II\x2a\0\x08\0\0\0".to_vec();
        with_tiff.extend(note(8));
        let layout = detected
            .locate(&with_tiff, 100, 30, ByteOrder::Big, &parent)
            .unwrap();
        assert_eq!((layout.start, layout.base), (12, 104));
        assert!(matches!(layout.order, ByteOrder::Little));
        assert_eq!(entries(&with_tiff, 100, layout)[0].block.u16(6), Some(4));
    }

    #[test]
    fn refuses_what_cannot_move() {
        let order = ByteOrder::Little;
        assert!(relocate(&note(100), (100, 136), order, "NIKON", "", None, false).is_none());
        // a value before the note would stay where it is
        assert!(relocate(&note(50), (100, 136), order, "Canon", "", None, false).is_none());
    }
}
