//! ICC profiles (ICC.1), independent of the carrier.

mod catalog;
mod structured;

use crate::{Error, Group, Metadata, Tag, TagSelector, Value};

use self::catalog::{CLASSES, MANUFACTURERS, TAGS, TECHNOLOGY};
pub(crate) use self::structured::{MATRIX, PRIMARIES, TRANSFER};

/// Whether the selector names the ICC profile block, the only ICC tag the
/// reference writes.
pub(crate) fn writes(selector: &crate::TagSelector) -> bool {
    selector
        .group
        .is_none_or(|group| group == Group::IccProfile)
        && selector.name.eq_ignore_ascii_case("ICC_Profile")
}

/// Checks a profile the way the reference does before embedding it.
pub(crate) fn validate(data: &[u8]) -> Result<(), &'static str> {
    if data.len() < 24 {
        return Err("invalid ICC profile");
    }
    let space = |code: &[u8]| {
        matches!(
            code,
            b"XYZ "
                | b"Lab "
                | b"Luv "
                | b"YCbr"
                | b"Yxy "
                | b"RGB "
                | b"GRAY"
                | b"HSV "
                | b"HLS "
                | b"CMYK"
                | b"CMY "
                | b"\0\0\0\0"
        ) || matches!(code, [b'2'..=b'9' | b'A'..=b'F', b'C', b'L', b'R'])
            || code.starts_with(b"nc")
    };
    if !CLASSES.iter().any(|(class, _)| class == &data[12..16]) {
        return Err("invalid ICC profile (bad profile class)");
    }
    // the reference reports the last failing check
    if !space(&data[20..24]) {
        return Err("invalid ICC profile (bad connection space)");
    }
    if !space(&data[16..20]) {
        return Err("invalid ICC profile (bad color space)");
    }
    Ok(())
}

pub(crate) type Replacement<'a> = Option<Option<&'a [u8]>>;

pub(crate) fn apply<'a>(
    mut present: bool,
    edits: impl IntoIterator<Item = (&'a TagSelector, Option<&'a Value>)>,
) -> Result<(Replacement<'a>, Vec<bool>), Error> {
    let mut replacement = None;
    let mut outcomes = Vec::new();
    for (tag, value) in edits {
        let invalid = |reason| Error::InvalidValue {
            tag: tag.clone(),
            reason,
        };
        match value {
            Some(Value::Bytes(bytes)) => {
                validate(bytes).map_err(invalid)?;
                replacement = Some(Some(bytes.as_slice()));
                present = true;
                outcomes.push(true);
            }
            Some(_) => return Err(invalid("an ICC profile is binary data")),
            None => {
                replacement = Some(None);
                outcomes.push(present);
                present = false;
            }
        }
    }
    Ok((replacement, outcomes))
}

pub(crate) const DELETED_WARNING: &str = "ICC_Profile deleted. Image colors may be affected";

fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(data.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

/// Rounds like the reference's fixed-point readers, to five decimals.
fn round(value: f64) -> f64 {
    // adding zero turns a rounded -0 into 0
    (value * 1e5 + if value > 0.0 { 0.5 } else { -0.5 }).trunc() / 1e5 + 0.0
}

fn fixed_signed(data: &[u8], at: usize) -> Option<f64> {
    Some(round(f64::from(u32_at(data, at)? as i32) / 65536.0))
}

fn fixed_unsigned(data: &[u8], at: usize) -> Option<f64> {
    Some(round(f64::from(u32_at(data, at)?) / 65536.0))
}

fn fixed_list(data: &[u8], at: usize, count: usize, signed: bool) -> Option<Value> {
    let items = (0..count)
        .map(|index| {
            let at = at + index * 4;
            if signed {
                fixed_signed(data, at)
            } else {
                fixed_unsigned(data, at)
            }
            .map(Value::Float)
        })
        .collect::<Option<Vec<_>>>()?;
    Some(Value::List(items))
}

fn text(bytes: &[u8]) -> String {
    let end = bytes
        .iter()
        .rposition(|byte| *byte != 0)
        .map_or(0, |i| i + 1);
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

/// A fixed-size header string, which the reference ends at the first NUL.
fn fixed(bytes: &[u8]) -> String {
    let end = bytes
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

fn lookup(table: &[([u8; 4], &str)], key: &[u8]) -> Option<String> {
    table
        .iter()
        .find(|(sig, _)| sig == key)
        .map(|(_, name)| (*name).to_owned())
}

struct Out<'a> {
    output: &'a mut Metadata,
    group: Group,
}

impl Out<'_> {
    fn push(&mut self, name: impl Into<String>, raw: Value, display: Option<String>) {
        let mut tag = Tag::new(self.group, name, raw);
        tag.display = display;
        self.output.tags.push(tag);
    }

    fn choice(&mut self, name: &str, value: u32, choices: &[(u32, &str)]) {
        let display = choices.iter().find(|(id, _)| *id == value).map_or_else(
            || format!("Unknown ({value})"),
            |(_, text)| (*text).to_owned(),
        );
        self.push(name, Value::Unsigned(value.into()), Some(display));
    }
}

/// A four-character code shown through `table`, or as itself when unknown.
fn signature(out: &mut Out<'_>, name: &str, bytes: &[u8], table: &[([u8; 4], &str)]) {
    let raw = fixed(bytes);
    // the reference's lookup prints an unlisted signature as unknown
    let display = table.iter().find(|(sig, _)| fixed(sig) == raw).map_or_else(
        || format!("Unknown ({raw})"),
        |(_, name)| (*name).to_owned(),
    );
    out.push(name, Value::Text(raw), Some(display));
}

const ILLUMINANTS: &[(u32, &str)] = &[
    (1, "D50"),
    (2, "D65"),
    (3, "D93"),
    (4, "F2"),
    (5, "D55"),
    (6, "A"),
    (7, "Equi-Power (E)"),
    (8, "F8"),
];

fn header(output: &mut Metadata, data: &[u8]) -> Option<()> {
    let mut out = Out {
        output,
        group: Group::IccHeader,
    };
    signature(&mut out, "ProfileCMMType", data.get(4..8)?, MANUFACTURERS);
    let version = u16_at(data, 8)? as i16;
    out.push(
        "ProfileVersion",
        Value::Signed(version.into()),
        Some(format!(
            "{}.{}.{}",
            version >> 8,
            (version & 0xf0) >> 4,
            version & 0x0f
        )),
    );
    signature(&mut out, "ProfileClass", data.get(12..16)?, CLASSES);
    out.push(
        "ColorSpaceData",
        Value::Text(fixed(data.get(16..20)?)),
        None,
    );
    out.push(
        "ProfileConnectionSpace",
        Value::Text(fixed(data.get(20..24)?)),
        None,
    );
    let date: Vec<u16> = (0..6)
        .map(|index| u16_at(data, 24 + index * 2))
        .collect::<Option<_>>()?;
    out.push(
        "ProfileDateTime",
        Value::Text(format!(
            "{:04}:{:02}:{:02} {:02}:{:02}:{:02}",
            date[0], date[1], date[2], date[3], date[4], date[5]
        )),
        None,
    );
    out.push(
        "ProfileFileSignature",
        Value::Text(fixed(data.get(36..40)?)),
        None,
    );
    signature(
        &mut out,
        "PrimaryPlatform",
        data.get(40..44)?,
        &[
            (*b"APPL", "Apple Computer Inc."),
            (*b"MSFT", "Microsoft Corporation"),
            (*b"SGI ", "Silicon Graphics Inc."),
            (*b"SUNW", "Sun Microsystems Inc."),
            (*b"TGNT", "Taligent Inc."),
        ],
    );
    let flags = u32_at(data, 44)?;
    out.push(
        "CMMFlags",
        Value::Unsigned(flags.into()),
        Some(format!(
            "{}{}",
            if flags & 1 != 0 {
                "Embedded, "
            } else {
                "Not Embedded, "
            },
            if flags & 2 != 0 {
                "Not Independent"
            } else {
                "Independent"
            }
        )),
    );
    signature(
        &mut out,
        "DeviceManufacturer",
        data.get(48..52)?,
        MANUFACTURERS,
    );
    out.push("DeviceModel", Value::Text(fixed(data.get(52..56)?)), None);
    let attributes = [u32_at(data, 56)?, u32_at(data, 60)?];
    let low = attributes[1];
    out.push(
        "DeviceAttributes",
        Value::List(attributes.map(|item| Value::Unsigned(item.into())).into()),
        Some(format!(
            "{}{}{}{}",
            if low & 1 != 0 {
                "Transparency, "
            } else {
                "Reflective, "
            },
            if low & 2 != 0 { "Matte, " } else { "Glossy, " },
            if low & 4 != 0 {
                "Negative, "
            } else {
                "Positive, "
            },
            if low & 8 != 0 { "B&W" } else { "Color" }
        )),
    );
    out.choice(
        "RenderingIntent",
        u32_at(data, 64)?,
        &[
            (0, "Perceptual"),
            (1, "Media-Relative Colorimetric"),
            (2, "Saturation"),
            (3, "ICC-Absolute Colorimetric"),
        ],
    );
    out.push(
        "ConnectionSpaceIlluminant",
        fixed_list(data, 68, 3, true)?,
        None,
    );
    signature(&mut out, "ProfileCreator", data.get(80..84)?, MANUFACTURERS);
    let id = data.get(84..100)?;
    let display = if id.iter().all(|byte| *byte == 0) {
        "0".to_owned()
    } else {
        id.iter().map(|byte| format!("{byte:02x}")).collect()
    };
    out.push(
        "ProfileID",
        Value::List(
            id.iter()
                .map(|byte| Value::Unsigned((*byte).into()))
                .collect(),
        ),
        Some(display),
    );
    Some(())
}

/// Decodes the typed element formats the reference formats as values.
fn element(data: &[u8]) -> Option<Value> {
    let kind = data.get(..4)?;
    if data.len() < 8 {
        return None;
    }
    let body = &data[8..];
    let count = |width: usize| body.len() / width;
    let numbers = |width: usize, read: &dyn Fn(usize) -> Option<Value>| {
        let items: Vec<_> = (0..count(width))
            .map(|index| read(8 + index * width))
            .collect::<Option<_>>()?;
        Some(if items.len() == 1 {
            items.into_iter().next().expect("one item")
        } else {
            Value::List(items)
        })
    };
    match kind {
        b"clro" => {
            let total = usize::try_from(u32_at(data, 8)?).ok()?;
            let items = data.get(12..12 + total)?;
            Some(Value::Text(
                items
                    .iter()
                    .map(|byte| (*byte as i8).to_string())
                    .collect::<Vec<_>>()
                    .join(" "),
            ))
        }
        b"data" if u32_at(data, 8)? == 0 => Some(Value::Text(text(data.get(12..)?))),
        b"dtim" => {
            let parts: Vec<u16> = (0..6)
                .map(|index| u16_at(data, 8 + index * 2))
                .collect::<Option<_>>()?;
            Some(Value::Text(format!(
                "{:04}:{:02}:{:02} {:02}:{:02}:{:02}",
                parts[0], parts[1], parts[2], parts[3], parts[4], parts[5]
            )))
        }
        b"sf32" => numbers(4, &|at| fixed_signed(data, at).map(Value::Float)),
        b"uf32" => numbers(4, &|at| fixed_unsigned(data, at).map(Value::Float)),
        b"ui32" => numbers(4, &|at| u32_at(data, at).map(|v| Value::Unsigned(v.into()))),
        b"ui64" => numbers(8, &|at| {
            Some(Value::Unsigned(u64::from_be_bytes(
                data.get(at..at + 8)?.try_into().ok()?,
            )))
        }),
        b"ui08" => numbers(1, &|at| data.get(at).map(|v| Value::Unsigned((*v).into()))),
        b"sig " => Some(Value::Text(text(data.get(8..12)?))),
        b"text" => Some(Value::Text(text(body))),
        b"desc" => {
            let size = usize::try_from(u32_at(data, 8)?).ok()?;
            let bytes = data.get(12..12 + size)?;
            let end = bytes
                .iter()
                .position(|byte| *byte == 0)
                .unwrap_or(bytes.len());
            Some(Value::Text(
                String::from_utf8_lossy(&bytes[..end]).into_owned(),
            ))
        }
        b"XYZ " => {
            let triples: Vec<String> = body
                .as_chunks::<12>()
                .0
                .iter()
                .map(|chunk| {
                    (0..3)
                        .map(|index| {
                            fixed_signed(chunk, index * 4)
                                .unwrap_or_default()
                                .to_string()
                        })
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .collect();
            if triples.len() == 1 {
                // one triple stays numeric so it reads like other XYZ values
                return fixed_list(data, 8, 3, true);
            }
            Some(Value::Text(triples.join(", ")))
        }
        _ => None,
    }
}

/// Multi-localized Unicode: one tag per record, named with its language
/// unless it is `en-US`.
fn localized(out: &mut Out<'_>, name: &str, data: &[u8]) -> bool {
    let (Some(count), Some(size)) = (u32_at(data, 8), u32_at(data, 12)) else {
        return true;
    };
    if data.len() < 28 || size < 12 {
        return true;
    }
    let size = usize::try_from(size).unwrap_or(usize::MAX);
    let mut complete = true;
    for index in 0..usize::try_from(count).unwrap_or(0) {
        let Some(record) = index
            .checked_mul(size)
            .and_then(|at| at.checked_add(16))
            .and_then(|at| data.get(at..at.checked_add(size)?))
        else {
            complete = false;
            break;
        };
        let code = &record[..4];
        let (Some(length), Some(start)) = (u32_at(record, 4), u32_at(record, 8)) else {
            complete = false;
            break;
        };
        let Some(bytes) = usize::try_from(start)
            .ok()
            .and_then(|start| data.get(start..start.checked_add(usize::try_from(length).ok()?)?))
        else {
            complete = false;
            break;
        };
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_be_bytes(*pair))
            .collect();
        let value = String::from_utf16_lossy(&units);
        let tag = match code {
            [a, b, c, d]
                if a.is_ascii_alphabetic()
                    && b.is_ascii_alphabetic()
                    && c.is_ascii_alphabetic()
                    && d.is_ascii_alphabetic() =>
            {
                let language = format!(
                    "{}{}-{}{}",
                    a.to_ascii_lowercase() as char,
                    b.to_ascii_lowercase() as char,
                    c.to_ascii_uppercase() as char,
                    d.to_ascii_uppercase() as char
                );
                if language == "en-US" {
                    name.to_owned()
                } else {
                    format!("{name}-{language}")
                }
            }
            _ => name.to_owned(),
        };
        out.push(tag, Value::Text(value), None);
    }
    complete
}

fn measurement(output: &mut Metadata, data: &[u8]) -> Option<()> {
    let mut out = Out {
        output,
        group: Group::IccMeas,
    };
    out.choice(
        "MeasurementObserver",
        u32_at(data, 8)?,
        &[(1, "CIE 1931"), (2, "CIE 1964")],
    );
    out.push("MeasurementBacking", fixed_list(data, 12, 3, true)?, None);
    out.choice(
        "MeasurementGeometry",
        u32_at(data, 24)?,
        &[(0, "Unknown"), (1, "0/45 or 45/0"), (2, "0/d or d/0")],
    );
    let flare = fixed_unsigned(data, 28)?;
    out.push(
        "MeasurementFlare",
        Value::Float(flare),
        Some(format!("{}%", crate::number::perl(flare * 100.0))),
    );
    out.choice("MeasurementIlluminant", u32_at(data, 32)?, ILLUMINANTS);
    Some(())
}

fn viewing(output: &mut Metadata, data: &[u8]) -> Option<()> {
    let mut out = Out {
        output,
        group: Group::IccView,
    };
    out.push("ViewingCondIlluminant", fixed_list(data, 8, 3, true)?, None);
    out.push("ViewingCondSurround", fixed_list(data, 20, 3, true)?, None);
    out.choice("ViewingCondIlluminantType", u32_at(data, 32)?, ILLUMINANTS);
    Some(())
}

/// Extracts an ICC profile, numbering secondary profiles (`ICC_Profile2`, …).
pub(crate) fn extract_numbered(
    data: &[u8],
    icc_count: &mut usize,
    output: &mut Metadata,
    unknown_tags: bool,
) -> Vec<String> {
    *icc_count += 1;
    let start = output.tags.len();
    let warnings = extract(data, output, unknown_tags);
    if *icc_count > 1 {
        let count = *icc_count;
        for tag in &mut output.tags[start..] {
            tag.location = Some(format!("{}{count}", tag.group.name()).into());
        }
    }
    warnings
}

/// Extracts an ICC profile. Returns the reference's warnings.
pub(crate) fn extract(data: &[u8], output: &mut Metadata, unknown_tags: bool) -> Vec<String> {
    let mut warnings = Vec::new();
    let Some(length) = u32_at(data, 0) else {
        return warnings;
    };
    let length = usize::try_from(length).unwrap_or(usize::MAX);
    if length != data.len() || length < 128 {
        warnings.push(format!("Bad length ICC_Profile (length {length})"));
        if length < 128 || data.len() < length {
            return warnings;
        }
    }
    let entries = u32_at(data, 128).unwrap_or(0);
    let entries = usize::try_from(entries).unwrap_or(usize::MAX);
    if entries == 0 || entries >= 0x100 || entries * 12 + 132 > data.len() {
        warnings.push(format!("Bad ICC_Profile table ({entries} entries)"));
        return warnings;
    }
    header(output, data);
    for index in 0..entries {
        let at = 132 + index * 12;
        let id = &data[at..at + 4];
        let offset = u32_at(data, at + 4).unwrap_or(0) as usize;
        let size = u32_at(data, at + 8).unwrap_or(0) as usize;
        let known = TAGS.iter().find(|(sig, _, _)| sig == id);
        let expected = match id {
            b"meas" => Some((&b"meas"[..], "Measurement")),
            b"view" => Some((&b"view"[..], "ViewingConditions")),
            b"chrm" => Some((&b"chrm"[..], "Chromaticity")),
            b"clrt" => Some((&b"clrt"[..], "ColorantTable")),
            b"meta" => Some((&b"dict"[..], "Metadata")),
            _ => None,
        };
        if known.is_none() && expected.is_none() && id != b"cicp" && !unknown_tags {
            continue;
        }
        let Some(value) = offset
            .checked_add(size)
            .filter(|end| *end <= data.len())
            .map(|end| &data[offset..end])
        else {
            warnings.push("Bad ICC_Profile table (truncated)".into());
            break;
        };
        if let Some((format, name)) = expected
            && (size <= 4 || !value.starts_with(format))
        {
            warnings.push(format!("Invalid ICC {name} data"));
            continue;
        }
        match id {
            b"meas" => {
                measurement(output, value);
            }
            b"view" => {
                viewing(output, value);
            }
            b"chrm" => structured::chromaticity(output, value),
            b"cicp" => structured::cicp(output, value),
            b"clrt" => structured::colorants(output, value),
            b"meta" => {
                if let Err(warning) = structured::metadata(output, value) {
                    warnings.push(warning.into());
                }
            }
            _ => {
                let unknown;
                let (name, binary) = if let Some(&(_, name, binary)) = known {
                    (name, binary)
                } else {
                    let mut name: String = id
                        .iter()
                        .copied()
                        .filter(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                        .map(char::from)
                        .collect();
                    if let Some(first) = name.get_mut(..1) {
                        first.make_ascii_uppercase();
                    }
                    unknown = format!("ICC_Profile_{name}");
                    (unknown.as_str(), false)
                };
                profile_element(output, id, name, binary, value, &mut warnings);
            }
        }
    }
    warnings
}

fn profile_element(
    output: &mut Metadata,
    id: &[u8],
    name: &str,
    binary: bool,
    value: &[u8],
    warnings: &mut Vec<String>,
) {
    let size = value.len();
    let mut out = Out {
        output,
        group: Group::IccProfile,
    };
    if size > 4 && value.starts_with(b"mluc") {
        if size >= 28 && !localized(&mut out, name, value) {
            warnings.push(format!("Corrupted {name} data"));
        }
        return;
    }
    let decoded = if binary || size <= 4 {
        None
    } else {
        element(value)
    };
    let tag = match decoded {
        Some(raw) => {
            let display = match (id, &raw) {
                (b"tech", Value::Text(code)) => {
                    Some(lookup(TECHNOLOGY, code.as_bytes()).unwrap_or_else(|| code.clone()))
                }
                (b"rig0" | b"rig2", Value::Text(code)) if code == "prmg" => {
                    Some("Perceptual Reference Medium Gamut".into())
                }
                _ => None,
            };
            let mut tag = Tag::new(Group::IccProfile, name, raw);
            tag.display = display;
            tag
        }
        None => Tag::new(Group::IccProfile, name, Value::Bytes(value.to_vec())),
    };
    output.tags.push(tag);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_point_rounds_to_five_decimals() {
        assert_eq!(fixed_signed(&63190u32.to_be_bytes(), 0), Some(0.9642));
        assert_eq!(fixed_signed(&(-65536i32).to_be_bytes(), 0), Some(-1.0));
    }

    #[test]
    fn short_profile_warns() {
        let mut metadata = Metadata::default();
        let mut data = vec![0; 132];
        data[..4].copy_from_slice(&200u32.to_be_bytes());
        assert_eq!(
            extract(&data, &mut metadata, false),
            ["Bad length ICC_Profile (length 200)"]
        );
    }
}
