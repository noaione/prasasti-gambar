//! Photoshop documents and the Photoshop and JFIF fields of JPEG, checked
//! against values ExifTool 13.64 printed for the same files (TZ=UTC).

use std::io::Cursor;

use md5::{Digest, Md5};

use prasasti_gambar::{
    Edit, EditPlan, Error, Group, ReadOptions, TagSelector, WriteOptions, read_bytes, rewrite,
};

fn md5_hex(bytes: &[u8]) -> String {
    Md5::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn layered(data: &[u8], unknown: bool) -> Vec<(String, String)> {
    let mut options = ReadOptions::default();
    options.unknown_tags = unknown;
    let metadata = read_bytes(data, &options).unwrap();
    metadata
        .tags()
        .iter()
        .filter(|tag| tag.group() == Group::Photoshop && tag.name().starts_with("Layer"))
        .map(|tag| (tag.name().to_owned(), tag.display_value()))
        .collect()
}

// psd-layers.psd and .psb are built from Photoshop.psd with two layers
// carrying luni, lyid, lclr, shmd and lsct blocks.
#[test]
fn reads_layers_of_psd_and_psb() {
    let expected = [
        ("LayerCount", "2"),
        ("LayerRectangles", "1 2 3 4, 1 2 3 4"),
        ("LayerBlendModes", "Normal, Multiply"),
        ("LayerOpacities", "100%, 50%"),
        ("LayerVisible", "Yes, No"),
        ("LayerNames", "Background, Group é"),
        ("LayerUnicodeNames", "Ünïcode, "),
        ("LayerIDs", "7, "),
        ("LayerColors", "Yellow, Violet"),
        ("LayerModifyDates", "2023:11:14 22:13:20+00:00, "),
        ("LayerSections", "Layer, Folder (open)"),
    ];
    for (data, kind) in [
        (include_bytes!("../data/psd-layers.psd").as_slice(), "PSD"),
        (include_bytes!("../data/psd-layers.psb").as_slice(), "PSB"),
    ] {
        let metadata = read_bytes(data, &ReadOptions::default()).unwrap();
        let file_type = metadata
            .get(&TagSelector::qualified(Group::File, "FileType"))
            .unwrap();
        assert_eq!(file_type.display_value(), kind);
        let found = layered(data, true);
        let found: Vec<_> = found
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect();
        assert_eq!(found, expected, "{kind}");
        // LayerIDs is an unknown tag
        assert!(
            layered(data, false)
                .iter()
                .all(|(name, _)| name != "LayerIDs")
        );
        let compression = metadata
            .get(&TagSelector::qualified(Group::Photoshop, "Compression"))
            .unwrap();
        assert_eq!(compression.display_value(), "RLE");
    }
}

// psd-notes.psd is built by tools/mk_psd_fixtures.py; the values are the
// ones ExifTool 13.70 prints for it
#[test]
fn reads_the_clipping_path_and_notes() {
    let metadata = read_bytes(
        include_bytes!("../data/psd-notes.psd"),
        &ReadOptions::default(),
    )
    .unwrap();
    assert!(metadata.diagnostics().is_empty());
    for (name, value) in [
        ("ClippingPathName", "Path 1"),
        ("ClippingPathFlatness", "1.5"),
        ("ClippingPathFillRule", "Nonzero Winding"),
        ("NoteCount", "2"),
        ("NoteTypes", "Text, Sound"),
        ("NoteAuthors", "Ana, Ben"),
        (
            "NoteDates",
            "2026:12:22 10:15:30+07:00, 2026:01:01 00:00:00Z",
        ),
        ("NoteRectangles", "10 -5 42 27, 0 0 1 1"),
        ("NoteTexts", "first\nsecond \u{1f600}, plain"),
    ] {
        let found = metadata
            .get(&TagSelector::qualified(Group::Photoshop, name))
            .unwrap_or_else(|| panic!("{name}"));
        assert_eq!(found.display_value(), value, "{name}");
    }
}

#[test]
fn names_a_template_by_its_extension() {
    let folder = std::env::temp_dir().join(format!("prasasti-gambar-psdt-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("layers.psdt");
    std::fs::write(&path, include_bytes!("../data/psd-layers.psd")).unwrap();
    let metadata = prasasti_gambar::read_path(&path, &ReadOptions::default()).unwrap();
    let tags: Vec<_> = metadata.tags()[..3]
        .iter()
        .map(|tag| tag.display_value())
        .collect();
    assert_eq!(tags, ["PSDT", "psdt", "application/vnd.adobe.photoshop"]);
}

#[test]
fn writes_layered_psd_and_psb_like_the_reference() {
    // -XMP:Title=Layers -IFD0:Artist=Layers -IPTC:City=Layers
    let plan = EditPlan::from([
        Edit::set(TagSelector::qualified(Group::Xmp, "Title"), "Layers"),
        Edit::set(TagSelector::qualified(Group::Ifd0, "Artist"), "Layers"),
        Edit::set(TagSelector::qualified(Group::Iptc, "City"), "Layers"),
    ]);
    let mut options = WriteOptions::default();
    options.xmp_toolkit = Some("Image::ExifTool 13.64".into());
    for (data, digest) in [
        (
            include_bytes!("../data/psd-layers.psd").as_slice(),
            "160629b167a771963c38949d6b296720",
        ),
        (
            include_bytes!("../data/psd-layers.psb").as_slice(),
            "266c5379c425c2ce00550c09e3ccd8a9",
        ),
    ] {
        let mut out = Vec::new();
        let report = rewrite(&mut Cursor::new(data), &mut out, &plan, &options).unwrap();
        assert!(report.changed());
        assert_eq!(md5_hex(&out), digest);
    }
}

#[test]
fn refuses_jfif_beyond_sixteen_bits() {
    let data = include_bytes!("../data/adobe-no-jfif.jpg");
    let plan = EditPlan::from([Edit::set(
        TagSelector::qualified(Group::Jfif, "XResolution"),
        70000u32,
    )]);
    let error = rewrite(
        &mut Cursor::new(data.as_slice()),
        &mut Vec::new(),
        &plan,
        &WriteOptions::default(),
    )
    .unwrap_err();
    assert!(matches!(error, Error::InvalidValue { .. }));
}

// Writer.jpg with an Adobe APP14 segment and no JFIF APP0
#[test]
fn does_not_create_jfif_beside_adobe_app14() {
    let data = include_bytes!("../data/adobe-no-jfif.jpg");
    let plan = EditPlan::from([Edit::set(
        TagSelector::qualified(Group::Jfif, "XResolution"),
        200u32,
    )]);
    let mut out = Vec::new();
    let report = rewrite(
        &mut Cursor::new(data.as_slice()),
        &mut out,
        &plan,
        &WriteOptions::default(),
    )
    .unwrap();
    assert!(!report.changed());
    assert_eq!(
        report.warnings(),
        ["Not creating JFIF in JPEG with Adobe APP14"]
    );
    assert_eq!(out, data);
}
