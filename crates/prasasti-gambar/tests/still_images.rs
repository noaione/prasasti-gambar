use std::io::Cursor;

use md5::{Digest, Md5};

use metagambar::{Edit, EditPlan, Group, TagSelector, WriteOptions, read_bytes, rewrite};

#[test]
fn writes_exif_and_xmp_into_still_image_carrier_variants() {
    // Two 2x2 PNG frames, a 2x2 AVIF encoded with avifenc, and a simple
    // lossless WebP encoded with cwebp. The digests are of ExifTool 13.64
    // outputs for -EXIF:Artist=Frames -XMP:Title=Frames on each fixture.
    let artist = TagSelector::qualified(Group::Ifd0, "Artist");
    let title = TagSelector::qualified(Group::Xmp, "Title");
    let edits = EditPlan::from([
        Edit::set(artist.clone(), "Frames"),
        Edit::set(title.clone(), "Frames"),
    ]);
    let mut options = WriteOptions::default();
    options.xmp_toolkit = Some("Image::ExifTool 13.64".into());
    for (data, kind, digest) in [
        (
            include_bytes!("data/animated.png").as_slice(),
            "APNG",
            "f785df36c018f7dd10117fff197a9fa1",
        ),
        (
            include_bytes!("data/classic.avif").as_slice(),
            "AVIF",
            "72fdc5df155dc07a4c18d5f634031070",
        ),
        (
            include_bytes!("data/animated.webp").as_slice(),
            "Extended WEBP",
            "c7132fdc29a5d78fa0bdb672cdd5662e",
        ),
        (
            include_bytes!("data/simple.webp").as_slice(),
            "WEBP (lossless)",
            "834d2dd1d480f7b0076ebee4b4d64a8a",
        ),
        (
            include_bytes!("data/simple.flif").as_slice(),
            "FLIF",
            "dc05605126d0f6dbaa7b5e02b2005b4d",
        ),
    ] {
        let original = read_bytes(data, &Default::default()).unwrap();
        let file_type = TagSelector::named("FileType");
        assert_eq!(original.get(&file_type).unwrap().display_value(), kind);
        if kind == "Extended WEBP" {
            let loop_count = TagSelector::qualified(Group::Riff, "AnimationLoopCount");
            let duration = TagSelector::qualified(Group::Riff, "Duration");
            assert_eq!(original.get(&loop_count).unwrap().display_value(), "3");
            assert_eq!(original.get(&duration).unwrap().display_value(), "0.35 s");
        }
        let mut output = Vec::new();
        let report = rewrite(&mut Cursor::new(data), &mut output, &edits, &options).unwrap();
        assert!(report.changed(), "{kind}");
        let actual: String = Md5::digest(&output)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(actual, digest, "{kind}");
        let edited = read_bytes(&output, &Default::default()).unwrap();
        for selector in [&artist, &title] {
            assert_eq!(edited.get(selector).unwrap().display_value(), "Frames");
        }
        let mut second = Vec::new();
        if kind == "AVIF" {
            let plan = EditPlan::from([
                Edit::set(artist.clone(), "After"),
                Edit::remove(title.clone()),
            ]);
            rewrite(&mut Cursor::new(output), &mut second, &plan, &options).unwrap();
            let digest: String = Md5::digest(&second)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            assert_eq!(digest, "7a75f8550f56985dfc2d3053ca60c69d");
        } else if kind == "WEBP (lossless)" {
            let plan = EditPlan::from([Edit::ClearExif, Edit::remove(title.clone())]);
            rewrite(&mut Cursor::new(output), &mut second, &plan, &options).unwrap();
            assert_eq!(second, data);
        }
    }
}
