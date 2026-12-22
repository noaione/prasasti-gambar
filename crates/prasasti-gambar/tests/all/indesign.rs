//! InDesign documents built from ExifTool's InDesign.indd, checked against
//! what ExifTool 13.64 reads and writes for the same bytes.

use std::io::Cursor;

use md5::{Digest, Md5};

use prasasti_gambar::{
    Edit, EditPlan, Error, Group, ReadOptions, TagSelector, WriteOptions, read_bytes, rewrite,
};

fn document_file() -> &'static [u8] {
    fixture!("../../sandbox/exiftool-13.70/t/images/InDesign.indd")
}

fn md5_hex(bytes: &[u8]) -> String {
    Md5::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn title(data: &[u8]) -> Result<Vec<u8>, Error> {
    let mut options = WriteOptions::default();
    options.xmp_toolkit = Some("Image::ExifTool 13.64".into());
    let plan = EditPlan::from([Edit::set(TagSelector::qualified(Group::Xmp, "Title"), "T")]);
    let mut out = Vec::new();
    rewrite(&mut Cursor::new(data), &mut out, &plan, &options)?;
    Ok(out)
}

#[test]
fn names_a_document_without_the_document_tag_ind() {
    let mut data = document_file().to_vec();
    data[16..24].copy_from_slice(b"XXXXXXXX");
    let metadata = read_bytes(&data, &ReadOptions::default()).unwrap();
    let file_type = metadata
        .get(&TagSelector::qualified(Group::File, "FileType"))
        .unwrap();
    assert_eq!(file_type.display_value(), "IND");
    assert_eq!(
        md5_hex(&title(&data).unwrap()),
        "4c3538c473824020ba916c414f3ae67d"
    );
}

#[test]
fn drops_data_after_the_zero_padding() {
    let mut data = document_file().to_vec();
    data.push(1);
    data.extend([0; 31]);
    let metadata = read_bytes(&data, &ReadOptions::default()).unwrap();
    assert!(metadata.diagnostics().is_empty());
    assert_eq!(
        md5_hex(&title(&data).unwrap()),
        "c24da94da572f8f90071a28beb90a3cd"
    );
}

#[test]
fn warns_and_refuses_a_truncated_document() {
    let data = &document_file()[..5000];
    let metadata = read_bytes(data, &ReadOptions::default()).unwrap();
    let messages: Vec<_> = metadata
        .diagnostics()
        .iter()
        .map(|diagnostic| diagnostic.message.as_str())
        .collect();
    assert_eq!(messages, ["Unexpected end of file"]);
    assert!(matches!(
        title(data),
        Err(Error::UnsafeRewrite("Unexpected end of file"))
    ));
}
