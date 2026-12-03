use std::io::Cursor;

use metagambar::{
    Edit, EditOutcome, EditPlan, Error, Group, ReadOptions, TagSelector, Value, WriteOptions,
    create_sidecar, read_bytes, rewrite,
};

// written by the reference: `-XMP:Title=x -Subject=a -Make=Canon new.xmp`
const CREATED: &[u8] = include_bytes!("data/created.xmp");

fn options() -> WriteOptions {
    let mut options = WriteOptions::default();
    options.xmp_toolkit = Some("Image::ExifTool 13.64".into());
    options
}

#[test]
fn creates_the_same_sidecar_as_the_reference() {
    let plan = EditPlan::from([
        Edit::set(TagSelector::qualified(Group::Xmp, "Title"), "x"),
        Edit::set(TagSelector::named("Subject"), "a"),
        Edit::set(TagSelector::named("Make"), "Canon"),
    ]);
    let mut created = Vec::new();
    let report = create_sidecar(&mut created, &plan, &options()).unwrap();
    assert_eq!(report.outcomes(), &[EditOutcome::Applied; 3]);
    assert_eq!(
        String::from_utf8_lossy(&created),
        String::from_utf8_lossy(CREATED)
    );
}

#[test]
fn reads_and_rewrites_a_sidecar() {
    let info = read_bytes(CREATED, &ReadOptions::default()).unwrap();
    let file_type = info.get(&TagSelector::named("FileType")).unwrap();
    assert_eq!(file_type.value(), &Value::from("XMP"));
    assert_eq!(
        info.get(&TagSelector::named("Make")).unwrap().location(),
        "XMP-tiff"
    );

    // removing a tag that is not there copies the file
    let plan = EditPlan::from([Edit::remove(TagSelector::named("Headline"))]);
    let mut copy = Vec::new();
    let report = rewrite(&mut Cursor::new(CREATED), &mut copy, &plan, &options()).unwrap();
    assert_eq!(report.outcomes(), &[EditOutcome::Absent]);
    assert_eq!(copy, CREATED);

    // the last tag gone still leaves a packet
    let plan = EditPlan::from([
        Edit::remove(TagSelector::named("Title")),
        Edit::remove(TagSelector::named("Subject")),
        Edit::remove(TagSelector::named("Make")),
    ]);
    let mut empty = Vec::new();
    rewrite(&mut Cursor::new(CREATED), &mut empty, &plan, &options()).unwrap();
    let text = String::from_utf8(empty).unwrap();
    assert!(text.contains("<rdf:RDF") && text.ends_with("<?xpacket end='w'?>"));
}

#[test]
fn rejects_other_files() {
    let result = read_bytes(b"GIF89a", &ReadOptions::default());
    assert!(matches!(result, Err(Error::UnsupportedFormat)));
}
