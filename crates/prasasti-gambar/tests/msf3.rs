use std::io::Cursor;

use metagambar::{Edit, EditPlan, Error, Group, TagSelector, read_bytes, rewrite};

#[test]
fn reads_picture_sequence_and_rejects_edits_before_output() {
    // Two 64x64 AV1 frames encoded with FFmpeg and SVT-AV1. The ftyp major
    // brand and second word were changed from avis/0 to msf3/avis.
    let data = include_bytes!("data/picture-sequence.msf3");
    let image = read_bytes(data, &Default::default()).unwrap();
    for (group, name, value) in [
        ("File", "FileType", "AVIF"),
        ("QuickTime", "MajorBrand", "Multi-Sequence Format v3"),
        ("QuickTime", "Duration", "1.00 s"),
        ("Track1", "TrackHeaderVersion", "1"),
        ("Track1", "MediaTimeScale", "16384"),
        ("Track1", "OtherFormat", "av01"),
        ("Composite", "AvgBitrate", "432 bps"),
    ] {
        assert!(
            image.tags().iter().any(|tag| {
                tag.location() == group && tag.name() == name && tag.display_value() == value
            }),
            "{group}:{name}"
        );
    }
    let mut output = Vec::new();
    let result = rewrite(
        &mut Cursor::new(data),
        &mut output,
        &EditPlan::from([Edit::set(
            TagSelector::qualified(Group::Xmp, "Title"),
            "Sequence",
        )]),
        &Default::default(),
    );
    assert!(matches!(
        result,
        Err(Error::UnsafeRewrite("Can't currently write msf3 files"))
    ));
    assert!(output.is_empty());
    let report = rewrite(
        &mut Cursor::new(data),
        &mut output,
        &EditPlan::default(),
        &Default::default(),
    )
    .unwrap();
    assert!(!report.changed());
    assert_eq!(output, data);
}
