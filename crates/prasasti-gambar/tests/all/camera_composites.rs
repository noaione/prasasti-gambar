//! Composite tags of camera files, and the metadata they come from.

use std::io::Cursor;

use prasasti_gambar::{
    Edit, EditPlan, Group, ReadOptions, TagSelector, Value, WriteOptions, read_bytes, rewrite,
};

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
fn builds_composites_from_maker_notes() {
    let apple = fixture!("../../sandbox/exiftool-13.70/t/images/Apple.jpg");
    assert_eq!(shown(apple, "RunTimeSincePowerUp"), "11:02:52");
    let kodak = fixture!("../../sandbox/exiftool-13.70/t/images/Kodak.jpg");
    assert_eq!(shown(kodak, "DateCreated"), "2002:05:01");
    // the maker note's ISO is a list, `0 200`
    let nikon = fixture!("../../sandbox/exiftool-13.70/t/images/NikonD70.jpg");
    assert_eq!(shown(nikon, "LightValue"), "9.6");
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

#[test]
fn reads_the_original_decision_data() {
    let data = fixture!("../../sandbox/exiftool-13.70/t/images/Canon1DmkIII.jpg");
    let name = TagSelector::named("OriginalDecisionData");
    let found = read_bytes(data, &ReadOptions::default()).unwrap();
    let Value::Bytes(record) = found.get(&name).unwrap().raw_value() else {
        panic!("the record is binary");
    };
    assert_eq!(record.len(), 512);
    assert!(record.starts_with(&[0xff, 0xff, 0xff, 0xff, 3, 0, 0, 0]));
    // a damaged record warns, as the reference does
    let mut damaged = data.to_vec();
    damaged[3326] = 0; // OriginalDecisionDataOffset
    let found = read_bytes(&damaged, &ReadOptions::default()).unwrap();
    assert!(found.get(&name).is_none());
    let warned = |d: &prasasti_gambar::Diagnostic| d.message == "Invalid original decision data";
    assert!(found.diagnostics().iter().any(warned));
}

#[test]
fn an_edit_keeps_the_original_decision_data_in_place() {
    let data = fixture!("../../sandbox/exiftool-13.70/t/images/Canon1DmkIII.jpg");
    let name = TagSelector::named("OriginalDecisionData");
    let record = |data: &[u8]| {
        let found = read_bytes(data, &ReadOptions::default()).unwrap();
        found.get(&name).map(|tag| tag.raw_value().clone())
    };
    // a longer name moves the maker note, and the record with it
    let artist = Edit::Set(
        TagSelector::named("Artist"),
        Value::Text("someone with a longer name than before".into()),
    );
    let plan = EditPlan::from([artist]);
    let mut out = Vec::new();
    rewrite(
        &mut Cursor::new(data),
        &mut out,
        &plan,
        &WriteOptions::default(),
    )
    .unwrap();
    assert!(record(&out).is_some());
    assert_eq!(record(&out), record(data));
}

#[test]
fn reads_the_picture_info_of_app12() {
    let data = fixture!("../../sandbox/exiftool-13.70/t/images/ExifTool.jpg");
    let found = read_bytes(data, &ReadOptions::default()).unwrap();
    let shown = |name| {
        let tag = TagSelector::qualified(Group::PictureInfo, name);
        found.get(&tag).unwrap().display_value()
    };
    assert_eq!(shown("DateTimeOriginal"), "1998:12:31 15:17:20");
    assert_eq!(shown("ExposureTime"), "1/155");
    assert_eq!(shown("FNumber"), "11.0");
    assert_eq!(shown("ImageSize"), "1280x960");
    assert_eq!(shown("SerialNumber"), "#00000001");
    // the key is `Q`, too short for a tag name
    assert_eq!(shown("TagQ"), "96");
}

#[test]
fn reads_the_creative_filters_of_a_cr3() {
    let data = fixture!("../../sandbox/exiftool-13.70/t/images/CanonRaw.cr3");
    assert_eq!(shown(data, "ToyCameraFilter"), "Off");
    assert_eq!(shown(data, "MiniatureFilterOrientation"), "Horizontal");
}
