use metagambar::{Group, TagSelector, read_bytes};

#[test]
fn reads_plain_and_bzz_compressed_djvu_annotations() {
    let plain = read_bytes(include_bytes!("data/plain.djv"), &Default::default()).unwrap();
    let note = TagSelector::qualified(Group::DjVu, "Note");
    assert_eq!(
        plain.get(&note).unwrap().display_value(),
        "A \"quote\" and a \\ separator"
    );

    let bytes = include_bytes!("../../../sandbox/exiftool-13.64/t/images/DjVu.djvu");
    let compressed = read_bytes(bytes, &Default::default()).unwrap();
    assert!(compressed.diagnostics().is_empty());
    let selector = TagSelector::qualified(Group::DjVu, "CreateDate");
    assert_eq!(
        compressed.get(&selector).unwrap().display_value(),
        "2008:09:23 12:31:34-04:00"
    );
    let xmp = TagSelector::qualified(Group::Xmp, "Title");
    assert_eq!(
        compressed.get(&xmp).unwrap().display_value(),
        "DjVu Metadata Sample"
    );
}
