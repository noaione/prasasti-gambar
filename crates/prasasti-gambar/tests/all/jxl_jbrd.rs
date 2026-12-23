//! JPEG XL files made from a JPEG, which keep what rebuilds it in `jbrd`.
//! `tools/mk_jbrd_fixtures.py` writes the fixtures: each `.jxl` is libjxl's
//! transcode of the `.jpg` beside it (jixel's for `jbrd-jixel`), so editing one must read like editing the
//! other. The edits here were checked with `djxl` to rebuild the same bytes as
//! the JPEG writer.

use std::io::Cursor;

use prasasti_gambar::{
    Edit, EditPlan, Error, Group, ReadOptions, TagSelector, WriteOptions, WriteReport, read_bytes,
    rewrite,
};

fn data(name: &str) -> Vec<u8> {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/");
    std::fs::read(format!("{dir}{name}")).unwrap()
}

fn write(source: &[u8], edits: &[Edit]) -> Result<(Vec<u8>, WriteReport), Error> {
    let mut output = Vec::new();
    let plan = edits.iter().cloned().collect::<EditPlan>();
    let report = rewrite(
        &mut Cursor::new(source),
        &mut output,
        &plan,
        &WriteOptions::default(),
    )?;
    Ok((output, report))
}

/// The warnings and the tags of the JPEG, in order: what differs between the two containers,
/// and the ICC profile, which is in the codestream, is left out.
fn jpeg_tags(file: &[u8]) -> Vec<(String, String)> {
    let metadata = read_bytes(file, &ReadOptions::default()).unwrap();
    let warnings = metadata.diagnostics().iter();
    let warnings = warnings.map(|d| ("warning".to_owned(), d.message.clone()));
    let tags = (metadata.tags().iter())
        .filter(|tag| {
            !matches!(
                tag.group(),
                Group::File | Group::Composite | Group::Jpeg2000 | Group::IccProfile
            ) || tag.name() == "Comment"
        })
        .map(|tag| {
            (
                format!("{:?}:{}", tag.group(), tag.name()),
                tag.value().to_string(),
            )
        });
    warnings.chain(tags).collect()
}

fn value(file: &[u8], name: &str) -> Option<String> {
    let metadata = read_bytes(file, &ReadOptions::default()).unwrap();
    let tag = metadata.get(&TagSelector::named(name));
    tag.map(|tag| tag.display_value())
}

fn artist() -> Edit {
    Edit::set(TagSelector::qualified(Group::Ifd0, "Artist"), "me")
}

fn drop_reconstruction() -> Edit {
    Edit::remove(TagSelector::named("JPEGReconstructionData"))
}

#[test]
fn reads_the_metadata_of_the_jpeg() {
    for name in ["jbrd-mpf", "jbrd-afcp", "jbrd-jixel"] {
        let jxl = data(&format!("{name}.jxl"));
        assert_eq!(
            value(&jxl, "JPEGReconstructionData").as_deref(),
            Some("Exists")
        );
        assert_eq!(
            jpeg_tags(&jxl),
            jpeg_tags(&data(&format!("{name}.jpg"))),
            "{name}"
        );
    }
}

#[test]
fn edits_like_the_jpeg() {
    // includes the offsets MPF and AFCP keep into the trailer, and new EXIF
    for name in ["jbrd-mpf", "jbrd-afcp", "jbrd-jixel"] {
        for edit in [
            artist(),
            Edit::set(TagSelector::qualified(Group::Xmp, "Subject"), "kw"),
            Edit::set(TagSelector::qualified(Group::Iptc, "Keywords"), "kw"),
            Edit::ClearAll,
        ] {
            let edits = [edit];
            let (jxl, jxl_report) = write(&data(&format!("{name}.jxl")), &edits).unwrap();
            let (jpg, jpg_report) = write(&data(&format!("{name}.jpg")), &edits).unwrap();
            assert_eq!(jxl_report.outcomes(), jpg_report.outcomes());
            assert_eq!(jpeg_tags(&jxl), jpeg_tags(&jpg), "{name} {edits:?}");
            assert_eq!(
                value(&jxl, "JPEGReconstructionData").as_deref(),
                Some("Exists")
            );
        }
    }
}

/// ExifTool 13.70 corrupts the file when an edit changes nothing.
#[test]
fn copies_the_file_when_nothing_changes() {
    let source = data("jbrd-mpf.jxl");
    let absent = Edit::remove(TagSelector::qualified(Group::Xmp, "Creator"));
    let (output, report) = write(&source, &[absent]).unwrap();
    assert!(!report.changed());
    assert_eq!(output, source);
}

/// ExifTool 13.70 loses the new tag when there was no EXIF box.
#[test]
fn removes_the_reconstruction_data_and_still_edits() {
    let (output, report) =
        write(&data("jbrd-afcp.jxl"), &[drop_reconstruction(), artist()]).unwrap();
    assert_eq!(value(&output, "Artist").as_deref(), Some("me"));
    assert_eq!(value(&output, "JPEGReconstructionData"), None);
    assert_eq!(value(&output, "ImageWidth").as_deref(), Some("8"));
    // IPTC and comments have no place in a plain JPEG XL file
    assert_eq!(
        report.warnings(),
        ["Removed comments, APP segments or a trailer that only the JPEG had"]
    );
}

#[test]
fn moves_extended_xmp_to_the_xmp_box_when_removing_the_data() {
    let (output, _) = write(&data("jbrd-mpf.jxl"), &[drop_reconstruction()]).unwrap();
    assert_eq!(value(&output, "Format").as_deref(), Some("image/jpeg"));
    assert_eq!(value(&output, "Source").as_deref(), Some("extended"));
    assert_eq!(value(&output, "HasExtendedXMP"), None);
}

/// ExifTool 13.70 never stops reading a `jbrd` box that ends early.
#[test]
fn rejects_truncated_reconstruction_data() {
    let mut source = data("jbrd-afcp.jxl");
    let at = source.windows(4).position(|w| w == b"jbrd").unwrap() - 4;
    let size = u32::from_be_bytes(source[at..at + 4].try_into().unwrap()) as usize;
    source.splice(at..at + size, *b"\0\0\0\x09jbrd\0");
    let metadata = read_bytes(&source, &ReadOptions::default()).unwrap();
    assert_eq!(
        metadata.diagnostics()[0].message,
        "invalid container: damaged JPEG reconstruction data"
    );
    assert!(matches!(
        write(&source, &[artist()]),
        Err(Error::InvalidContainer(_))
    ));
    // removing it is the way out
    let (output, _) = write(&source, &[drop_reconstruction(), artist()]).unwrap();
    assert_eq!(value(&output, "Artist").as_deref(), Some("me"));
}

/// The boxes of a JPEG XL file, a compressed one by the type it holds.
fn boxes(file: &[u8]) -> Vec<String> {
    let mut at = 0;
    let mut kinds = Vec::new();
    while at < file.len() {
        let size = u32::from_be_bytes(file[at..at + 4].try_into().unwrap()) as usize;
        let mut kind = &file[at + 4..at + 8];
        if kind == b"brob" {
            kind = &file[at + 8..at + 12];
        }
        kinds.push(String::from_utf8_lossy(kind).into_owned());
        at += size;
    }
    kinds
}

/// jixel writes the XMP box after the image, and the gain map in `jhgm`.
#[test]
fn clears_a_jixel_transcode_with_a_gain_map() {
    let source = data("jbrd-jixel.jxl");
    assert_eq!(boxes(&source).last().unwrap(), "xml ");
    let (kept, report) = write(&source, &[Edit::ClearAll]).unwrap();
    assert!(report.changed());
    assert!(value(&kept, "Artist").is_none());
    assert!(boxes(&kept).contains(&"jhgm".to_owned()));
    // a second clearing has nothing left to take
    let (again, report) = write(&kept, &[Edit::ClearAll]).unwrap();
    assert!(!report.changed());
    assert_eq!(again, kept);

    let mut options = WriteOptions::default();
    options.remove_gain_maps = true;
    for reconstruction in [vec![], vec![drop_reconstruction()]] {
        let plan = [reconstruction, vec![Edit::ClearAll]].concat();
        let mut output = Vec::new();
        let plan = plan.into_iter().collect::<EditPlan>();
        rewrite(&mut Cursor::new(&source), &mut output, &plan, &options).unwrap();
        assert!(!boxes(&output).contains(&"jhgm".to_owned()));
    }
}

#[test]
fn clearing_a_bare_codestream_leaves_it() {
    // the codestream is not read to clear it
    let mut source = [0; 32];
    source[..2].copy_from_slice(&[0xff, 0x0a]);
    let remove = Edit::remove(TagSelector::named("Artist"));
    let (output, report) = write(&source, &[remove, Edit::ClearAll]).unwrap();
    assert_eq!(output, source);
    assert!(!report.changed());
    // adding still needs the container
    assert!(matches!(
        write(&source, &[artist()]),
        Err(Error::UnsafeRewrite(_))
    ));
}
