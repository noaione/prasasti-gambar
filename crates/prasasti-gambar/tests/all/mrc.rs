use prasasti_gambar::{ReadOptions, TagSelector, read_bytes};

#[test]
fn reads_fei_frame_headers_without_reading_pixels() {
    let fixture = include_bytes!("../../../../sandbox/exiftool-13.70/t/images/MRC.mrc");
    let metadata = read_bytes(fixture, &ReadOptions::default()).unwrap();
    assert_eq!(metadata.select(&TagSelector::named("TimeStamp")).count(), 1);

    let mut options = ReadOptions::default();
    options.extract_mrc_frames = true;
    let metadata = read_bytes(fixture, &options).unwrap();
    let selector = TagSelector::named("TimeStamp");
    let stamps: Vec<_> = metadata.select(&selector).collect();
    assert_eq!(stamps.len(), 2);
    assert_eq!(stamps[0].display_value(), "2020:10:21 13:54:27");
    assert_eq!(stamps[1].document_number(), Some(1));
    assert!(metadata.diagnostics().is_empty());
}
