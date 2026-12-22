//! Composite tags of camera files, and the metadata they come from.

use prasasti_gambar::{Group, ReadOptions, TagSelector, read_bytes};

#[test]
fn fujifilm_balance_comes_from_the_first_raw_image() {
    // the file's second image holds other white balance levels
    let data = fixture!("../../sandbox/exiftool-13.70/t/images/FujiFilm.raf");
    let found = read_bytes(data, &ReadOptions::default()).unwrap();
    let red = TagSelector::qualified(Group::Composite, "RedBalance");
    assert_eq!(found.get(&red).unwrap().display_value(), "1.565104");
}

#[test]
fn a_contax_file_lists_composites_in_the_reference_order() {
    let data = fixture!("../../sandbox/exiftool-13.70/t/images/KyoceraRaw.raw");
    let found = read_bytes(data, &ReadOptions::default()).unwrap();
    let names: Vec<_> = found
        .tags()
        .iter()
        .filter(|tag| tag.group() == Group::Composite)
        .map(|tag| tag.name())
        .collect();
    let at = |wanted| names.iter().position(|name| *name == wanted).unwrap();
    assert!(at("FocalLength35efl") < at("LightValue"), "{names:?}");
}

/// The display value of a tag in one of ExifTool's sample JPEG files.
fn shown(data: &[u8], name: &str) -> String {
    let found = read_bytes(data, &ReadOptions::default()).unwrap();
    found
        .get(&TagSelector::named(name))
        .unwrap_or_else(|| panic!("no {name}"))
        .display_value()
}

#[test]
fn reads_the_ciff_heap_of_a_jpeg() {
    let data = fixture!("../../sandbox/exiftool-13.70/t/images/ExifTool.jpg");
    let found = read_bytes(data, &ReadOptions::default()).unwrap();
    let tag = found
        .get(&TagSelector::named("FocalPlaneXSize"))
        .expect("the heap's sensor size");
    assert_eq!(tag.location(), "CIFF");
    assert_eq!(shown(data, "ScaleFactor35efl"), "6.9");
}
