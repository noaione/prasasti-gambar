//! Standalone MIE files created from nothing, checked against the digests
//! of ExifTool 13.64's `-o new.mie` outputs for the same tags.

use md5::{Digest, Md5};

use prasasti_gambar::{
    Edit, EditPlan, Group, ReadOptions, SidecarFormat, TagSelector, WriteOptions,
    create_sidecar_as, read_bytes,
};

fn md5_hex(bytes: &[u8]) -> String {
    Md5::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn create(edits: Vec<Edit>) -> (Vec<u8>, bool) {
    let mut options = WriteOptions::default();
    options.xmp_toolkit = Some("Image::ExifTool 13.64".into());
    let mut out = Vec::new();
    let report = create_sidecar_as(
        SidecarFormat::Mie,
        &mut out,
        &edits.into_iter().collect::<EditPlan>(),
        &options,
    )
    .unwrap();
    (out, report.changed())
}

#[test]
fn creates_mie_like_the_reference() {
    let set =
        |group, name: &str, value: &str| Edit::set(TagSelector::qualified(group, name), value);
    for (edits, digest) in [
        (
            vec![set(Group::Mie, "Title", "Mine")],
            "b00dbc79d62e58527e4961f1838ce80a",
        ),
        (
            vec![set(Group::Xmp, "Title", "T")],
            "1d196e9e9f54c3858f9be7b66b147b76",
        ),
        (
            vec![set(Group::Ifd0, "Artist", "Me")],
            "01116db42ea154f74133354777abccb5",
        ),
        (
            vec![
                set(Group::Mie, "Title", "Mine"),
                set(Group::Iptc, "City", "C"),
                Edit::set(TagSelector::named("ISO"), 200u32),
                set(Group::Xmp, "Title", "T"),
            ],
            "3acb0c056e9b5ecb4830ce783d941788",
        ),
    ] {
        let (out, changed) = create(edits);
        assert!(changed);
        assert_eq!(md5_hex(&out), digest);
        let metadata = read_bytes(&out, &ReadOptions::default()).unwrap();
        let file_type = metadata
            .get(&TagSelector::qualified(Group::File, "FileType"))
            .unwrap();
        assert_eq!(file_type.display_value(), "MIE");
    }
}

#[test]
fn creates_nothing_without_a_writable_tag() {
    // the reference: "Nothing to write"
    let (out, changed) = create(vec![Edit::set(
        TagSelector::qualified(Group::Mie, "Artist"),
        "Me",
    )]);
    assert!(!changed);
    assert!(out.is_empty());
}
