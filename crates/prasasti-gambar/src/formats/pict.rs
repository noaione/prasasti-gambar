//! Apple PICT picture frame and resolution, as files (512-byte header) or resources.

use super::blocks;
use crate::{ByteOrder, Group, Metadata, Tag, Value};

/// Width, height and the optional extended version 2 resolution.
pub(super) type Header = (i64, i64, Option<(f64, f64)>);

/// Parses the picture header at offset 0 or 512, as the reference tries both.
/// The first opcode signature found decides, valid or not.
pub(super) fn parse(probe: &[u8]) -> Option<Header> {
    let found = |at| {
        let data = probe.get(at..)?;
        matches!(data.get(10..12), Some([0x11, 0x01] | [0x00, 0x11])).then(|| header(data))
    };
    found(0).or_else(|| found(512)).flatten()
}

fn header(data: &[u8]) -> Option<Header> {
    let order = ByteOrder::Big;
    let word = |at: usize| Some(order.u16(data.get(at..at + 2)?));
    let signed = |at| word(at).map(|value| i64::from(value as i16));
    let (top, left, bottom, right) = (signed(2)?, signed(4)?, signed(6)?, signed(8)?);
    let (mut width, mut height) = (right - left, bottom - top);
    let resolution = match word(10)? {
        0x1101 => None,
        0x0011 => {
            let version = data.get(12..40)?;
            if version.starts_with(b"\x02\xff\x0c\x00\xff\xff") {
                None
            } else if version.starts_with(b"\x02\xff\x0c\x00\xff\xfe") {
                let fixed = |at| f64::from(order.u32(&version[at..]) as i32) / 65536.0;
                Some((fixed(8), fixed(12)))
            } else {
                return None;
            }
        }
        _ => return None,
    };
    if width <= 0 || height <= 0 {
        return None;
    }
    if let Some((x, y)) = resolution {
        if x == 0.0 || y == 0.0 {
            return None;
        }
        // extended bounds are in 72-dpi units, rounded with Perl's truncating int
        width = (width as f64 * x / 72.0 + 0.5).trunc() as i64;
        height = (height as f64 * y / 72.0 + 0.5).trunc() as i64;
    }
    Some((width, height, resolution))
}

// shortcut: the opcode walk the reference runs only with its Unknown option
// (a QuickTime JPEG PreviewImage and an end-of-picture warning) is not ported,
// port it when unknown-tag reads need PICT previews
pub(super) fn read((width, height, resolution): Header) -> Metadata {
    let mut output = blocks::file("PICT", "PICT", "image/pict");
    let mut push = |name, value| output.tags.push(Tag::new(Group::File, name, value));
    push("ImageWidth", Value::Signed(width));
    push("ImageHeight", Value::Signed(height));
    if let Some((x, y)) = resolution {
        for (name, value) in [("XResolution", x), ("YResolution", y)] {
            push(
                name,
                if value.fract() == 0.0 {
                    Value::Signed(value as i64)
                } else {
                    Value::Float(value)
                },
            );
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_file_and_resource_headers() {
        let mut resource = vec![0, 0, 0, 0, 0, 0, 0, 10, 0, 20, 0x11, 0x01];
        assert_eq!(parse(&resource), Some((20, 10, None)));
        let mut file = vec![0; 512];
        file.append(&mut resource);
        assert_eq!(parse(&file), Some((20, 10, None)));
        // an empty frame is not a picture
        assert_eq!(parse(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 20, 0x11, 0x01]), None);
    }
}
