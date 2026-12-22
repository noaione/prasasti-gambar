//! JPEG XL images in the strips of a TIFF or DNG file (DNG 1.7).

use std::io::Cursor;

use prasasti_gambar::{
    Edit, EditPlan, Metadata, ReadOptions, TagSelector, Value, WriteOptions, read_bytes, rewrite,
};

// only the signature is read, the rest is never decoded
const JXL: &[u8] = b"\xff\x0a not decoded ";

/// An IFD at `at` with the given LONG entries and one strip after it.
fn ifd(at: usize, mut entries: Vec<(u16, u32)>, strip: &[u8]) -> Vec<u8> {
    let data = at + 2 + 12 * (entries.len() + 2) + 4;
    entries.extend([(0x0111, data as u32), (0x0117, strip.len() as u32)]);
    entries.sort();
    let mut out = (entries.len() as u16).to_le_bytes().to_vec();
    for (tag, value) in entries {
        out.extend(tag.to_le_bytes());
        out.extend(4u16.to_le_bytes());
        out.extend(1u32.to_le_bytes());
        out.extend(value.to_le_bytes());
    }
    out.extend([0; 4]);
    out.extend(strip);
    out
}

/// A DNG whose two SubIFDs hold the full image and a preview as JPEG XL.
fn dng(preview: &[u8]) -> Vec<u8> {
    let mut out = b"II*\0\x08\0\0\0".to_vec();
    // IFD0: SubfileType, Compression, strip, SubIFDs and DNGVersion
    let entries = 6;
    let array = 8 + 2 + 12 * entries + 4;
    let first = array + 8 + 8;
    let full = ifd(first, vec![(0x00fe, 0), (0x0103, 52546)], JXL);
    let second = first + full.len();
    out.extend((entries as u16).to_le_bytes());
    for (tag, kind, count, value) in [
        (0x00feu16, 4u16, 1u32, 1u32),
        (0x0103, 4, 1, 1),
        (0x0111, 4, 1, array as u32 + 8),
        (0x0117, 4, 1, 8),
        (0x014a, 4, 2, array as u32),
        (0xc612, 1, 4, u32::from_le_bytes([1, 7, 0, 0])),
    ] {
        out.extend(tag.to_le_bytes());
        out.extend(kind.to_le_bytes());
        out.extend(count.to_le_bytes());
        out.extend(value.to_le_bytes());
    }
    out.extend([0; 4]);
    out.extend((first as u32).to_le_bytes());
    out.extend((second as u32).to_le_bytes());
    out.extend([b'x'; 8]);
    out.extend(full);
    out.extend(ifd(second, vec![(0x00fe, 1), (0x0103, 52546)], preview));
    out
}

fn read(data: &[u8]) -> Metadata {
    read_bytes(data, &ReadOptions::default()).unwrap()
}

fn value<'a>(metadata: &'a Metadata, location: &str, name: &str) -> Option<&'a Value> {
    metadata
        .tags()
        .iter()
        .find(|tag| tag.name() == name && tag.location() == location)
        .map(|tag| tag.value())
}

/// The bytes the offset and length tags point at.
fn strip<'a>(data: &'a [u8], metadata: &Metadata, location: &str, name: &str) -> &'a [u8] {
    let number = |suffix| {
        let tag = format!("{name}{suffix}");
        value(metadata, location, &tag).unwrap().as_u64().unwrap() as usize
    };
    &data[number("Start")..number("Start") + number("Length")]
}

#[test]
fn names_the_full_image_and_the_preview() {
    let data = dng(JXL);
    let metadata = read(&data);
    assert_eq!(strip(&data, &metadata, "SubIFD", "EmbeddedJXL"), JXL);
    assert_eq!(strip(&data, &metadata, "SubIFD1", "PreviewJXL"), JXL);
    assert_eq!(
        value(&metadata, "SubIFD1", "PreviewJXL"),
        Some(&Value::Bytes(JXL.to_vec()))
    );
    // the full image is not extracted
    assert!(
        !metadata
            .tags()
            .iter()
            .any(|tag| tag.name() == "EmbeddedJXL")
    );
}

#[test]
fn keeps_the_images_when_editing() {
    let plan = [Edit::Set(
        TagSelector::named("Artist"),
        "a name long enough to move the strips".into(),
    )]
    .into_iter()
    .collect::<EditPlan>();
    let mut output = Vec::new();
    rewrite(
        &mut Cursor::new(dng(JXL)),
        &mut output,
        &plan,
        &WriteOptions::default(),
    )
    .unwrap();
    let metadata = read(&output);
    assert_eq!(strip(&output, &metadata, "SubIFD", "EmbeddedJXL"), JXL);
    assert_eq!(strip(&output, &metadata, "SubIFD1", "PreviewJXL"), JXL);
}

#[test]
fn does_not_extract_a_preview_that_is_not_jxl() {
    let metadata = read(&dng(b"not a jxl image"));
    assert!(value(&metadata, "SubIFD1", "PreviewJXL").is_none());
    assert!(value(&metadata, "SubIFD1", "PreviewJXLStart").is_some());
    assert!(
        metadata
            .diagnostics()
            .iter()
            .any(|item| item.message == "[minor] PreviewJXL is not a valid JXL image")
    );
}
