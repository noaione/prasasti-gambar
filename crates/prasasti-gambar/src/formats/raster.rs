//! Read-only BMP, Windows icon/cursor and PCX headers.

use std::io::{Read, Seek, SeekFrom};

use super::blocks::{self, Family};
use crate::{Diagnostic, Error, Group, Metadata, ReadOptions, Tag, Value, exif};

#[derive(Copy, Clone)]
pub(crate) enum Format {
    Bmp,
    Ico,
    Cur,
    Pcx,
}

pub(crate) fn detect(head: &[u8]) -> Option<Format> {
    match head {
        [b'B', b'M', ..] => Some(Format::Bmp),
        [0, 0, kind @ (1 | 2), 0, 1..=255, 0, ..] => {
            Some(if *kind == 1 { Format::Ico } else { Format::Cur })
        }
        [10, 0..=5, 1, 1 | 2 | 4 | 8, ..] => Some(Format::Pcx),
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
    let extension = |name: &str| extension.is_some_and(|ext| ext.eq_ignore_ascii_case(name));
    let mut output = match format {
        Format::Bmp => bmp(input, options, &mut budget, extension("dib"))?,
        Format::Ico | Format::Cur => icon(
            input,
            &mut budget,
            matches!(format, Format::Cur) || extension("cur"),
        )?,
        Format::Pcx => pcx(input, &mut budget)?,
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
