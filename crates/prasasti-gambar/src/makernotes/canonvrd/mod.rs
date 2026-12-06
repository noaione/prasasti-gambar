//! Canon Digital Photo Professional recipe data (CanonVRD): the edit
//! records of VRD files and trailers, and DR4 directories, read with
//! generated tables.

mod tables;

pub(super) use tables::read;

use super::convert::Words;
use super::detect::Table;
use super::{Block, Layout, Tags};
use crate::exif::Kind;
use crate::{ByteOrder, Diagnostic, Group, Metadata, Value};

/// What the header and footer of a VRD record start with.
pub(crate) const SIGNATURE: &[u8; 20] = b"CANON OPTIONAL DATA\0";

/// The size of the VRD record a 0x40-byte footer closes, header and footer
/// included, or `None` when it is no footer.
pub(crate) fn record_size(footer: &[u8]) -> Option<usize> {
    let size = footer.strip_prefix(SIGNATURE)?.get(..4)?;
    let size = usize::try_from(ByteOrder::Big.u32(size))
        .ok()?
        .checked_add(0x5c)?;
    (size < 0x8000_0000).then_some(size)
}

/// ProcessCanonVRD over a block that holds a record at its end, as in MIE:
/// nothing is read when the footer is not one.
pub(crate) fn block(data: &[u8], unknown: bool, output: &mut Metadata) {
    let size = data
        .len()
        .checked_sub(0x40)
        .and_then(|at| record_size(&data[at..]));
    match size.and_then(|size| data.len().checked_sub(size)) {
        Some(start) => {
            record(&data[start..], start as u64, unknown, output);
        }
        None if size.is_some() => warn(output, 0, "Bad CanonVRD trailer"),
        None => {}
    }
}

/// The reference's ProcessCanonVRD over a whole record: a 0x1c-byte
/// header, blocks of a type and a size, then the footer. The edit blocks
/// are big-endian.
/// `false` when the header is not one.
pub(crate) fn record(record: &[u8], offset: u64, unknown: bool, output: &mut Metadata) -> bool {
    if !record.starts_with(SIGNATURE) || record.len() < 0x5c {
        warn(output, offset, "Bad CanonVRD trailer");
        return false;
    }
    let big = ByteOrder::Big;
    let end = record.len() - 0x40;
    let mut pos = 0x1c;
    while pos != end {
        let Some(head) = record.get(pos..pos + 8).filter(|_| pos + 8 <= end) else {
            warn(output, offset, "Possibly corrupt CanonVRD block");
            return true;
        };
        let (kind, size) = (big.u32(head), big.u32(&head[4..]) as usize);
        pos += 8;
        let Some(block) = record
            .get(pos..)
            .and_then(|rest| rest.get(..size))
            .filter(|_| pos + size <= end)
        else {
            warn(output, offset, "Possibly corrupt CanonVRD block");
            return true;
        };
        match kind {
            0xffff_00f4 => tables(Table::CanonVRDEdit, block, big, "CanonVRD", unknown, output),
            0xffff_00f5 => ihl(block, offset + pos as u64, unknown, output),
            0xffff_00f6 => {
                let warnings = crate::xmp::extract(block, output);
                output
                    .diagnostics
                    .extend(warnings.into_iter().map(|message| Diagnostic {
                        location: None,
                        offset: offset + pos as u64,
                        message,
                    }));
            }
            0xffff_00f7 => tables(
                Table::CanonVRDEdit4,
                block,
                big,
                "CanonVRD",
                unknown,
                output,
            ),
            _ if unknown => {
                let mut tag = crate::Tag::new(
                    Group::CanonVrd,
                    format!("CanonVRD_0x{kind:08x}"),
                    Value::Bytes(block.to_vec()),
                );
                tag.location = Some("CanonVRD".into());
                output.tags.push(tag);
            }
            _ => {}
        }
        pos += size;
    }
    true
}

/// A DR4 file: the DR4 directory over the whole file.
pub(crate) fn dr4_file(data: &[u8], unknown: bool, output: &mut Metadata) {
    let order = if data.starts_with(b"II") {
        ByteOrder::Little
    } else {
        ByteOrder::Big
    };
    tables(Table::CanonVRDDR4, data, order, "CanonDR4", unknown, output);
}

/// Reads `data` with a generated root table under family 1 `group`.
fn tables(
    table: Table,
    data: &[u8],
    order: ByteOrder,
    group: &'static str,
    unknown: bool,
    output: &mut Metadata,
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
    let mut out = Tags::new(output, group, "", unknown);
    out.family = Group::CanonVrd;
    read(table, data, 0, &layout, "", &mut out);
}

/// The reference's ProcessIHL: little-endian records of a 48-byte header
/// (the signature, then at 36 the tag, its data size and the record size)
/// and their data.
// shortcut: IHL_EXIF, the edited TIFF, is not read as a sub-document (the
// reference needs ExtractEmbedded for that); it is listed as a block with
// unknown tags
fn ihl(data: &[u8], offset: u64, unknown: bool, output: &mut Metadata) {
    let little = ByteOrder::Little;
    let mut pos = 0;
    while pos + 48 <= data.len() {
        let head = &data[pos..pos + 48];
        if !head.starts_with(b"IHL Created Optional Item Data\0\0") {
            warn(output, offset, "Possibly corrupted VRD IHL data");
            return;
        }
        let (tag, size, next) = (
            little.u32(&head[36..]),
            little.u32(&head[40..]) as usize,
            little.u32(&head[44..]) as usize,
        );
        pos += 48;
        if size > next || pos + next > data.len() {
            warn(
                output,
                offset,
                &format!("Bad size for VRD IHL tag 0x{tag:04x}"),
            );
            return;
        }
        let value = &data[pos..pos + size];
        let (name, value) = match tag {
            1 if unknown => ("IHL_EXIF".into(), Value::Bytes(value.to_vec())),
            3 => ("ThumbnailImage".into(), Value::Bytes(value.to_vec())),
            4 => ("PreviewImage".into(), Value::Bytes(value.to_vec())),
            5 => {
                // the ValueConv cuts the string at its first NUL
                let end = value
                    .iter()
                    .position(|&byte| byte == 0)
                    .unwrap_or(value.len());
                (
                    "RawCodecVersion".into(),
                    Value::Text(String::from_utf8_lossy(&value[..end]).into_owned()),
                )
            }
            6 if unknown => ("CRCDevelParams".into(), Value::Bytes(value.to_vec())),
            1 | 6 => (String::new(), Value::Bytes(Vec::new())),
            _ if unknown => (format!("VRD_IHL_0x{tag:04x}"), Value::Bytes(value.to_vec())),
            _ => (String::new(), Value::Bytes(Vec::new())),
        };
        if !name.is_empty() {
            let mut tag = crate::Tag::new(Group::CanonVrd, &name, value);
            tag.location = Some("CanonVRD".into());
            output.tags.push(tag);
        }
        pos += next;
    }
}

fn warn(output: &mut Metadata, offset: u64, message: &str) {
    output.diagnostics.push(Diagnostic {
        location: None,
        offset,
        message: message.into(),
    });
}

/// The first of ProcessEditData's records, each an int32u size and its
/// data; the others are only checked. A DR4 record list may end in a zero
/// size.
fn first_edit_record<'a>(r: &Block<'a>, out: &mut Tags) -> Option<&'a [u8]> {
    let data = r.data();
    let (mut first, mut pos) = (None, 0);
    while pos != data.len() {
        let Some(size) = r.u32(pos).and_then(|size| usize::try_from(size).ok()) else {
            out.warn("Possibly corrupt CanonVRD Edit record");
            break;
        };
        if size == 0 && pos + 4 == data.len() {
            break;
        }
        pos += 4;
        let Some(record) = data.get(pos..).and_then(|rest| rest.get(..size)) else {
            out.warn("Possibly corrupt CanonVRD Edit record");
            break;
        };
        first.get_or_insert(record);
        pos += size;
    }
    first
}

/// A DR4 entry's value in the type its format code names (`%vrdFormat`);
/// an unknown code reads as hex, a single double this small as zero.
fn dr4_value(data: &[u8], format: u32, order: ByteOrder) -> Value {
    let kind = match format {
        1 | 8 | 33 => Kind::Long,
        2 => Kind::Ascii,
        9 | 24 => Kind::SignedLong,
        13 | 38 => Kind::Double,
        255 => Kind::Undefined,
        _ => return Value::Text(data.iter().map(|byte| format!("{byte:02x}")).collect()),
    };
    let value = kind.decode(data, order);
    if kind == Kind::Double
        && data.len() == 8
        && value.as_f64().is_some_and(|value| value.abs() < 1e-100)
    {
        return Value::from(0.0);
    }
    value
}

/// The reference's ToneCurvePrint: a point count from 2 to 10, then the
/// points as `(x,y)`; any other value prints as it is.
fn tone_curve_points(value: &impl Words) -> String {
    let words = value.words();
    let count = words.first().and_then(|count| count.parse::<usize>().ok());
    match count {
        Some(count @ 2..=10) if words.len() == 21 => words[1..1 + 2 * count]
            .chunks(2)
            .map(|point| format!("({},{})", point[0], point[1]))
            .collect::<Vec<_>>()
            .join(" "),
        _ => words.join(" "),
    }
}

/// `$val =~ s/^\d+ //`: the value without a leading count.
fn after_first_word(value: &impl Words) -> String {
    let text = value.words().join(" ");
    match text.split_once(' ') {
        Some((count, rest))
            if count.bytes().all(|byte| byte.is_ascii_digit()) && !count.is_empty() =>
        {
            rest.to_owned()
        }
        _ => text,
    }
}

/// `s/^(\d)(\d*)(\d)$/$1.$2.$3/`: a version number's first and last digit
/// split off with dots.
fn dotted_version(value: impl std::fmt::Display) -> String {
    let text = value.to_string();
    if text.len() >= 2 && text.bytes().all(|byte| byte.is_ascii_digit()) {
        let (first, rest) = text.split_at(1);
        let (middle, last) = rest.split_at(rest.len() - 1);
        return format!("{first}.{middle}.{last}");
    }
    text
}

/// The gamma values in stops: `log2(value / 4.6875) + shift`, zero when it
/// is within 1e-10 of it, `otherwise` for a value of zero or less.
fn gamma_stops(value: f64, shift: f64, otherwise: f64) -> f64 {
    if value <= 0.0 {
        return otherwise;
    }
    let stops = (value / 4.6875).ln() / 2f64.ln() + shift;
    if stops.abs() > 1e-10 { stops } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::{after_first_word, dotted_version, dr4_value, gamma_stops, tone_curve_points};
    use crate::{ByteOrder, Value};

    #[test]
    fn reads_dr4_values_by_their_format_code() {
        let little = ByteOrder::Little;
        assert_eq!(dr4_value(&[5, 0, 0, 0], 1, little), Value::from(5u32));
        assert_eq!(
            dr4_value(&[0xfb, 0xff, 0xff, 0xff], 9, little),
            Value::from(-5i32)
        );
        assert_eq!(
            dr4_value(&1e-200f64.to_le_bytes(), 13, little),
            Value::from(0.0)
        );
        assert_eq!(
            dr4_value(&[0xab, 0x01], 77, little),
            Value::Text("ab01".into())
        );
    }

    #[test]
    fn prints_vrd_values_as_the_reference() {
        let curve = "3 0 79 117 172 242 255 0 0 0 0 0 0 0 0 0 0 0 0 0 0".to_string();
        assert_eq!(tone_curve_points(&curve), "(0,79) (117,172) (242,255)");
        assert_eq!(tone_curve_points(&"1 2 3".to_string()), "1 2 3");
        assert_eq!(after_first_word(&"14 1 2 3 4".to_string()), "1 2 3 4");
        assert_eq!(dotted_version(3112), "3.11.2");
        assert_eq!(dotted_version(7), "7");
        assert_eq!(gamma_stops(4.6875, 1.0, 0.0), 1.0);
        assert_eq!(gamma_stops(-2.0, -8.0, -2.0), -2.0);
        assert_eq!(gamma_stops(4.6875 * 256.0, -8.0, 0.0), 0.0);
    }

    /// A VRD record as the reference's WrapDR4 makes one, around the DR4
    /// sample, with an IHL block after it.
    fn wrapped_dr4(ihl_signature: &[u8; 30]) -> Vec<u8> {
        let dr4 = include_bytes!("../../../../../sandbox/exiftool-13.64/t/images/CanonVRD.dr4");
        let size = |n: usize| u32::try_from(n).unwrap().to_be_bytes();
        let mut body = vec![0xff, 0xff, 0, 0xf7];
        body.extend(size(dr4.len() + 8));
        body.extend(size(dr4.len()));
        body.extend(dr4);
        body.extend([0; 4]);
        let mut ihl = Vec::new();
        for (tag, data) in [(5u32, &b"1.2.3\0junk"[..]), (4, b"\xff\xd8preview\xff\xd9")] {
            let mut head = ihl_signature.to_vec();
            head.resize(36, 0);
            head.extend(tag.to_le_bytes());
            head.extend(u32::try_from(data.len()).unwrap().to_le_bytes());
            head.extend(u32::try_from(data.len()).unwrap().to_le_bytes());
            ihl.extend(head);
            ihl.extend(data);
        }
        body.extend([0xff, 0xff, 0, 0xf5]);
        body.extend(size(ihl.len()));
        body.extend(ihl);
        let mut record = super::SIGNATURE.to_vec();
        record.extend([0, 1, 0, 0]);
        record.extend(size(body.len()));
        record.extend(&body);
        record.extend(super::SIGNATURE);
        record.extend(size(body.len()));
        record.extend([0; 38]);
        record.extend([0xff, 0xd9]);
        record
    }

    #[test]
    fn reads_a_vrd_record_as_the_reference() {
        let record = wrapped_dr4(b"IHL Created Optional Item Data");
        assert_eq!(
            super::record_size(&record[record.len() - 0x40..]),
            Some(record.len())
        );
        let mut output = crate::Metadata::default();
        assert!(super::record(&record, 0, false, &mut output));
        let find = |name: &str| output.tags.iter().find(|tag| tag.name() == name);
        let rating = find("Rating").expect("DR4 rating");
        assert_eq!(
            (rating.family(), rating.location()),
            ("CanonVRD", "CanonDR4")
        );
        assert_eq!(rating.display_value(), "4");
        assert_eq!(find("RawCodecVersion").unwrap().display_value(), "1.2.3");
        assert_eq!(
            find("PreviewImage").unwrap().raw_value(),
            &Value::Bytes(b"\xff\xd8preview\xff\xd9".to_vec())
        );
        assert!(output.diagnostics.is_empty());
        // a damaged IHL record stops the block with the reference's warning
        let record = wrapped_dr4(b"XHL Created Optional Item Data");
        let mut output = crate::Metadata::default();
        super::record(&record, 0, false, &mut output);
        assert_eq!(
            output.diagnostics[0].message,
            "Possibly corrupted VRD IHL data"
        );
    }

    #[test]
    fn reads_a_record_at_the_end_of_a_block() {
        let record = wrapped_dr4(b"IHL Created Optional Item Data");
        let mut data = b"leading bytes".to_vec();
        data.extend(&record);
        let mut output = crate::Metadata::default();
        super::block(&data, false, &mut output);
        assert!(
            output
                .tags
                .iter()
                .any(|tag| tag.name() == "RawCodecVersion")
        );
        // a block without a footer reads nothing and warns about nothing
        let mut output = crate::Metadata::default();
        super::block(&record[..record.len() - 1], false, &mut output);
        assert!(output.tags.is_empty() && output.diagnostics.is_empty());
    }
}
