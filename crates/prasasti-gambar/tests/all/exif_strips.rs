//! EXIF blocks with an image in strips, such as an uncompressed thumbnail.

use std::io::Cursor;

use prasasti_gambar::{
    Edit, EditPlan, Error, Group, ReadOptions, TagSelector, WriteOptions, read_bytes, rewrite,
};

const STRIP: &[u8] = b"thumbnail row";

/// A JPEG whose IFD1 says its strip has `length` bytes.
fn jpeg(length: u32) -> Vec<u8> {
    let mut block = b"II*\0\x08\0\0\0".to_vec();
    // IFD0: Orientation, then a link to IFD1 at 26
    block.extend([1, 0, 0x12, 1, 3, 0, 1, 0, 0, 0, 1, 0, 0, 0, 26, 0, 0, 0]);
    // IFD1: StripOffsets and StripByteCounts, then the strip at 56
    block.extend([2, 0]);
    for (tag, value) in [(0x0111u16, 56u32), (0x0117, length)] {
        block.extend(tag.to_le_bytes());
        block.extend([4, 0, 1, 0, 0, 0]);
        block.extend(value.to_le_bytes());
    }
    block.extend([0; 4]);
    block.extend(STRIP);
    let mut out = vec![0xff, 0xd8, 0xff, 0xe1];
    out.extend((block.len() as u16 + 8).to_be_bytes());
    out.extend(b"Exif\0\0");
    out.extend(block);
    out.extend([0xff, 0xda, 0, 8, 1, 1, 0, 0, 0x3f, 0, 0x12, 0xff, 0xd9]);
    out
}

fn add_artist(source: &[u8]) -> Result<Vec<u8>, Error> {
    let artist = Edit::Set(
        TagSelector::named("Artist"),
        "a name that moves the strip".into(),
    );
    let plan = [artist].into_iter().collect::<EditPlan>();
    let mut output = Vec::new();
    rewrite(
        &mut Cursor::new(source),
        &mut output,
        &plan,
        &WriteOptions::default(),
    )?;
    Ok(output)
}

#[test]
fn moves_the_strip_with_the_block() {
    let output = add_artist(&jpeg(STRIP.len() as u32)).unwrap();
    let metadata = read_bytes(&output, &ReadOptions::default()).unwrap();
    let offset = metadata
        .get(&TagSelector::qualified(Group::Ifd1, "StripOffsets"))
        .and_then(|tag| tag.value().as_u64())
        .unwrap() as usize;
    assert_eq!(&output[offset..offset + STRIP.len()], STRIP);
}

#[test]
fn refuses_a_strip_outside_the_block() {
    assert!(matches!(
        add_artist(&jpeg(5000)),
        Err(Error::UnsafeRewrite(_))
    ));
}
