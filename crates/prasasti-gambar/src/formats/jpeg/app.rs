//! The uncommon APP segments the reference reads from a JPEG: AVI1, Ocad,
//! the APP2 URN and the previews split over APP2 or APP3 to APP5, JPS,
//! Scalado, NITF, EPPIM, SPIFF, the PhotoStudio comment, AROT, JPEG-HDR,
//! Ducky, Adobe_CM, Adobe and GraphicConverter.

use crate::{ByteOrder, Diagnostic, Group, Metadata, ReadOptions, Tag, Value};

/// Data that spans segments: a preview image and the Scalado and JPEG-HDR
/// directories.
#[derive(Default)]
pub(super) struct State {
    preview: Option<Vec<u8>>,
    scalado: Option<Vec<u8>>,
    hdr: Option<Vec<u8>>,
    /// Scalado sizes whose last value was zero: the reference keeps that
    /// undefined value as the tag's primary one, which hides it from
    /// composites while the earlier value is still listed.
    undefined: Vec<&'static str>,
}

impl State {
    /// Drops a composite the reference cannot build from an undefined size.
    pub(super) fn composites(&self, output: &mut Metadata) {
        let hidden = self.undefined.iter().any(|name| {
            output
                .get(&crate::TagSelector::named(*name))
                .is_some_and(|tag| tag.group == Group::Scalado)
        });
        if hidden {
            output
                .tags
                .retain(|tag| !(tag.group == Group::Composite && tag.name() == "PreviewImageSize"));
        }
    }
}

fn push(output: &mut Metadata, group: Group, name: &str, value: Value, display: Option<String>) {
    let mut tag = Tag::new(group, name, value);
    tag.display = display;
    output.tags.push(tag);
}

fn warn(output: &mut Metadata, offset: u64, message: &str) {
    output.diagnostics.push(Diagnostic {
        offset,
        message: message.into(),
    });
}

fn u16_be(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(data.get(at..at + 2)?.try_into().ok()?))
}

fn u32_be(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

fn utf16_be(data: &[u8]) -> String {
    let units: Vec<u16> = data
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_be_bytes(*pair))
        .collect();
    String::from_utf16_lossy(&units)
}

/// A lookup print: the label, or the reference's `Unknown (value)`.
fn label(labels: &[(u32, &str)], value: u32) -> String {
    labels
        .iter()
        .find_map(|(key, name)| (*key == value).then(|| (*name).to_owned()))
        .unwrap_or_else(|| format!("Unknown ({value})"))
}

/// A BITMASK print: the named bits, others as `[bit]`, or the zero label.
fn bits(labels: &[(u32, &str)], zero: &str, value: u32) -> String {
    if value == 0 {
        return zero.to_owned();
    }
    (0..32)
        .filter(|bit| value & (1 << bit) != 0)
        .map(|bit| {
            labels
                .iter()
                .find_map(|(key, name)| (*key == bit).then(|| (*name).to_owned()))
                .unwrap_or_else(|| format!("[{bit}]"))
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// A one-byte field with a lookup print, when the data reaches it.
fn byte_lookup(
    output: &mut Metadata,
    group: Group,
    data: &[u8],
    at: usize,
    name: &str,
    labels: &[(u32, &str)],
) {
    if let Some(&byte) = data.get(at) {
        let display = label(labels, byte.into());
        push(
            output,
            group,
            name,
            Value::Unsigned(byte.into()),
            Some(display),
        );
    }
}

fn number(output: &mut Metadata, group: Group, name: &str, value: Option<u32>) {
    if let Some(value) = value {
        push(output, group, name, Value::Unsigned(value.into()), None);
    }
}

/// APP0: AVI1 and Ocad.
pub(super) fn app0(data: &[u8], output: &mut Metadata) {
    if let Some(rest) = data.strip_prefix(b"AVI1") {
        byte_lookup(
            output,
            Group::Avi1,
            rest,
            0,
            "InterleavedField",
            &[(0, "Not Interleaved"), (1, "Odd"), (2, "Even")],
        );
    } else if data.starts_with(b"Ocad") {
        // `$tag:value` pairs, the value up to a NUL or the next '$'
        let text = String::from_utf8_lossy(data);
        let mut rest = text.as_ref();
        while let Some(at) = rest.find('$') {
            rest = &rest[at + 1..];
            let name_end = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(rest.len());
            let (tag, after) = rest.split_at(name_end);
            let Some(after) = after.strip_prefix(':').filter(|_| !tag.is_empty()) else {
                continue;
            };
            let end = after.find(['\0', '$']).unwrap_or(after.len());
            if end == 0 {
                continue;
            }
            let name = if tag == "Rev" {
                "OcadRevision".to_owned()
            } else {
                format!("Ocad_{tag}")
            };
            let value = after[..end].trim();
            push(output, Group::Ocad, &name, Value::Text(value.into()), None);
            rest = &after[end..];
        }
    }
}

/// APP2 data that is not ICC, FPXR or MPF: a preview image, which may go on
/// in the following APP2 segments, or a URN.
pub(super) fn app2(data: &[u8], state: &mut State, output: &mut Metadata) {
    let start = [&b""[..], b"QVGA\0", b"BGTH"].iter().find_map(|prefix| {
        let rest = data.strip_prefix(*prefix)?;
        (rest.len() >= 4
            && rest[..3] == [0xff, 0xd8, 0xff]
            && matches!(rest[3], 0xdb | 0xe0 | 0xe1))
        .then_some(prefix.len())
    });
    if let Some(start) = start {
        state.preview = Some(data[start..].to_vec());
    } else if data.starts_with(b"urn:") {
        let text = crate::exif::fix_utf8(data);
        push(
            output,
            Group::App2,
            "UniformResourceName",
            Value::Text(text),
            None,
        );
    } else if let Some(preview) = &mut state.preview {
        preview.extend_from_slice(data);
    }
}

/// Ends a preview image once no segment of its marker (or the one it
/// continues in) follows.
pub(super) fn preview(state: &mut State, output: &mut Metadata) {
    if let Some(image) = state.preview.take() {
        push(
            output,
            Group::File,
            "PreviewImage",
            Value::Bytes(image),
            None,
        );
    }
}

/// APP3: JPS, or a preview image that goes on in APP4 and APP5.
pub(super) fn app3(data: &[u8], state: &mut State, output: &mut Metadata) -> bool {
    let mut jps = false;
    if data.starts_with(b"_JPSJPS_") {
        jps = true;
        self::jps(data, output);
    } else if data.starts_with(b"\xff\xd8\xff\xdb") {
        state.preview = Some(data.to_vec());
    }
    jps
}

fn jps(data: &[u8], output: &mut Metadata) {
    let group = Group::Jps;
    let header = u16_be(data, 0x08).unwrap_or(4);
    let media = data.get(0x0d).copied();
    if media == Some(1)
        && let Some(&separation) = data.get(0x0a)
    {
        number(output, group, "JPSSeparation", Some(separation.into()));
    }
    if let Some(&flags) = data.get(0x0b) {
        let display = bits(
            &[
                (0, "Half height"),
                (1, "Half width"),
                (2, "Left field first"),
            ],
            "(none)",
            flags.into(),
        );
        push(
            output,
            group,
            "JPSFlags",
            Value::Unsigned(flags.into()),
            Some(display),
        );
    }
    match media {
        Some(0) => byte_lookup(
            output,
            group,
            data,
            0x0c,
            "JPSLayout",
            &[(0, "Both Eyes"), (1, "Left Eye"), (2, "Right Eye")],
        ),
        Some(1) => byte_lookup(
            output,
            group,
            data,
            0x0c,
            "JPSLayout",
            &[
                (1, "Interleaved"),
                (2, "Side By Side"),
                (3, "Over Under"),
                (4, "Anaglyph"),
            ],
        ),
        _ => {}
    }
    byte_lookup(
        output,
        group,
        data,
        0x0d,
        "JPSType",
        &[(0, "Mono"), (1, "Stereo")],
    );
    // the comment starts after the header block
    let at = 0x10 + usize::from(header).saturating_sub(4);
    if let Some(comment) = data.get(at..).filter(|rest| !rest.is_empty()) {
        let end = comment
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(comment.len());
        let text = crate::exif::fix_utf8(&comment[..end]);
        push(output, group, "JPSComment", Value::Text(text), None);
    }
}

/// APP4 data that is not FPXR: Scalado, or a preview continued from APP3.
pub(super) fn app4(
    data: &[u8],
    state: &mut State,
    offset: u64,
    output: &mut Metadata,
    options: &ReadOptions,
) {
    if data.starts_with(b"SCALADO\0") && data.len() >= 16 {
        let (count, index) = (u16_be(data, 8).unwrap_or(0), u16_be(data, 10).unwrap_or(0));
        let length = u32_be(data, 12).unwrap_or(0);
        let scalado = state.scalado.get_or_insert_with(Vec::new);
        scalado.extend_from_slice(&data[16..]);
        if u32::from(index) + 1 == u32::from(count) {
            let scalado = state.scalado.take().unwrap_or_default();
            if usize::try_from(length).ok() != Some(scalado.len()) {
                warn(
                    output,
                    offset,
                    "[minor] Possibly corrupted APP4 SCALADO data",
                );
            }
            self::scalado(&scalado, &mut state.undefined, output, options);
        }
    } else if let Some(preview) = &mut state.preview {
        preview.extend_from_slice(data);
    }
}

fn scalado(
    data: &[u8],
    undefined: &mut Vec<&'static str>,
    output: &mut Metadata,
    options: &ReadOptions,
) {
    let mut end = data.len();
    let mut pos = 0;
    while pos + 12 <= end {
        let tag = &data[pos..pos + 4];
        let version = u32_be(data, pos + 4).unwrap_or(0);
        let value = i32::from_be_bytes(data[pos + 8..pos + 12].try_into().expect("4 bytes"));
        let named = match tag {
            b"SPMO" => Some(("DataLength", true)),
            b"WDTH" => Some(("PreviewImageWidth", false)),
            b"HGHT" => Some(("PreviewImageHeight", false)),
            b"QUAL" => Some(("PreviewQuality", false)),
            _ => None,
        };
        match named {
            Some((name, true)) if options.unknown_tags => {
                push(
                    output,
                    Group::Scalado,
                    name,
                    Value::Signed(value.into()),
                    None,
                );
            }
            Some((_, true)) => {}
            // the reference drops a zero size or quality
            Some((name, false)) if value != 0 => {
                undefined.retain(|item| *item != name);
                let value = Value::Unsigned(value.unsigned_abs().into());
                push(output, Group::Scalado, name, value, None);
            }
            Some((name, false)) => {
                if !undefined.contains(&name) {
                    undefined.push(name);
                }
            }
            None if options.unknown_tags => {
                let name: String = tag
                    .iter()
                    .filter(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
                    .map(|byte| char::from(*byte))
                    .collect();
                // a garbage tag ends the directory
                if name.is_empty() {
                    break;
                }
                let name = format!("Scalado_{name}");
                push(
                    output,
                    Group::Scalado,
                    &name,
                    Value::Signed(value.into()),
                    None,
                );
            }
            None => {}
        }
        if tag == b"SPMO" {
            let value = value as u32 as usize;
            end = if version < 5 {
                end.saturating_sub(value)
            } else {
                value.saturating_add(12).min(data.len())
            };
        }
        pos += 12;
    }
}

/// APP5: the end of a preview that began in APP3.
pub(super) fn app5(data: &[u8], state: &mut State, output: &mut Metadata) {
    if let Some(preview) = &mut state.preview {
        preview.extend_from_slice(data);
    }
    self::preview(state, output);
}

/// APP6: NITF, and the PrintIM TIFF of Toshiba's EPPIM.
pub(super) fn app6(data: &[u8], offset: u64, output: &mut Metadata, options: &ReadOptions) {
    if let Some(rest) = data.strip_prefix(b"EPPIM\0") {
        eppim(rest, offset + 6, output, options);
    } else if let Some(rest) = data.strip_prefix(b"NITF\0") {
        nitf(rest, output);
    }
}

fn eppim(tiff: &[u8], offset: u64, output: &mut Metadata, options: &ReadOptions) {
    let order = match tiff.get(..2) {
        Some(b"II") => ByteOrder::Little,
        Some(b"MM") => ByteOrder::Big,
        _ => return,
    };
    let Some(ifd) = tiff.get(4..8).map(|bytes| order.u32(bytes) as usize) else {
        return;
    };
    let Some(count) = tiff.get(ifd..ifd + 2).map(|bytes| order.u16(bytes)) else {
        return;
    };
    for index in 0..usize::from(count) {
        let at = ifd + 2 + index * 12;
        let Some(entry) = tiff.get(at..at + 12) else {
            return;
        };
        if order.u16(&entry[..2]) != 0xc4a5 {
            continue;
        }
        let size = order.u32(&entry[4..8]) as usize;
        let data = if size <= 4 {
            entry.get(8..8 + size)
        } else {
            let start = order.u32(&entry[8..12]) as usize;
            tiff.get(start..start.saturating_add(size))
        };
        if let Some(data) = data {
            crate::exif::print_im(data, offset, order, output, options);
        }
    }
}

fn nitf(data: &[u8], output: &mut Metadata) {
    let group = Group::Nitf;
    if let Some(version) = data.get(..2) {
        let text = format!("{}.{:02}", version[0], version[1]);
        push(output, group, "NITFVersion", Value::Text(text), None);
    }
    if let Some(&format) = data.get(2) {
        let letter = char::from(format).to_string();
        let display = if letter == "B" {
            "IMode B".to_owned()
        } else {
            format!("Unknown ({letter})")
        };
        push(
            output,
            group,
            "ImageFormat",
            Value::Text(letter),
            Some(display),
        );
    }
    number(
        output,
        group,
        "BlocksPerRow",
        u16_be(data, 3).map(u32::from),
    );
    number(
        output,
        group,
        "BlocksPerColumn",
        u16_be(data, 5).map(u32::from),
    );
    byte_lookup(output, group, data, 7, "ImageColor", &[(0, "Monochrome")]);
    number(output, group, "BitDepth", data.get(8).map(|&b| b.into()));
    byte_lookup(
        output,
        group,
        data,
        9,
        "ImageClass",
        &[(0, "General Purpose"), (4, "Tactical Imagery")],
    );
    byte_lookup(
        output,
        group,
        data,
        10,
        "JPEGProcess",
        &[
            (1, "Baseline sequential DCT, Huffman coding, 8-bit samples"),
            (4, "Extended sequential DCT, Huffman coding, 12-bit samples"),
        ],
    );
    number(output, group, "Quality", data.get(11).map(|&b| b.into()));
    byte_lookup(output, group, data, 12, "StreamColor", &[(0, "Monochrome")]);
    number(
        output,
        group,
        "StreamBitDepth",
        data.get(13).map(|&b| b.into()),
    );
    if let Some(flags) = u32_be(data, 14) {
        let display = format!("0x{flags:x}");
        push(
            output,
            group,
            "Flags",
            Value::Unsigned(flags.into()),
            Some(display),
        );
    }
}

/// APP8: SPIFF, which the reference reads only at its sample's 32 bytes.
pub(super) fn app8(data: &[u8], output: &mut Metadata) {
    let group = Group::Spiff;
    let Some(data) = data.strip_prefix(b"SPIFF\0").filter(|_| data.len() == 32) else {
        return;
    };
    // the print conversion joins the two numbers with a dot
    let text = format!("{} {}", data[0], data[1]);
    let display = text.replace(' ', ".");
    push(
        output,
        group,
        "SPIFFVersion",
        Value::Text(text),
        Some(display),
    );
    byte_lookup(
        output,
        group,
        data,
        2,
        "ProfileID",
        &[
            (0, "Not Specified"),
            (1, "Continuous-tone Base"),
            (2, "Continuous-tone Progressive"),
            (3, "Bi-level Facsimile"),
            (4, "Continuous-tone Facsimile"),
        ],
    );
    number(output, group, "ColorComponents", Some(data[3].into()));
    number(output, group, "ImageHeight", u32_be(data, 6));
    number(output, group, "ImageWidth", u32_be(data, 10));
    byte_lookup(
        output,
        group,
        data,
        14,
        "ColorSpace",
        &[
            (0, "Bi-level"),
            (1, "YCbCr, ITU-R BT 709, video"),
            (2, "No color space specified"),
            (3, "YCbCr, ITU-R BT 601-1, RGB"),
            (4, "YCbCr, ITU-R BT 601-1, video"),
            (8, "Gray-scale"),
            (9, "PhotoYCC"),
            (10, "RGB"),
            (11, "CMY"),
            (12, "CMYK"),
            (13, "YCCK"),
            (14, "CIELab"),
        ],
    );
    number(output, group, "BitsPerSample", Some(data[15].into()));
    byte_lookup(
        output,
        group,
        data,
        16,
        "Compression",
        &[
            (0, "Uncompressed, interleaved, 8 bits per sample"),
            (1, "Modified Huffman"),
            (2, "Modified READ"),
            (3, "Modified Modified READ"),
            (4, "JBIG"),
            (5, "JPEG"),
        ],
    );
    byte_lookup(
        output,
        group,
        data,
        17,
        "ResolutionUnit",
        &[(0, "None"), (1, "inches"), (2, "cm")],
    );
    number(output, group, "YResolution", u32_be(data, 18));
    number(output, group, "XResolution", u32_be(data, 22));
}

/// APP10: the PhotoStudio Unicode comment and Apple's HDR gain curve.
pub(super) fn app10(data: &[u8], output: &mut Metadata) {
    if let Some(text) = data.strip_prefix(b"UNICODE\0") {
        push(
            output,
            Group::File,
            "Comment",
            Value::Text(utf16_be(text)),
            None,
        );
    } else if data.starts_with(b"AROT\0\0") && data.len() >= 10 {
        let size = u32_be(data, 6).expect("checked length");
        push(
            output,
            Group::Arot,
            "HDRGainCurveSize",
            Value::Unsigned(size.into()),
            None,
        );
        // little-endian, the reverse of the segment's order
        let values = data[10..]
            .as_chunks::<4>()
            .0
            .iter()
            .take(size as usize)
            .map(|item| u32::from_le_bytes(*item).to_string())
            .collect::<Vec<_>>();
        if !values.is_empty() {
            let curve = Value::Bytes(values.join(" ").into_bytes());
            push(output, Group::Arot, "HDRGainCurve", curve, None);
        }
    }
}

/// APP11: JPEG-HDR, whose metadata and ratio image may span segments.
pub(super) fn app11(
    data: &[u8],
    continues: bool,
    state: &mut State,
    offset: u64,
    output: &mut Metadata,
) {
    if !data.starts_with(b"HDR_RI ") {
        return;
    }
    match &mut state.hdr {
        Some(combined) => match find(data, b"~\0") {
            Some(at) => combined.extend_from_slice(&data[at + 2..]),
            None => warn(
                output,
                offset,
                "Invalid format for JPEG-HDR extended segment",
            ),
        },
        None => state.hdr = Some(data.to_vec()),
    }
    if continues {
        return;
    }
    let data = state.hdr.take().unwrap_or_default();
    let Some(at) = find(&data, b"~\0") else {
        warn(output, offset, "Unrecognized JPEG-HDR format");
        return;
    };
    let meta = String::from_utf8_lossy(data.get(7..at).unwrap_or_default());
    let group = Group::JpegHdr;
    for pair in meta.split([',', ' ', '\t', '\n', '\r']) {
        let Some((tag, value)) = pair.split_once('=') else {
            continue;
        };
        let tag = tag
            .rsplit(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .next()
            .unwrap_or(tag);
        if tag.is_empty() {
            continue;
        }
        let name = match tag {
            "ver" => "JPEG-HDRVersion".to_owned(),
            "alp" => "Alpha".to_owned(),
            "bet" => "Beta".to_owned(),
            "cor" => "CorrectionMethod".to_owned(),
            _ => {
                let mut chars = tag.chars();
                chars
                    .next()
                    .map(|first| first.to_ascii_uppercase().to_string() + chars.as_str())
                    .unwrap_or_default()
            }
        };
        push(output, group, &name, Value::Text(value.into()), None);
    }
    push(
        output,
        group,
        "RatioImage",
        Value::Bytes(data[at + 2..].to_vec()),
        None,
    );
}

fn find(data: &[u8], needle: &[u8]) -> Option<usize> {
    data.windows(needle.len())
        .position(|window| window == needle)
}

/// APP12: Photoshop's "Save for Web" Ducky blocks.
pub(super) fn app12(data: &[u8], offset: u64, output: &mut Metadata) {
    let Some(data) = data.strip_prefix(b"Ducky") else {
        return;
    };
    let mut pos = 0;
    while pos + 4 <= data.len() {
        let tag = u16_be(data, pos).expect("checked length");
        let length = usize::from(u16_be(data, pos + 2).expect("checked length"));
        pos += 4;
        let Some(value) = data.get(pos..pos + length) else {
            warn(output, offset, "Invalid Ducky block length");
            break;
        };
        match tag {
            1 if length >= 4 => {
                let quality = u32_be(value, 0).expect("checked length");
                let mut item = Tag::new(Group::Ducky, "Quality", Value::Unsigned(quality.into()));
                item.display = Some(format!("{quality}%"));
                item.priority = 0;
                output.tags.push(item);
            }
            2 | 3 => {
                let name = if tag == 2 { "Comment" } else { "Copyright" };
                let text = utf16_be(value.get(4..).unwrap_or_default());
                let mut item = Tag::new(Group::Ducky, name, Value::Text(text));
                item.priority = 0;
                output.tags.push(item);
            }
            _ => {}
        }
        pos += length;
    }
}

/// APP13 data that is not Photoshop: Adobe_CM.
pub(super) fn app13(data: &[u8], output: &mut Metadata) {
    if let Some(rest) = data.strip_prefix(b"Adobe_CM") {
        number(
            output,
            Group::AdobeCm,
            "AdobeCMType",
            u16_be(rest, 0).map(u32::from),
        );
    }
}

/// APP14: Adobe's DCT encoding information.
pub(super) fn app14(data: &[u8], output: &mut Metadata) {
    let Some(data) = data.strip_prefix(b"Adobe") else {
        return;
    };
    let group = Group::Adobe;
    number(
        output,
        group,
        "DCTEncodeVersion",
        u16_be(data, 0).map(u32::from),
    );
    if let Some(flags) = u16_be(data, 2) {
        let display = bits(
            &[(15, "Encoded with Blend=1 downsampling")],
            "(none)",
            flags.into(),
        );
        push(
            output,
            group,
            "APP14Flags0",
            Value::Unsigned(flags.into()),
            Some(display),
        );
    }
    if let Some(flags) = u16_be(data, 4) {
        let display = bits(&[], "(none)", flags.into());
        push(
            output,
            group,
            "APP14Flags1",
            Value::Unsigned(flags.into()),
            Some(display),
        );
    }
    byte_lookup(
        output,
        group,
        data,
        6,
        "ColorTransform",
        &[(0, "Unknown (RGB or CMYK)"), (1, "YCbCr"), (2, "YCCK")],
    );
}

/// APP15: GraphicConverter's quality, in a four-byte segment.
pub(super) fn app15(data: &[u8], output: &mut Metadata) {
    let Some(rest) = data.strip_prefix(b"Q").filter(|_| data.len() == 4) else {
        return;
    };
    let digits: String = rest
        .iter()
        .skip_while(|byte| byte.is_ascii_whitespace())
        .take_while(|byte| byte.is_ascii_digit())
        .map(|byte| char::from(*byte))
        .collect();
    if let Ok(quality) = digits.parse::<u64>() {
        push(
            output,
            Group::GraphConv,
            "Quality",
            Value::Unsigned(quality),
            None,
        );
    }
}
