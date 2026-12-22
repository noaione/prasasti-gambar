use std::io::Cursor;

use prasasti_gambar::{Edit, EditPlan, Error, Group, TagSelector, Value, read_bytes, rewrite};

const EXPLICIT: &[u8] = include_bytes!("../../../../sandbox/exiftool-13.70/t/images/DICOM.dcm");
const ACR: &[u8] = include_bytes!("../data/synthetic.acr");
const IMPLICIT: &[u8] = include_bytes!("../data/implicit-le.dcm");
const BIG_ENDIAN: &[u8] = include_bytes!("../data/explicit-be.dcm");
const DEFLATED: &[u8] = include_bytes!("../data/deflated.dcm");

#[test]
fn reads_dicom_transfer_syntaxes_and_acr_nema() {
    for (bytes, kind, rows, date) in [
        (EXPLICIT, "DICOM", 256, "2001:03:16"),
        (IMPLICIT, "DICOM", 2, "2026:12:06"),
        (BIG_ENDIAN, "DICOM", 2, "2026:12:06"),
        (DEFLATED, "DICOM", 2, "2026:12:06"),
        (ACR, "ACR", 2, "2026:12:06"),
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
        if bytes == DEFLATED {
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
    let metadata = read_bytes(EXPLICIT, &Default::default()).unwrap();
    assert_eq!(
        metadata
            .get(&pixel)
            .unwrap()
            .binary_value()
            .unwrap()
            .unwrap(),
        b"17468 28021 31085 20512 30825 27749 25632 29793 15969"
    );

    let mut data = IMPLICIT[..IMPLICIT.len() - 4].to_vec();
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
