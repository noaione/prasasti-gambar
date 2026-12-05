//! Nikon NX Studio (`.nksc`) and NX-D (`.nxd`) XMP sidecars, checked
//! against ExifTool 13.64. nikon.nxd is a minimal XMP packet declaring the
//! `http://ns.nikon.com/BASIC_PARAM/1.00/` namespace.

use std::io::Cursor;

use md5::{Digest, Md5};

use metagambar::{
    Edit, EditPlan, Group, ReadOptions, SidecarFormat, TagSelector, WriteOptions,
    create_sidecar_as, read_bytes, read_path, rewrite,
};

fn md5_hex(bytes: &[u8]) -> String {
    Md5::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn file_tags(metadata: &metagambar::Metadata) -> Vec<String> {
    metadata.tags()[..3]
        .iter()
        .map(|tag| tag.display_value())
        .collect()
}

fn options() -> WriteOptions {
    let mut options = WriteOptions::default();
    options.xmp_toolkit = Some("Image::ExifTool 13.64".into());
    options
}

#[test]
fn reads_nxd_by_its_namespace() {
    let data = include_bytes!("data/nikon.nxd");
    let metadata = read_bytes(data, &ReadOptions::default()).unwrap();
    assert_eq!(file_tags(&metadata), ["NXD", "nxd", "application/rdf+xml"]);
    let title = metadata
        .get(&TagSelector::qualified(Group::Xmp, "Title"))
        .unwrap();
    assert_eq!(title.display_value(), "Old");
}

#[test]
fn rewrites_nxd_content_like_an_xmp_file() {
    // the reference writes it under an .xmp name; it refuses only the .nxd
    // extension ("Can't write NXD files")
    let data = include_bytes!("data/nikon.nxd");
    let plan = EditPlan::from([Edit::set(
        TagSelector::qualified(Group::Xmp, "Title"),
        "New",
    )]);
    let mut out = Vec::new();
    let report = rewrite(
        &mut Cursor::new(data.as_slice()),
        &mut out,
        &plan,
        &options(),
    )
    .unwrap();
    assert!(report.changed());
    assert_eq!(md5_hex(&out), "5463d35aa2ea14547075c5f9c952ce55");
    let metadata = read_bytes(&out, &ReadOptions::default()).unwrap();
    assert_eq!(file_tags(&metadata)[0], "NXD");
}

#[test]
fn creates_and_names_an_nksc_sidecar() {
    // -o a.nksc -XMP:Title=T writes the same bytes as an XMP file
    let plan = EditPlan::from([Edit::set(TagSelector::qualified(Group::Xmp, "Title"), "T")]);
    let mut out = Vec::new();
    create_sidecar_as(SidecarFormat::Xmp, &mut out, &plan, &options()).unwrap();
    assert_eq!(md5_hex(&out), "33fd41ff4094aa0c4e46da85e32f9941");
    let folder = std::env::temp_dir().join(format!("metagambar-nksc-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("photo.nksc");
    std::fs::write(&path, &out).unwrap();
    let metadata = read_path(&path, &ReadOptions::default()).unwrap();
    assert_eq!(
        file_tags(&metadata),
        ["NKSC", "nksc", "application/x-nikon-nxstudio"]
    );
}
