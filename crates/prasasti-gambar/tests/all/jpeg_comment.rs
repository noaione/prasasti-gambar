//! Writing JPEG comments, checked against ExifTool 13.70.

use std::io::Cursor;

use prasasti_gambar::{Edit, EditPlan, Error, Group, TagSelector, WriteOptions, rewrite};

fn segment(marker: u8, data: &[u8]) -> Vec<u8> {
    let mut out = vec![0xff, marker];
    out.extend((data.len() as u16 + 2).to_be_bytes());
    out.extend(data);
    out
}

/// SOI, the segments, then a token scan.
fn jpeg(segments: &[Vec<u8>]) -> Vec<u8> {
    let mut out = vec![0xff, 0xd8];
    out.extend(segments.concat());
    out.extend(segment(0xda, b"\x01\x01\0\0\x3f\0"));
    out.extend(b"\x12\x34\xff\xd9");
    out
}

fn write(source: &[u8], edit: Edit) -> Result<Vec<u8>, Error> {
    let plan = [edit].into_iter().collect::<EditPlan>();
    let mut output = Vec::new();
    rewrite(
        &mut Cursor::new(source),
        &mut output,
        &plan,
        &WriteOptions::default(),
    )?;
    Ok(output)
}

fn set(text: &str) -> Edit {
    Edit::Set(TagSelector::named("Comment"), text.into())
}

fn app() -> Vec<u8> {
    segment(0xe0, b"JFIF\0\x01\x02\0\0\x01\0\x01\0\0")
}

fn table() -> Vec<u8> {
    segment(0xdb, &[0; 65])
}

fn comment(text: &[u8]) -> Vec<u8> {
    segment(0xfe, text)
}

#[test]
fn takes_the_place_of_every_old_comment() {
    let source = jpeg(&[app(), table(), comment(b"one"), comment(b"two")]);
    assert_eq!(
        write(&source, set("new")).unwrap(),
        jpeg(&[app(), table(), comment(b"new")])
    );
}

#[test]
fn follows_the_app_segments_when_new() {
    let source = jpeg(&[app(), table()]);
    assert_eq!(
        write(&source, set("new")).unwrap(),
        jpeg(&[app(), comment(b"new"), table()])
    );
}

#[test]
fn removes_every_comment() {
    let source = jpeg(&[app(), comment(b"one"), table(), comment(b"two")]);
    let remove = Edit::Remove(TagSelector::qualified(Group::File, "Comment"));
    assert_eq!(write(&source, remove).unwrap(), jpeg(&[app(), table()]));
}

#[test]
fn splits_a_long_comment() {
    let text = "a".repeat(70000);
    let (first, rest) = text.as_bytes().split_at(65533);
    let source = jpeg(&[table()]);
    assert_eq!(
        write(&source, set(&text)).unwrap(),
        jpeg(&[comment(first), comment(rest), table()])
    );
}

#[test]
fn takes_only_a_string() {
    let edit = Edit::Set(TagSelector::named("Comment"), 7u32.into());
    assert!(matches!(
        write(&jpeg(&[table()]), edit),
        Err(Error::InvalidValue { .. })
    ));
}
