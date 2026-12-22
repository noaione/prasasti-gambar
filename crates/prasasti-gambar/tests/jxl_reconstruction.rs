//! JPEG XL files holding JPEG reconstruction data, from ExifTool 13.70.

use std::io::Cursor;

use prasasti_gambar::{
    Edit, EditPlan, Error, Group, ReadOptions, TagSelector, WriteOptions, read_bytes, rewrite,
};

fn sample(name: &str) -> Vec<u8> {
    let images = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../sandbox/exiftool-13.70/t/images/"
    );
    std::fs::read(format!("{images}{name}")).unwrap()
}

fn write(source: &[u8], edits: EditPlan) -> Result<Vec<u8>, Error> {
    let mut output = Vec::new();
    rewrite(
        &mut Cursor::new(source),
        &mut output,
        &edits,
        &WriteOptions::default(),
    )?;
    Ok(output)
}

fn value(data: &[u8], name: &str) -> Option<String> {
    read_bytes(data, &ReadOptions::default())
        .unwrap()
        .get(&TagSelector::named(name))
        .map(|tag| tag.display_value())
}

#[test]
fn keeps_the_jpeg_rebuildable_unless_the_data_is_removed() {
    let artist = || Edit::set(TagSelector::qualified(Group::Ifd0, "Artist"), "me");
    let reconstruction = || Edit::remove(TagSelector::named("JPEGReconstructionData"));
    // JXL4 stores its boxes Brotli-compressed
    for name in ["JXL3.jxl", "JXL4.jxl"] {
        let source = sample(name);
        assert_eq!(
            value(&source, "JPEGReconstructionData").as_deref(),
            Some("Exists")
        );
        for edit in [artist(), Edit::ClearAll] {
            let result = write(&source, EditPlan::from([edit]));
            assert!(matches!(result, Err(Error::UnsafeRewrite(_))), "{name}");
        }
        let without = write(&source, EditPlan::from([reconstruction()])).unwrap();
        assert_eq!(value(&without, "JPEGReconstructionData"), None);
        assert_eq!(value(&without, "ImageWidth").as_deref(), Some("8"));
        let edited = write(&source, EditPlan::from([reconstruction(), artist()])).unwrap();
        assert_eq!(value(&edited, "JPEGReconstructionData"), None);
        assert_eq!(value(&edited, "Artist").as_deref(), Some("me"));
    }
}
