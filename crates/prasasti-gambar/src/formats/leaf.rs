//! Leaf `PKTS` directories, which Leaf camera backs keep in IFD0 tag 0x8606
//! of their MOS files.

use crate::{ByteOrder, Group, Metadata, Tag, Value, icc};

/// The signature, a version, a 40-byte name and the data length.
const HEADER: usize = 52;

pub(super) fn extract(
    data: &[u8],
    order: ByteOrder,
    output: &mut Metadata,
    unknown: bool,
) -> Vec<String> {
    let mut warnings = Vec::new();
    directory(data, order, 0, output, unknown, &mut warnings);
    warnings
}

fn directory(
    data: &[u8],
    order: ByteOrder,
    depth: u8,
    output: &mut Metadata,
    unknown: bool,
    warnings: &mut Vec<String>,
) {
    let mut rest = data;
    let mut found = false;
    while let Some((header, after)) = rest.split_at_checked(HEADER)
        && header.starts_with(b"PKTS")
    {
        found = true;
        let Some((value, next)) = after.split_at_checked(order.u32(&header[48..]) as usize) else {
            warnings.push("Truncated Leaf data".into());
            return;
        };
        rest = next;
        let id = header[8..48].split(|&byte| byte == 0).next().unwrap_or(&[]);
        if id.is_empty() {
            continue;
        }
        let id = String::from_utf8_lossy(id);
        if matches!(&*id, "icc_camera_profile" | "icc_rgb_ws_profile") {
            warnings.extend(icc::extract(value, output, unknown));
        } else if value.starts_with(b"PKTS") && depth < 8 {
            directory(value, order, depth + 1, output, unknown, warnings);
        } else if let Some(tag) = tag(&id, value, order, depth > 0, unknown) {
            output.tags.push(tag);
        }
    }
    if !found {
        warnings.push("Bad format Leaf data".into());
    }
}

fn tag(id: &str, value: &[u8], order: ByteOrder, nested: bool, unknown: bool) -> Option<Tag> {
    let shorts = || {
        let (pairs, _) = value.as_chunks::<2>();
        let mut list: Vec<Value> = pairs
            .iter()
            .map(|pair| Value::Unsigned(order.u16(pair).into()))
            .collect();
        if list.len() == 1 {
            list.remove(0)
        } else {
            Value::List(list)
        }
    };
    let text = || {
        let end = value
            .iter()
            .rposition(|&byte| byte != 0)
            .map_or(0, |at| at + 1);
        match std::str::from_utf8(&value[..end]) {
            Ok(text) => Value::Text(text.replace('\n', " ")),
            Err(_) => Value::Bytes(value.to_vec()),
        }
    };
    let binary = || Value::Bytes(value.to_vec());
    let (name, raw) = match id {
        "JPEG_preview_data" => ("PreviewImage".into(), binary()),
        "JPEG_preview_info" => ("PreviewInfo".into(), text()),
        "PDA_histogram_data" => ("PDAHistogram".into(), binary()),
        "icc_camera_to_tone_space_flow" => ("ToneSpaceFlow".into(), shorts()),
        "icc_camera_to_tone_matrix" => ("ToneMatrix".into(), binary()),
        "pattern_ratation_angle" => ("PatternAngle".into(), shorts()),
        "image_offset" => ("ImageOffset".into(), shorts()),
        "back_serial_number" => ("BackSerial".into(), text()),
        "CaptProf_serial_number" => ("CaptureSerial".into(), text()),
        "CaptProf_xy_offset_info" => ("XYOffsetInfo".into(), text()),
        "CamProf_version" => ("CameraProfileVersion".into(), text()),
        "CamProf_name" => ("CameraName".into(), text()),
        "CamProf_type" => ("CameraType".into(), text()),
        "CamProf_back_type" => ("CameraBackType".into(), text()),
        // outside the sub-directories, other names are unknown tags
        _ if !nested && !unknown => return None,
        _ => (name(id), text()),
    };
    let serial = matches!(&*name, "BackSerial" | "CaptureSerial");
    let mut tag = Tag::new(Group::Leaf, name, raw);
    if serial && let Value::Text(text) = &tag.raw {
        tag.display = text.split(' ').next().map(str::to_owned);
    }
    Some(tag)
}

/// `SharpObj_sharp_method` is `SharpMethod`: the directory's prefix goes, but
/// stays on the four names every directory has.
fn name(id: &str) -> String {
    const PREFIXES: &[&str] = &[
        "CaptProf_",
        "ImgProf_",
        "ShootObj_",
        "CaptureObj_",
        "NeutObj_",
        "SelObj_",
        "ToneObj_",
        "SharpObj_",
        "ColorObj_",
        "SaveObj_",
        "CameraObj_",
        "LookHead_",
    ];
    let camel = |text: &str| {
        let mut out = String::new();
        let mut upper = true;
        for ch in text.chars() {
            if ch == '_' {
                upper = true;
            } else if ch.is_ascii_alphanumeric() {
                out.push(if upper { ch.to_ascii_uppercase() } else { ch });
                upper = false;
            }
        }
        out
    };
    let Some(prefix) = PREFIXES.iter().find(|prefix| id.starts_with(**prefix)) else {
        return camel(id);
    };
    let short = camel(&id[prefix.len()..]);
    if matches!(&*short, "Version" | "Name" | "Type" | "BackType") {
        camel(prefix) + &short
    } else {
        short
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(id: &str, value: &[u8]) -> Vec<u8> {
        let mut out = b"PKTS\0\0\0\x01".to_vec();
        out.extend(id.as_bytes());
        out.resize(48, 0);
        out.extend((value.len() as u32).to_be_bytes());
        out.extend(value);
        out
    }

    #[test]
    fn reads_nested_directories() {
        let mut capture = packet("CaptProf_serial_number", b"AP22 123 456\n\0");
        capture.extend(packet("CaptProf_version", b"80005\n\0"));
        capture.extend(packet("CaptProf_CCD_rect", b"0\n0\n8\n8\n\0"));
        let mut data = packet("camera_profile", &capture);
        data.extend(packet("pattern_ratation_angle", &[0, 90]));
        data.extend(packet("not_in_the_table", b"hidden\0"));
        let mut found = Metadata::default();
        assert!(extract(&data, ByteOrder::Big, &mut found, false).is_empty());
        let tags: Vec<_> = found
            .tags
            .iter()
            .map(|tag| (tag.name(), tag.display_value()))
            .collect();
        assert_eq!(
            tags,
            [
                ("CaptureSerial", "AP22".into()),
                ("CaptProfVersion", "80005 ".into()),
                ("CCDRect", "0 0 8 8 ".into()),
                ("PatternAngle", "90".into()),
            ]
        );
    }

    #[test]
    fn warns_about_a_short_record() {
        let mut data = packet("image_offset", &[0, 0]);
        data.pop();
        let mut found = Metadata::default();
        let warnings = extract(&data, ByteOrder::Big, &mut found, false);
        assert_eq!(warnings, ["Truncated Leaf data"]);
    }
}
