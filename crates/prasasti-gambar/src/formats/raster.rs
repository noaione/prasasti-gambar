//! Read-only raster formats and their embedded metadata.

use std::io::{BufRead, BufReader, Cursor, Read, Seek, SeekFrom};

use super::{
    blocks::{self, Family},
    canon_vrd, cr3, crw, dicom, fits, flir, fpf, fpx, imaging_xml, itc, kyocera, lytro, miff, mrc,
    mrw, openexr, photocd, pict, pmp, png, psp, qtif, raf, wpg, x3f, xcf,
};
use crate::{ByteOrder, Diagnostic, Error, Group, Metadata, ReadOptions, Tag, Value, exif};

#[derive(Copy, Clone)]
pub(crate) enum Format {
    Bmp,
    Ico,
    Cur,
    Pcx,
    Bpg,
    Pgf,
    Radiance,
    OpenExr,
    Xcf,
    Dpx,
    Miff,
    Xisf,
    Wpg,
    Psp,
    PhotoCd,
    Pmp,
    Raf,
    Mrw,
    Crw,
    Cr3,
    Kyocera,
    X3f,
    Pict(pict::Header),
    Qtif,
    Fpx,
    Fpf,
    Vrd,
    Dr4,
    Flir,
    Lytro,
    Dicom(dicom::Header),
    Fits,
    Itc,
    Mrc,
    ImagingXml(imaging_xml::Format),
    Pfm,
}

pub(crate) fn detect(input: &mut (impl Read + Seek), head: &[u8]) -> Result<Option<Format>, Error> {
    if let Some(format) = detect_head(head) {
        return Ok(Some(format));
    }
    // PICT files may start after a 512-byte header
    let mut probe = Vec::new();
    input.rewind()?;
    input.take(552).read_to_end(&mut probe)?;
    if mrc::detect(&probe) {
        return Ok(Some(Format::Mrc));
    }
    if let Some(header) = dicom::detect(&probe) {
        return Ok(Some(Format::Dicom(header)));
    }
    if probe.first_chunk().is_some_and(pmp::detect) {
        return Ok(Some(Format::Pmp));
    }
    if let Some(header) = pict::parse(&probe) {
        return Ok(Some(Format::Pict(header)));
    }
    input.seek(SeekFrom::Start(2048))?;
    let mut signature = [0; 7];
    match input.read_exact(&mut signature) {
        Ok(()) if &signature == b"PCD_IPI" => Ok(Some(Format::PhotoCd)),
        Ok(()) => Ok(None),
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn detect_head(head: &[u8]) -> Option<Format> {
    if let Some(format) = imaging_xml::detect(head) {
        return Some(Format::ImagingXml(format));
    }
    if itc::detect(head) {
        return Some(Format::Itc);
    }
    if fits::detect(head) {
        return Some(Format::Fits);
    }
    if head.starts_with(b"PF\n") || head.starts_with(b"Pf\n") {
        return Some(Format::Pfm);
    }
    if head.starts_with(b"FUJIFILMCCD-RAW ") {
        return Some(Format::Raf);
    }
    if mrw::detect(head) {
        return Some(Format::Mrw);
    }
    if crw::detect(head) {
        return Some(Format::Crw);
    }
    if x3f::detect(head) {
        return Some(Format::X3f);
    }
    if kyocera::detect(head) {
        return Some(Format::Kyocera);
    }
    if cr3::detect(head) {
        return Some(Format::Cr3);
    }
    if head.starts_with(b"SDPX") || head.starts_with(b"XPDS") {
        return Some(Format::Dpx);
    }
    if head.starts_with(b"XISF0100") {
        return Some(Format::Xisf);
    }
    if fpx::detect(head) {
        return Some(Format::Fpx);
    }
    if fpf::detect(head) {
        return Some(Format::Fpf);
    }
    if canon_vrd::detect_vrd(head) {
        return Some(Format::Vrd);
    }
    if canon_vrd::detect_dr4(head) {
        return Some(Format::Dr4);
    }
    if flir::detect(head) {
        return Some(Format::Flir);
    }
    if lytro::detect(head) {
        return Some(Format::Lytro);
    }
    if qtif::detect(head) {
        return Some(Format::Qtif);
    }
    if psp::detect(head) {
        return Some(Format::Psp);
    }
    if wpg::detect(head) {
        return Some(Format::Wpg);
    }
    if miff::detect(head) {
        return Some(Format::Miff);
    }
    if xcf::detect(head) {
        return Some(Format::Xcf);
    }
    if openexr::detect(head) {
        return Some(Format::OpenExr);
    }
    if head.starts_with(b"#?RADIANCE\n") || head.starts_with(b"#?RGBE\n") {
        return Some(Format::Radiance);
    }
    match head {
        [b'B', b'M', ..] => Some(Format::Bmp),
        [0, 0, kind @ (1 | 2), 0, 1..=255, 0, ..] => {
            Some(if *kind == 1 { Format::Ico } else { Format::Cur })
        }
        [10, 0..=5, 1, 1 | 2 | 4 | 8, ..] => Some(Format::Pcx),
        [b'B', b'P', b'G', 0xfb, ..] => Some(Format::Bpg),
        [b'P', b'G', b'F', ..] => Some(Format::Pgf),
        _ => None,
    }
}

fn tag(output: &mut Metadata, name: &str, value: impl Into<Value>, display: Option<&str>) {
    let mut tag = Tag::new(Group::File, name, value.into());
    tag.display = display.map(str::to_owned);
    output.tags.push(tag);
}

fn le16(bytes: &[u8], at: usize) -> u32 {
    u16::from_le_bytes(bytes[at..at + 2].try_into().expect("two bytes")).into()
}

fn le32(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().expect("four bytes"))
}

pub(crate) fn read(
    format: Format,
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
    extension: Option<&str>,
) -> Result<Metadata, Error> {
    let mut budget = options.max_metadata_bytes;
    let file_extension = extension;
    let extension = |name: &str| extension.is_some_and(|ext| ext.eq_ignore_ascii_case(name));
    let mut output = match format {
        Format::Bmp => bmp(input, options, &mut budget, extension("dib"))?,
        Format::Ico | Format::Cur => icon(
            input,
            &mut budget,
            matches!(format, Format::Cur) || extension("cur"),
        )?,
        Format::Pcx => pcx(input, &mut budget)?,
        Format::Bpg => bpg(input, options, &mut budget)?,
        Format::Pgf => pgf(input, options, &mut budget)?,
        Format::Radiance => radiance(input, budget)?,
        Format::OpenExr => openexr::read(input, options)?,
        Format::Xcf => xcf::read(input, options)?,
        Format::Dpx => dpx(input, options, &mut budget)?,
        Format::Miff => miff::read(input, options)?,
        Format::Xisf => xisf(input, options, &mut budget)?,
        Format::Wpg => wpg::read(input, options)?,
        Format::Psp => psp::read(input, options)?,
        Format::PhotoCd => photocd::read(input, options)?,
        Format::Pmp => pmp::read(input, options)?,
        Format::Raf => raf::read(input, options)?,
        Format::Mrw => mrw::read(input, options)?,
        Format::Crw => crw::read(input, options)?,
        Format::Cr3 => cr3::read(input, options)?,
        Format::Kyocera => kyocera::read(input, options)?,
        Format::X3f => x3f::read(input, options)?,
        Format::Pict(header) => pict::read(input, header, options)?,
        Format::Qtif => qtif::read(input, options)?,
        Format::Fpx => fpx::read(input, options, file_extension)?,
        Format::Fpf => fpf::read(input, &mut budget)?,
        Format::Vrd => canon_vrd::read_vrd(input, options, &mut budget)?,
        Format::Dr4 => canon_vrd::read_dr4(input, options, &mut budget)?,
        Format::Flir => flir::read(input, options, &mut budget, extension("seq"))?,
        Format::Lytro => lytro::read(input, &mut budget)?,
        Format::Dicom(header) => dicom::read(input, header, options)?,
        Format::Fits => fits::read(input, options)?,
        Format::Itc => itc::read(input, options)?,
        Format::Mrc => mrc::read(input, options)?,
        Format::ImagingXml(format) => imaging_xml::read(format, input, options)?,
        Format::Pfm => pfm(input, budget)?,
    };
    exif::composites(&mut output);
    Ok(output)
}

fn bmp(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
    budget: &mut u64,
    dib: bool,
) -> Result<Metadata, Error> {
    let size_word = blocks::bytes(input, 14..18, budget)?;
    let size = usize::try_from(le32(&size_word, 0)).expect("u32 fits usize");
    if !matches!(size, 12 | 16 | 40..=999_999) {
        return Err(Error::InvalidContainer("invalid BMP header size"));
    }
    let info = blocks::bytes(input, 18..14 + size as u64, budget)?;
    let mut header = size_word;
    header.extend(info);
    let kind = if dib { "DIB" } else { "BMP" };
    let mut output = blocks::file(kind, kind, "image/bmp");
    let version = match size {
        12 => Some("OS/2 V1"),
        40 => Some("Windows V3"),
        64 => Some("OS/2 V2"),
        68 => Some("AVI BMP structure?"),
        108 => Some("Windows V4"),
        124 => Some("Windows V5"),
        _ => None,
    };
    tag(&mut output, "BMPVersion", size as u32, version);
    if matches!(size, 12 | 16 | 64) {
        for (index, name) in ["ImageWidth", "ImageHeight", "Planes", "BitDepth"]
            .into_iter()
            .enumerate()
        {
            tag(&mut output, name, le16(&header, 4 + index * 2), None);
        }
        return Ok(output);
    }
    let width = le32(&header, 4);
    let height = (le32(&header, 8) as i32).unsigned_abs();
    tag(&mut output, "ImageWidth", width, None);
    tag(&mut output, "ImageHeight", height, None);
    tag(&mut output, "Planes", le16(&header, 12), None);
    tag(&mut output, "BitDepth", le16(&header, 14), None);
    let compression = le32(&header, 16);
    let image_length = le32(&header, 20);
    if compression > 256 {
        let codec = String::from_utf8_lossy(&header[16..20])
            .trim_end_matches([' ', '\0'])
            .to_owned();
        tag(&mut output, "Compression", codec, None);
    } else {
        let name = ["None", "8-Bit RLE", "4-Bit RLE", "Bitfields", "JPEG", "PNG"]
            .get(compression as usize)
            .copied();
        tag(&mut output, "Compression", compression, name);
    }
    for (name, at, zero) in [
        ("ImageLength", 20, None),
        ("PixelsPerMeterX", 24, None),
        ("PixelsPerMeterY", 28, None),
        ("NumColors", 32, Some("Use BitDepth")),
        ("NumImportantColors", 36, Some("All")),
    ] {
        let value = le32(&header, at);
        tag(
            &mut output,
            name,
            value,
            if value == 0 { zero } else { None },
        );
    }
    if size != 68 {
        for (name, at) in [
            ("RedMask", 40),
            ("GreenMask", 44),
            ("BlueMask", 48),
            ("AlphaMask", 52),
        ] {
            if size >= at + 4 {
                let value = le32(&header, at);
                tag(&mut output, name, value, Some(&format!("0x{value:08x}")));
            }
        }
    }
    if size != 68 && size >= 60 {
        let space = &header[56..60];
        let (value, display): (Value, _) = if space.contains(&0) {
            let value = le32(&header, 56);
            let display = ["Calibrated RGB", "Device RGB", "Device CMYK"]
                .get(value as usize)
                .copied();
            (value.into(), display)
        } else {
            let code = space
                .iter()
                .rev()
                .copied()
                .map(char::from)
                .collect::<String>();
            let display = match code.as_str() {
                "LINK" => Some("Linked Color Profile"),
                "MBED" => Some("Embedded Color Profile"),
                "sRGB" => Some("sRGB"),
                "Win " => Some("Windows Color Space"),
                _ => None,
            };
            (code.into(), display)
        };
        let calibrated = value == Value::Unsigned(0);
        tag(&mut output, "ColorSpace", value, display);
        if calibrated && size >= 108 {
            for (name, at) in [
                ("RedEndpoint", 60),
                ("GreenEndpoint", 72),
                ("BlueEndpoint", 84),
            ] {
                let values =
                    [at, at + 4, at + 8].map(|at| f64::from(le32(&header, at)) / 1073741824.0);
                let display = values.map(|value| format!("{value:.6}")).join(" ");
                tag(
                    &mut output,
                    name,
                    values
                        .map(|value| Value::Float(value).to_string())
                        .join(" "),
                    Some(&display),
                );
            }
            for (name, at) in [("GammaRed", 96), ("GammaGreen", 100), ("GammaBlue", 104)] {
                tag(
                    &mut output,
                    name,
                    Value::Float(f64::from(le32(&header, at)) / 65536.0),
                    None,
                );
            }
        }
        if size >= 112 {
            let intent = le32(&header, 108);
            let display = match intent {
                1 => Some("Graphic (LCS_GM_BUSINESS)"),
                2 => Some("Proof (LCS_GM_GRAPHICS)"),
                4 => Some("Picture (LCS_GM_IMAGES)"),
                8 => Some("Absolute Colorimetric (LCS_GM_ABS_COLORIMETRIC)"),
                _ => None,
            };
            tag(&mut output, "RenderingIntent", intent, display);
        }
        let linked = space == b"KNIL";
        if size >= 120 && (linked || space == b"DEBM") {
            let offset = le32(&header, 112);
            let length = le32(&header, 116);
            tag(&mut output, "ProfileDataOffset", offset, None);
            tag(&mut output, "ProfileSize", length, None);
            if size == 124 && offset != 0 {
                let start = 14 + u64::from(offset);
                match blocks::bytes(input, start..start + u64::from(length), budget) {
                    Ok(profile) if linked => {
                        let name = profile.into_iter().map(char::from).collect::<String>();
                        tag(
                            &mut output,
                            "LinkedProfileName",
                            name.trim_end_matches('\0'),
                            None,
                        );
                    }
                    Ok(profile) => Family::Icc.extract(&profile, start, &mut output, options),
                    Err(Error::Io(error)) if error.kind() == std::io::ErrorKind::UnexpectedEof => {
                        output.diagnostics.push(Diagnostic {
                            location: None,
                            offset: start,
                            message: "[minor] Error loading profile data".into(),
                        });
                    }
                    Err(error) => return Err(error),
                }
            }
        }
    }
    if image_length != 0 && matches!(compression, 4 | 5) {
        let start = 14 + size as u64;
        let preview = blocks::bytes(input, start..start + u64::from(image_length), budget)?;
        let name = if compression == 4 {
            "EmbeddedJPG"
        } else {
            "EmbeddedPNG"
        };
        tag(&mut output, name, Value::Bytes(preview), None);
    }
    Ok(output)
}

fn icon(input: &mut (impl Read + Seek), budget: &mut u64, cursor: bool) -> Result<Metadata, Error> {
    let (kind, mime) = if cursor {
        ("CUR", "image/x-cursor")
    } else {
        ("ICO", "image/x-icon")
    };
    let mut output = blocks::file(kind, kind, mime);
    let count = le16(&blocks::bytes(input, 4..6, budget)?, 0);
    tag(&mut output, "ImageCount", count, None);
    let len = input.seek(SeekFrom::End(0))?;
    for offset in (0..u64::from(count)).map(|index| 6 + index * 16) {
        if offset + 16 > len {
            output.diagnostics.push(Diagnostic {
                location: None,
                offset,
                message: "Truncated file".into(),
            });
            break;
        }
        let entry = blocks::bytes(input, offset..offset + 16, budget)?;
        for (name, index) in [("ImageWidth", 0), ("ImageHeight", 1)] {
            let value = entry[index];
            tag(
                &mut output,
                name,
                if value == 0 { 256 } else { u32::from(value) },
                None,
            );
        }
        tag(&mut output, "NumColors", u32::from(entry[2]), None);
        tag(
            &mut output,
            if cursor { "HotspotX" } else { "ColorPlanes" },
            le16(&entry, 4),
            None,
        );
        tag(
            &mut output,
            if cursor { "HotspotY" } else { "BitsPerPixel" },
            le16(&entry, 6),
            None,
        );
        tag(&mut output, "ImageLength", le32(&entry, 8), None);
    }
    Ok(output)
}

fn pcx(input: &mut (impl Read + Seek), budget: &mut u64) -> Result<Metadata, Error> {
    let header = blocks::bytes(input, 0..80, budget)?;
    if header[68] > 2 {
        return Err(Error::InvalidContainer("invalid PCX color mode"));
    }
    let mut output = blocks::file("PCX", "PCX", "image/pcx");
    let software = match header[1] {
        0 => Some("PC Paintbrush 2.5"),
        2 => Some("PC Paintbrush 2.8 (with palette)"),
        3 => Some("PC Paintbrush 2.8 (without palette)"),
        4 => Some("PC Paintbrush for Windows"),
        5 => Some("PC Paintbrush 3.0+"),
        _ => None,
    };
    let x = le16(&header, 4);
    let y = le16(&header, 6);
    for (name, value, display) in [
        ("Manufacturer", u32::from(header[0]), Some("ZSoft")),
        ("Software", u32::from(header[1]), software),
        ("Encoding", u32::from(header[2]), Some("RLE")),
        ("BitsPerPixel", u32::from(header[3]), None),
        ("LeftMargin", x, None),
        ("TopMargin", y, None),
    ] {
        tag(&mut output, name, value, display);
    }
    for (name, value) in [
        ("ImageWidth", i64::from(le16(&header, 8)) - i64::from(x) + 1),
        (
            "ImageHeight",
            i64::from(le16(&header, 10)) - i64::from(y) + 1,
        ),
    ] {
        let value = u64::try_from(value).map_or(Value::Signed(value), Value::Unsigned);
        tag(&mut output, name, value, None);
    }
    for (name, value) in [
        ("XResolution", u32::from(header[12])),
        ("YResolution", u32::from(header[14])),
        ("ColorPlanes", u32::from(header[65])),
        ("BytesPerLine", le16(&header, 66)),
    ] {
        tag(&mut output, name, value, None);
    }
    let mode = usize::from(header[68]);
    tag(
        &mut output,
        "ColorMode",
        mode as u32,
        Some(["n/a", "Color Palette", "Grayscale"][mode]),
    );
    for (name, at) in [("ScreenWidth", 70), ("ScreenHeight", 72)] {
        let value = le16(&header, at);
        if value != 0 {
            tag(&mut output, name, value, None);
        }
    }
    Ok(output)
}

fn warn(output: &mut Metadata, offset: u64, message: impl Into<String>) {
    output.diagnostics.push(Diagnostic {
        location: None,
        offset,
        message: message.into(),
    });
}

fn ue7(bytes: &mut &[u8]) -> Option<u32> {
    let mut value = 0u32;
    for index in 0..5 {
        let (&byte, rest) = bytes.split_first()?;
        *bytes = rest;
        if index == 0 && byte == 0x80 {
            return None;
        }
        value = value.checked_mul(128)? | u32::from(byte & 127);
        if byte < 0x80 {
            return Some(value);
        }
    }
    None
}

fn bpg(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
    budget: &mut u64,
) -> Result<Metadata, Error> {
    let header = blocks::bytes(input, 0..21, budget)?;
    let mut output = blocks::file("BPG", "BPG", "image/bpg");
    let pixel = (header[4] >> 5) as usize;
    let chroma = [
        "Grayscale",
        "4:2:0 (chroma at 0.5, 0.5)",
        "4:2:2 (chroma at 0.5, 0)",
        "4:4:4",
        "4:2:0 (chroma at 0, 0.5)",
        "4:2:2 (chroma at 0, 0)",
    ];
    tag(
        &mut output,
        "PixelFormat",
        pixel as u32,
        chroma.get(pixel).copied(),
    );
    let bits = u16::from_be_bytes([header[4], header[5]]);
    let alpha = bits & 0x1004;
    let alpha_description = match alpha {
        0 => "No Alpha Plane",
        0x1000 => "Alpha Exists (color not premultiplied)",
        0x1004 => "Alpha Exists (color premultiplied)",
        _ => "Alpha Exists (W color component)",
    };
    tag(
        &mut output,
        "Alpha",
        u32::from(alpha),
        Some(alpha_description),
    );
    tag(&mut output, "BitDepth", u32::from(header[4] & 15) + 8, None);
    let color = (header[5] >> 4) as usize;
    let colors = [
        "YCbCr (BT 601)",
        "RGB",
        "YCgCo",
        "YCbCr (BT 709)",
        "YCbCr (BT 2020)",
        "BT 2020 Constant Luminance",
    ];
    tag(
        &mut output,
        "ColorSpace",
        color as u32,
        colors.get(color).copied(),
    );
    let flags = header[5] & 0x0b;
    let description = [
        (1, "Animation"),
        (2, "Limited Range"),
        (8, "Extension Present"),
    ]
    .into_iter()
    .filter_map(|(bit, label)| (flags & bit != 0).then_some(label))
    .collect::<Vec<_>>()
    .join(", ");
    tag(
        &mut output,
        "Flags",
        u32::from(flags),
        Some(if flags == 0 { "(none)" } else { &description }),
    );
    let mut fields = &header[6..];
    for name in ["ImageWidth", "ImageHeight", "ImageLength"] {
        let value =
            ue7(&mut fields).ok_or(Error::InvalidContainer("invalid BPG header integer"))?;
        tag(&mut output, name, value, None);
    }
    if flags & 8 == 0 {
        return Ok(output);
    }
    let Some(length) = ue7(&mut fields) else {
        warn(
            &mut output,
            (header.len() - fields.len()) as u64,
            "Corrupted BPG extension length",
        );
        return Ok(output);
    };
    let start = (header.len() - fields.len()) as u64;
    if length > 10_000_000 {
        warn(&mut output, start, "BPG extension is too large");
        return Ok(output);
    }
    let end = start + u64::from(length);
    if end > input.seek(SeekFrom::End(0))? {
        warn(&mut output, start, "Truncated BPG extension");
        return Ok(output);
    }
    let records = blocks::bytes(input, start..end, budget)?;
    let mut fields = records.as_slice();
    while let Some((&kind, rest)) = fields.split_first() {
        fields = rest;
        let Some(size) = ue7(&mut fields) else {
            warn(&mut output, start, "Corrupted BPG extension");
            break;
        };
        let at = end - fields.len() as u64;
        let Some((mut data, rest)) = fields.split_at_checked(size as usize) else {
            warn(&mut output, at, "Invalid BPG extension size");
            break;
        };
        fields = rest;
        match kind {
            1 => {
                let mut at = at;
                if matches!(data.get(1..3), Some(b"II" | b"MM")) {
                    warn(
                        &mut output,
                        at,
                        "[minor] Ignored extra byte at start of EXIF extension",
                    );
                    data = &data[1..];
                    at += 1;
                }
                Family::Exif.extract(data, at, &mut output, options);
            }
            2 => Family::Icc.extract(data, at, &mut output, options),
            3 => Family::Xmp.extract(data, at, &mut output, options),
            4 => tag(
                &mut output,
                "ThumbnailBPG",
                Value::Bytes(data.to_vec()),
                None,
            ),
            5 if options.unknown_tags => tag(
                &mut output,
                "AnimationControl",
                Value::Bytes(data.to_vec()),
                None,
            ),
            5 => {}
            _ => warn(
                &mut output,
                at,
                format!("[minor] Unrecognized BPG extension {kind} ({size} bytes)"),
            ),
        }
    }
    Ok(output)
}

fn pgf(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
    budget: &mut u64,
) -> Result<Metadata, Error> {
    let header = blocks::bytes(input, 0..24, budget)?;
    let mut output = blocks::file("PGF", "PGF", "image/pgf");
    let version = header[3];
    if version != 0x36 {
        warn(
            &mut output,
            3,
            format!("Unsupported PGF version 0x{version:02x}"),
        );
        return Ok(output);
    }
    tag(
        &mut output,
        "PGFVersion",
        u32::from(version),
        Some(&format!("0x{version:02x}")),
    );
    tag(&mut output, "ImageWidth", le32(&header, 8), None);
    tag(&mut output, "ImageHeight", le32(&header, 12), None);
    for (name, value) in [
        "PyramidLevels",
        "Quality",
        "BitsPerPixel",
        "ColorComponents",
    ]
    .into_iter()
    .zip(&header[16..20])
    {
        tag(&mut output, name, u32::from(*value), None);
    }
    let color = header[20];
    let mode = match color {
        0 => Some("Bitmap"),
        1 => Some("Grayscale"),
        2 => Some("Indexed"),
        3 => Some("RGB"),
        4 => Some("CMYK"),
        7 => Some("Multichannel"),
        8 => Some("Duotone"),
        9 => Some("Lab"),
        _ => None,
    };
    tag(&mut output, "ColorMode", u32::from(color), mode);
    tag(
        &mut output,
        "BackgroundColor",
        header[21..24]
            .iter()
            .map(u8::to_string)
            .collect::<Vec<_>>()
            .join(" "),
        None,
    );
    let table = if color == 2 { 1024 } else { 0 };
    let size = u64::from(le32(&header, 4)).saturating_sub(16 + table);
    let start = 24 + table;
    if (8..0x1000000).contains(&size) && start + size <= input.seek(SeekFrom::End(0))? {
        let image = blocks::bytes(input, start..start + size, budget)?;
        if png::detect(&image) {
            let mut bounded = options.clone();
            bounded.max_metadata_bytes = *budget;
            let mut metadata = png::read(&mut Cursor::new(image), &bounded)?;
            output.tags.extend(
                metadata
                    .tags
                    .drain(3..)
                    .filter(|tag| tag.group != Group::Composite),
            );
            output
                .diagnostics
                .extend(metadata.diagnostics.into_iter().map(|mut diagnostic| {
                    diagnostic.offset += start;
                    diagnostic.message = diagnostic.message.replace("after PNG ", "after PGF ");
                    diagnostic
                }));
        }
    }
    Ok(output)
}

fn radiance(input: &mut (impl Read + Seek), budget: u64) -> Result<Metadata, Error> {
    fn axis(text: &str) -> Option<(&str, u64, &str)> {
        let text = text.trim_start();
        let axis = text.get(..2)?;
        if !matches!(axis, "-X" | "+X" | "-Y" | "+Y") {
            return None;
        }
        let text = text[2..].trim_start();
        let number = text.bytes().take_while(u8::is_ascii_digit).count();
        Some((axis, text[..number].parse().ok()?, &text[number..]))
    }

    input.rewind()?;
    let mut reader = BufReader::new(input.take(budget.saturating_add(1)));
    let mut line = Vec::new();
    reader.read_until(b'\n', &mut line)?;
    let mut output = blocks::file("HDR", "HDR", "image/vnd.radiance");
    let mut consumed = line.len() as u64;
    loop {
        line.clear();
        consumed += reader.read_until(b'\n', &mut line)? as u64;
        if consumed > budget {
            return Err(Error::LimitExceeded("metadata bytes"));
        }
        let text = String::from_utf8_lossy(&line);
        let text = text.trim_end_matches('\n');
        if text.is_empty() || text.len() >= 4096 {
            break;
        }
        let (name, value) = if let Some(comment) = text.strip_prefix('#') {
            ("Comment".to_owned(), comment.trim_start())
        } else if let Some((key, value)) = text.rsplit_once('=') {
            let key = key.trim_end().to_ascii_lowercase();
            let name = match key.as_str() {
                "software" => "Software",
                "view" => "View",
                "format" => "Format",
                "exposure" => "Exposure",
                "gamma" => "Gamma",
                "colorcorr" => "ColorCorrection",
                "pixaspect" => "PixelAspectRatio",
                "primaries" => "ColorPrimaries",
                _ => {
                    let mut clean = key
                        .chars()
                        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
                    let Some(first) = clean.next() else { continue };
                    let mut name = first.to_ascii_uppercase().to_string();
                    name.extend(clean);
                    if name.len() > 1 {
                        output.tags.push(Tag::new(
                            Group::Radiance,
                            name,
                            value.trim_start().into(),
                        ));
                    }
                    continue;
                }
            };
            (name.to_owned(), value.trim_start())
        } else {
            ("Command".to_owned(), text)
        };
        if !value.is_empty() {
            output
                .tags
                .push(Tag::new(Group::Radiance, name, value.into()));
        }
    }
    line.clear();
    consumed += reader.read_until(b'\n', &mut line)? as u64;
    if consumed > budget {
        return Err(Error::LimitExceeded("metadata bytes"));
    }
    if let Ok(text) = std::str::from_utf8(&line)
        && let Some((first, height, rest)) = axis(text)
        && let Some((second, width, _)) = axis(rest)
    {
        let orientation = format!("{first} {second}");
        let mut angle = Tag::new(Group::Radiance, "Orientation", orientation.clone().into());
        angle.display = match orientation.as_str() {
            "-Y +X" => Some("Horizontal (normal)"),
            "-Y -X" => Some("Mirror horizontal"),
            "+Y -X" => Some("Rotate 180"),
            "+Y +X" => Some("Mirror vertical"),
            "+X -Y" => Some("Mirror horizontal and rotate 270 CW"),
            "+X +Y" => Some("Rotate 90 CW"),
            "-X +Y" => Some("Mirror horizontal and rotate 90 CW"),
            "-X -Y" => Some("Rotate 270 CW"),
            _ => None,
        }
        .map(str::to_owned);
        output.tags.push(angle);
        tag(&mut output, "ImageHeight", Value::Unsigned(height), None);
        tag(&mut output, "ImageWidth", Value::Unsigned(width), None);
    }
    Ok(output)
}

fn dpx(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
    budget: &mut u64,
) -> Result<Metadata, Error> {
    let header = blocks::bytes(input, 0..2080, budget)?;
    let (order, marker, label) = if header.starts_with(b"SDPX") {
        (ByteOrder::Big, "SDPX", "Big-endian")
    } else {
        (ByteOrder::Little, "XPDS", "Little-endian")
    };
    let mut output = blocks::file("DPX", "DPX", "image/x-dpx");
    let uint = |index| order.u32(&header[index..]);
    let short = |index| u32::from(order.u16(&header[index..]));
    let text = |index, length| {
        let bytes: &[u8] = &header[index..index + length];
        let end = bytes
            .iter()
            .position(|&byte| byte == 0)
            .unwrap_or(bytes.len());
        String::from_utf8_lossy(&bytes[..end]).into_owned()
    };
    let header_len = u64::from(uint(24)) + u64::from(uint(28));
    if header_len != 2048 {
        warn(
            &mut output,
            24,
            format!("Unexpected DPX header length ({header_len})"),
        );
    }
    tag(&mut output, "ByteOrder", marker, Some(label));
    tag(&mut output, "HeaderVersion", text(8, 8), None);
    tag(&mut output, "DPXFileSize", uint(16), None);
    let ditto = uint(20);
    tag(
        &mut output,
        "DittoKey",
        ditto,
        ["Same", "New"].get(ditto as usize).copied(),
    );
    for (name, index, length) in [
        ("ImageFileName", 36, 100),
        ("CreateDate", 136, 24),
        ("Creator", 160, 100),
        ("Project", 260, 200),
        ("Copyright", 460, 200),
    ] {
        let mut value = text(index, length);
        if name == "CreateDate" && value.as_bytes().get(10) == Some(&b':') {
            value.replace_range(10..11, " ");
        }
        tag(&mut output, name, value, None);
    }
    let key = uint(660);
    tag(
        &mut output,
        "EncryptionKey",
        key,
        Some(&format!("{key:08x}")),
    );
    let orientation = short(768);
    let orientation_labels = [
        "Horizontal (normal)",
        "Mirror vertical",
        "Mirror horizontal",
        "Rotate 180",
        "Mirror horizontal and rotate 270 CW",
        "Rotate 90 CW",
        "Rotate 270 CW",
        "Mirror horizontal and rotate 90 CW",
    ];
    tag(
        &mut output,
        "Orientation",
        orientation,
        orientation_labels.get(orientation as usize).copied(),
    );
    tag(&mut output, "ImageElements", short(770), None);
    tag(&mut output, "ImageWidth", uint(772), None);
    tag(&mut output, "ImageHeight", uint(776), None);
    let sign = uint(780);
    tag(
        &mut output,
        "DataSign",
        sign,
        ["Unsigned", "Signed"].get(sign as usize).copied(),
    );
    let components = header[800];
    let description = match components {
        0 => Some("User-defined single component"),
        1 => Some("Red (R)"),
        2 => Some("Green (G)"),
        3 => Some("Blue (B)"),
        4 => Some("Alpha (matte)"),
        6 => Some("Luminance (Y)"),
        7 => Some("Chrominance (Cb, Cr, subsampled by two)"),
        8 => Some("Depth (Z)"),
        9 => Some("Composite video"),
        50 => Some("R, G, B"),
        51 => Some("R, G, B, Alpha"),
        52 => Some("Alpha, B, G, R"),
        100 => Some("Cb, Y, Cr, Y (4:2:2)"),
        101 => Some("Cb, Y, A, Cr, Y, A (4:2:2:4)"),
        102 => Some("Cb, Y, Cr (4:4:4)"),
        103 => Some("Cb, Y, Cr, A (4:4:4:4)"),
        _ => None,
    };
    let custom = (150..=156)
        .contains(&components)
        .then(|| format!("User-defined {} component element", components - 148));
    tag(
        &mut output,
        "ComponentsConfiguration",
        u32::from(components),
        description.or(custom.as_deref()),
    );
    let transfer = [
        "User-defined",
        "Printing density",
        "Linear",
        "Logarithmic",
        "Unspecified video",
        "SMPTE 274M",
        "ITU-R 709-4",
        "ITU-R 601-5 system B or G (625)",
        "ITU-R 601-5 system M (525)",
        "Composite video (NTSC)",
        "Composite video (PAL)",
        "Z (depth) - linear",
        "Z (depth) - homogeneous",
        "SMPTE ADX",
        "ITU-R 2020 NCL",
        "ITU-R 2020 CL",
        "IEC 61966-2-4 xvYCC",
        "ITU-R 2100 NCL/PQ",
        "ITU-R 2100 ICtCp/PQ",
        "ITU-R 2100 NCL/HLG",
        "ITU-R 2100 ICtCp/HLG",
        "RP 431-2:2011 Gama 2.6",
        "IEC 61966-2-1 sRGB",
    ];
    let color = [
        "User-defined",
        "Printing density",
        "",
        "",
        "Unspecified video",
        "SMPTE 274M",
        "ITU-R 709-4",
        "ITU-R 601-5 system B or G (625)",
        "ITU-R 601-5 system M (525)",
        "Composite video (NTSC)",
        "Composite video (PAL)",
        "",
        "",
        "SMPTE ADX",
        "ITU-R 2020",
        "P3D65",
        "P3DCI",
        "P3D60",
        "ACES",
    ];
    for (name, number, labels) in [
        ("TransferCharacteristic", header[801], transfer.as_slice()),
        ("ColorimetricSpecification", header[802], color.as_slice()),
    ] {
        let label = labels
            .get(usize::from(number))
            .copied()
            .filter(|label| !label.is_empty());
        tag(&mut output, name, u32::from(number), label);
    }
    tag(&mut output, "BitDepth", u32::from(header[803]), None);
    tag(&mut output, "ImageDescription", text(820, 32), None);
    for index in 1..8 {
        let at = 820 + 72 * index;
        if header[at..at + 32].iter().any(|&byte| byte != 255) {
            tag(
                &mut output,
                &format!("Image{}Description", index + 1),
                text(at, 32),
                None,
            );
        }
    }
    for (name, index, length) in [
        ("SourceFileName", 1432, 100),
        ("SourceCreateDate", 1532, 24),
        ("InputDeviceName", 1556, 32),
        ("InputDeviceSerialNumber", 1588, 32),
    ] {
        tag(&mut output, name, text(index, length), None);
    }
    let (x, y) = (uint(1628), uint(1632));
    if x != u32::MAX && y != u32::MAX {
        let label = match (x, y) {
            (0, 0) => "undef".into(),
            (_, 0) => "inf".into(),
            (x, y) => {
                let (mut a, mut b) = (x, y);
                while b != 0 {
                    (a, b) = (b, a % b);
                }
                format!("{}:{}", x / a, y / a)
            }
        };
        tag(&mut output, "AspectRatio", format!("{x} {y}"), Some(&label));
    }
    let float = |index| f64::from(f32::from_bits(uint(index)));
    tag(
        &mut output,
        "OriginalFrameRate",
        Value::Float(float(1724)),
        None,
    );
    if float(1728).is_finite() {
        tag(&mut output, "ShutterAngle", Value::Float(float(1728)), None);
    }
    tag(&mut output, "FrameID", text(1732, 32), None);
    tag(&mut output, "SlateInformation", text(1764, 100), None);
    tag(&mut output, "TimeCode", uint(1920), None);
    if float(1940).is_finite() {
        tag(&mut output, "FrameRate", Value::Float(float(1940)), None);
    }
    if options.unknown_tags {
        tag(&mut output, "Reserved5", text(1972, 76), None);
    }
    tag(&mut output, "UserID", text(2048, 32), None);
    Ok(output)
}

fn xisf(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
    budget: &mut u64,
) -> Result<Metadata, Error> {
    let header = blocks::bytes(input, 0..16, budget)?;
    let length = u64::from(le32(&header, 8));
    let end = input.seek(SeekFrom::End(0))?;
    let mut output = blocks::file("XISF", "XISF", "image/x-xisf");
    if 16 + length > end {
        warn(&mut output, 16, "Error reading XISF header");
        return Ok(output);
    }
    let xml = blocks::bytes(input, 16..16 + length, budget)?;
    let warnings = crate::xmp::extract_xisf(&xml, &mut output, options.extract_xisf_structures);
    for message in warnings {
        warn(&mut output, 16, message);
    }
    let geometry = output
        .get(&crate::TagSelector::qualified(Group::Xml, "ImageGeometry"))
        .and_then(|tag| {
            let Value::Text(value) = tag.value() else {
                return None;
            };
            let mut dimensions = value.split(':').map(str::parse::<u32>);
            Some([
                dimensions.next()?.ok()?,
                dimensions.next()?.ok()?,
                dimensions.next()?.ok()?,
            ])
        });
    if let Some(dimensions) = geometry {
        for (name, value) in ["ImageWidth", "ImageHeight", "NumPlanes"]
            .into_iter()
            .zip(dimensions)
        {
            tag(&mut output, name, value, None);
        }
    }
    output
        .tags
        .insert(3, Tag::new(Group::Xml, "XML", Value::Bytes(xml)));
    Ok(output)
}

fn pfm(input: &mut impl Read, budget: u64) -> Result<Metadata, Error> {
    use std::sync::LazyLock;

    static HEADER: LazyLock<regex::bytes::Regex> = LazyLock::new(|| {
        regex::bytes::Regex::new(r"\A(P[Ff])\n([0-9]+) ([0-9]+)\n([-+0-9.]+)\n")
            .expect("PFM header")
    });
    let mut bytes = Vec::new();
    input.take(budget.min(256)).read_to_end(&mut bytes)?;
    let fields = HEADER.captures(&bytes).ok_or({
        if budget < 256 && bytes.len() as u64 == budget {
            Error::LimitExceeded("metadata bytes")
        } else {
            Error::InvalidContainer("invalid PFM header")
        }
    })?;
    let mut output = blocks::file("PFM", "PFM", "image/x-pfm");
    let color = if &fields[1] == b"PF" {
        ("PF", "RGB")
    } else {
        ("Pf", "Monochrome")
    };
    tag(&mut output, "ColorSpace", color.0, Some(color.1));
    for (field, name) in [(2, "ImageWidth"), (3, "ImageHeight")] {
        let value = std::str::from_utf8(&fields[field])
            .expect("ASCII digits")
            .parse::<u32>()
            .map_err(|_| Error::InvalidContainer("invalid PFM dimensions"))?;
        tag(&mut output, name, value, None);
    }
    let scale = std::str::from_utf8(&fields[4]).expect("ASCII scale");
    let endian = if scale.parse::<f64>().is_ok_and(|value| value > 0.0) {
        "Big-endian"
    } else {
        "Little-endian"
    };
    tag(&mut output, "ByteOrder", scale, Some(endian));
    Ok(output)
}
