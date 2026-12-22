//! Content Credentials (C2PA) in IFD0 of a TIFF file, tag 0xcd41.

use std::io::Cursor;

use prasasti_gambar::{
    Edit, EditPlan, Group, ReadOptions, TagSelector, WriteOptions, read_bytes, rewrite,
};

const CLAIM: &[u8] = b"\"who\":\"me\"";

fn boxed(kind: &[u8], data: &[u8]) -> Vec<u8> {
    let mut out = (data.len() as u32 + 8).to_be_bytes().to_vec();
    out.extend(kind);
    out.extend(data);
    out
}

/// A one-pixel TIFF with a C2PA superbox.
fn tiff() -> Vec<u8> {
    let description = boxed(
        b"jumd",
        b"c2pa\x00\x11\x00\x10\x80\x00\x00\xaa\x00\x38\x9b\x71\x03c2pa\0",
    );
    let content = boxed(b"json", &[b"{".as_slice(), CLAIM, b"}"].concat());
    let jumbf = boxed(b"jumb", &[description, content].concat());
    let entries: [(u16, u16, u32, u32); 6] = [
        (0x0100, 3, 1, 1),
        (0x0101, 3, 1, 1),
        (0x0103, 3, 1, 1),
        (0x0111, 4, 1, 86),
        (0x0117, 4, 1, 2),
        (0xcd41, 7, jumbf.len() as u32, 88),
    ];
    let mut out = b"II*\0\x08\0\0\0".to_vec();
    out.extend((entries.len() as u16).to_le_bytes());
    for (tag, kind, count, value) in entries {
        out.extend(tag.to_le_bytes());
        out.extend(kind.to_le_bytes());
        out.extend(count.to_le_bytes());
        out.extend(value.to_le_bytes());
    }
    out.extend([0; 4]);
    out.extend(b"xx");
    out.extend(jumbf);
    out
}

fn after(edit: Edit) -> Vec<u8> {
    let plan = [edit].into_iter().collect::<EditPlan>();
    let mut output = Vec::new();
    rewrite(
        &mut Cursor::new(tiff()),
        &mut output,
        &plan,
        &WriteOptions::default(),
    )
    .unwrap();
    output
}

fn has_claim(data: &[u8]) -> bool {
    data.windows(CLAIM.len()).any(|window| window == CLAIM)
}

#[test]
fn reads_the_credentials() {
    let metadata = read_bytes(&tiff(), &ReadOptions::default()).unwrap();
    let label = TagSelector::qualified(Group::Jumbf, "JUMDLabel");
    assert!(metadata.get(&label).is_some());
}

#[test]
fn clearing_removes_the_bytes() {
    assert!(!has_claim(&after(Edit::ClearAll)));
    let selector = TagSelector::qualified(Group::Jumbf, "All");
    assert!(!has_claim(&after(Edit::Remove(selector))));
}

#[test]
fn other_edits_keep_them() {
    assert!(has_claim(&after(Edit::ClearExif)));
    let artist = Edit::Set(TagSelector::named("Artist"), "someone".into());
    assert!(has_claim(&after(artist)));
}
