use std::io::Cursor;

use prasasti_gambar::{Edit, EditPlan, Error, Group, TagSelector, Value, read_bytes, rewrite};

fn explicit_file() -> &'static [u8] {
    fixture!("../../sandbox/exiftool-13.70/t/images/DICOM.dcm")
}
fn acr_file() -> &'static [u8] {
    fixture!("tests/data/synthetic.acr")
}
fn implicit_file() -> &'static [u8] {
    fixture!("tests/data/implicit-le.dcm")
}
fn big_endian_file() -> &'static [u8] {
    fixture!("tests/data/explicit-be.dcm")
}
fn deflated_file() -> &'static [u8] {
    fixture!("tests/data/deflated.dcm")
}

#[test]
fn reads_dicom_transfer_syntaxes_and_acr_nema() {
    for (bytes, kind, rows, date) in [
        (explicit_file(), "DICOM", 256, "2001:03:16"),
        (implicit_file(), "DICOM", 2, "2026:12:06"),
        (big_endian_file(), "DICOM", 2, "2026:12:06"),
        (deflated_file(), "DICOM", 2, "2026:12:06"),
        (acr_file(), "ACR", 2, "2026:12:06"),
    ] {
        let metadata = read_bytes(bytes, &Default::default()).unwrap();
        assert!(metadata.diagnostics().is_empty());
        assert_eq!(
            metadata
                .get(&TagSelector::named("FileType"))
                .unwrap()
                .display_value(),
            kind
        );
        assert_eq!(
            metadata
                .get(&TagSelector::qualified(Group::Dicom, "Rows"))
                .unwrap()
                .value()
                .as_u64(),
            Some(rows)
        );
        assert_eq!(
            metadata
                .get(&TagSelector::qualified(Group::Dicom, "StudyDate"))
                .unwrap()
                .display_value(),
            date
        );
        if bytes == deflated_file() {
            assert_eq!(
                metadata
                    .get(&TagSelector::qualified(
                        Group::Dicom,
                        "ReferencedSOPInstanceUID"
                    ))
                    .unwrap()
                    .display_value(),
                "1.2.3"
            );
        }
        let edit = Edit::set(TagSelector::qualified(Group::Xmp, "Title"), "Medical Image");
        let mut staged = Vec::new();
        assert!(matches!(
            rewrite(
                &mut Cursor::new(bytes),
                &mut staged,
                &EditPlan::from([edit]),
                &Default::default()
            ),
            Err(Error::UnsafeRewrite("read-only raster image"))
        ));
        assert!(staged.is_empty());
    }
}

#[test]
fn bounds_pixel_extraction_and_reports_bad_element_length() {
    let pixel = TagSelector::qualified(Group::Dicom, "PixelData");
    let metadata = read_bytes(explicit_file(), &Default::default()).unwrap();
    assert_eq!(
        metadata
            .get(&pixel)
            .unwrap()
            .binary_value()
            .unwrap()
            .unwrap(),
        b"17468 28021 31085 20512 30825 27749 25632 29793 15969"
    );

    let mut data = implicit_file()[..implicit_file().len() - 4].to_vec();
    let size = data.len();
    data[size - 4..size].copy_from_slice(&2048u32.to_le_bytes());
    let corrupt = read_bytes(&data, &Default::default()).unwrap();
    assert_eq!(
        corrupt.diagnostics()[0].message,
        "Error reading DICOM file (corrupted?)"
    );

    data.resize(size + 2048, 0);
    let mut options = prasasti_gambar::ReadOptions::default();
    options.max_metadata_bytes = 512;
    let bounded = read_bytes(&data, &options).unwrap();
    assert_eq!(
        bounded.get(&pixel).unwrap().value(),
        &Value::from("Binary data 2048 bytes")
    );
    assert!(bounded.diagnostics().is_empty());
}
