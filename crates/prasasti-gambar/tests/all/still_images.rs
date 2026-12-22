use std::io::Cursor;

use md5::{Digest, Md5};

use prasasti_gambar::{
    Edit, EditPlan, Group, TagSelector, Value, WriteOptions, read_bytes, rewrite,
};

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
            include_bytes!("../data/animated.png").as_slice(),
            "APNG",
            "dea645d6bbe4149db1cd10c959fe3453",
        ),
        (
            include_bytes!("../data/classic.avif").as_slice(),
            "AVIF",
            "72fdc5df155dc07a4c18d5f634031070",
        ),
        (
            include_bytes!("../data/animated.webp").as_slice(),
            "Extended WEBP",
            "c7132fdc29a5d78fa0bdb672cdd5662e",
        ),
        (
            include_bytes!("../data/simple.webp").as_slice(),
            "WEBP (lossless)",
            "834d2dd1d480f7b0076ebee4b4d64a8a",
        ),
        (
            include_bytes!("../data/simple.flif").as_slice(),
            "FLIF",
            "3a18038815176628c9276d01f1a1bed4",
        ),
        (
            include_bytes!("../data/animated-rgba.flif").as_slice(),
            "FLIF",
            "9dde8901bcabc5333a8d407b5699b010",
        ),
        (
            include_bytes!("../data/animated-gray16.flif").as_slice(),
            "FLIF",
            "deb93edd622346b493e15ed868b02716",
        ),
        (
            include_bytes!("../data/simple.jng").as_slice(),
            "JNG",
            "90f51361c1647c8a9902b99e2bfa3680",
        ),
        (
            include_bytes!("../data/animated.mng").as_slice(),
            "MNG",
            "b0fccaf291520231911005fe35543d2e",
        ),
        (
            include_bytes!("../data/alpha.jng").as_slice(),
            "JNG",
            "a0ac07f05f300a94cbf9960931370600",
        ),
        (
            include_bytes!("../data/mixed-animation.mng").as_slice(),
            "MNG",
            "478e6e24bc15770ce1622539dc958bfc",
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
        let actual: String = Md5::digest(inflated(&output))
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(actual, digest, "{kind}");
        if matches!(kind, "JNG" | "MNG") {
            assert_eq!(image_chunks(&output), image_chunks(data));
        }
        if data == include_bytes!("../data/mixed-animation.mng") {
            assert_eq!(
                report.warnings(),
                ["[minor] Text/EXIF chunk(s) found after MNG IDAT (can't be moved)"]
            );
        }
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

#[test]
fn reads_animated_flif_headers() {
    for (source, format, frames, depth) in [
        (
            include_bytes!("../data/animated-rgba.flif").as_slice(),
            "RGBA Animation (interlaced)",
            "3",
            "8",
        ),
        (
            include_bytes!("../data/animated-gray16.flif").as_slice(),
            "Grayscale Animation (non-interlaced)",
            "2",
            "16",
        ),
    ] {
        let info = read_bytes(source, &Default::default()).unwrap();
        for (name, value) in [
            ("ImageType", format),
            ("AnimationFrames", frames),
            ("BitDepth", depth),
        ] {
            let tag = info
                .get(&TagSelector::qualified(Group::File, name))
                .unwrap();
            assert_eq!(tag.display_value(), value);
        }
    }
}

#[test]
fn reads_later_legacy_raster_variants_and_refuses_edits() {
    let file_type = TagSelector::qualified(Group::File, "FileType");
    let artist = TagSelector::qualified(Group::Ifd0, "Artist");
    for (name, kind, group, tag, expected) in [
        (
            "wide-coordinates.wpg",
            "WPG",
            Group::File,
            "RecordsV2",
            "Start WPG, Comment x 2, End WPG",
        ),
        (
            "legacy-tube.psptube",
            "PSP",
            Group::Psp,
            "FileVersion",
            "3.1",
        ),
        (
            "color-embedded.bmp",
            "BMP",
            Group::IccProfile,
            "ProfileDescription",
            "sRGB built-in",
        ),
        (
            "color-linked.bmp",
            "BMP",
            Group::File,
            "LinkedProfileName",
            "display.icc",
        ),
        ("multiple-icons.ico", "ICO", Group::File, "ImageCount", "3"),
    ] {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data")
            .join(name);
        let metadata = prasasti_gambar::read_path(&path, &Default::default()).unwrap();
        assert!(metadata.diagnostics().is_empty(), "{name}");
        assert_eq!(metadata.get(&file_type).unwrap().display_value(), kind);
        assert_eq!(
            metadata
                .get(&TagSelector::qualified(group, tag))
                .unwrap()
                .display_value(),
            expected
        );
        if kind == "WPG" {
            let width = TagSelector::qualified(Group::File, "ImageWidthInches");
            let height = TagSelector::qualified(Group::File, "ImageHeightInches");
            assert_eq!(metadata.get(&width).unwrap().value().as_f64(), Some(3.0));
            assert_eq!(metadata.get(&height).unwrap().value().as_f64(), Some(2.0));
        } else if kind == "ICO" {
            for name in ["ImageWidth", "ImageHeight"] {
                let selector = TagSelector::qualified(Group::File, name);
                assert_eq!(
                    metadata
                        .select(&selector)
                        .map(|tag| tag.value().as_u64().unwrap())
                        .collect::<Vec<_>>(),
                    [16, 32, 256]
                );
            }
        }
        let mut output = Vec::new();
        let result = rewrite(
            &mut std::fs::File::open(path).unwrap(),
            &mut output,
            &EditPlan::from([Edit::set(artist.clone(), "Refused")]),
            &Default::default(),
        );
        assert!(matches!(
            result,
            Err(prasasti_gambar::Error::UnsafeRewrite(
                "read-only raster image"
            ))
        ));
        assert!(output.is_empty());
    }
}

fn image_chunks(mut bytes: &[u8]) -> Vec<&[u8]> {
    let mut payloads = Vec::new();
    bytes = &bytes[8..];
    while !bytes.is_empty() {
        let size = u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize;
        if matches!(
            &bytes[4..8],
            b"IHDR" | b"PLTE" | b"tRNS" | b"acTL" | b"fcTL" | b"IDAT" | b"fdAT" | b"JDAT" | b"JDAA"
        ) {
            payloads.push(&bytes[8..8 + size]);
        }
        bytes = &bytes[12 + size..];
    }
    assert!(!payloads.is_empty());
    payloads
}

#[test]
fn edits_partial_apng_frames_with_and_without_a_separate_poster() {
    let artist = TagSelector::qualified(Group::Ifd0, "Artist");
    let title = TagSelector::qualified(Group::Xmp, "Title");
    let create = EditPlan::from([
        Edit::set(artist.clone(), "Frames"),
        Edit::set(title.clone(), "Frames"),
    ]);
    let replace = EditPlan::from([
        Edit::set(artist.clone(), "After"),
        Edit::remove(title.clone()),
    ]);
    let no_op = EditPlan::from([Edit::remove(title.clone())]);
    let mut options = WriteOptions::default();
    options.xmp_toolkit = Some("Image::ExifTool 13.64".into());
    // Digests are whole ExifTool 13.64 output files with the same edits.
    for (data, frames, plays, created, replaced) in [
        (
            include_bytes!("../data/apng-partial.png").as_slice(),
            3,
            "3",
            "707ddb6540156c2396324531fbb20eb3",
            "e4623bf3ee42bcf4561abb15bfccbb0b",
        ),
        (
            include_bytes!("../data/apng-poster.png").as_slice(),
            2,
            "inf",
            "950fc345ea5c24ab18ffbead4b75b89b",
            "ada780c3a27e196d9d2b5f57f307b445",
        ),
    ] {
        let info = read_bytes(data, &Default::default()).unwrap();
        let tag = |name| info.get(&TagSelector::named(name)).unwrap();
        assert_eq!(tag("FileType").display_value(), "APNG");
        assert_eq!(tag("AnimationFrames").value().as_u64(), Some(frames));
        assert_eq!(tag("AnimationPlays").display_value(), plays);
        assert_eq!(
            info.diagnostics()[0].message,
            "[minor] Text/EXIF chunk(s) found after APNG IDAT (may be ignored by some readers)"
        );

        let mut input = data.to_vec();
        let late = ["[minor] Text/EXIF chunk(s) found after PNG IDAT (fixed)"];
        for (edits, expected, warnings, changed) in [
            (&create, created, late.as_slice(), true),
            (&replace, replaced, &[], true),
            (&no_op, replaced, &[], false),
        ] {
            let mut output = Vec::new();
            let report = rewrite(&mut Cursor::new(input), &mut output, edits, &options).unwrap();
            assert_eq!(report.changed(), changed);
            assert_eq!(report.warnings(), warnings);
            let digest: String = Md5::digest(&output)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            assert_eq!(digest, expected);
            assert_eq!(image_chunks(&output), image_chunks(data));
            input = output;
        }
    }
}

#[test]
fn adds_comment_xmp_and_icc_to_an_animated_gif() {
    use prasasti_gambar::Value;

    let original = include_bytes!("../data/animated.gif");
    let mut profile = vec![0; 132];
    profile[..4].copy_from_slice(&132u32.to_be_bytes());
    profile[12..24].copy_from_slice(b"mntrRGB XYZ ");
    profile[36..40].copy_from_slice(b"acsp");
    let title = TagSelector::qualified(Group::Xmp, "Title");
    let comment = TagSelector::qualified(Group::File, "Comment");
    let icc = TagSelector::named("ICC_Profile");
    let edits = EditPlan::from([
        Edit::set(comment.clone(), "Frames"),
        Edit::set(title.clone(), "Frames"),
        Edit::set(icc.clone(), Value::Bytes(profile)),
    ]);
    let mut options = WriteOptions::default();
    options.xmp_toolkit = Some("Image::ExifTool 13.64".into());
    let mut output = Vec::new();
    rewrite(&mut Cursor::new(original), &mut output, &edits, &options).unwrap();
    let digest: String = Md5::digest(inflated(&output))
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(digest, "e0095d53eb6c2a7a0375ab15aa1cbe48");
    assert!(
        output
            .windows(19)
            .any(|bytes| bytes == b"\x21\xff\x0bUnknown App\x03xyz\0")
    );

    let image = read_bytes(&output, &Default::default()).unwrap();
    for selector in [comment.clone(), title.clone()] {
        assert_eq!(image.get(&selector).unwrap().display_value(), "Frames");
    }
    for (name, value) in [
        ("FrameCount", "2"),
        ("AnimationIterations", "3"),
        ("Duration", "0.35 s"),
    ] {
        assert_eq!(
            image
                .get(&TagSelector::qualified(Group::Gif, name))
                .unwrap()
                .display_value(),
            value
        );
    }
    let edits = EditPlan::from([
        Edit::remove(comment),
        Edit::remove(title),
        Edit::remove(icc),
    ]);
    let mut reset = Vec::new();
    rewrite(&mut Cursor::new(output), &mut reset, &edits, &options).unwrap();
    assert_eq!(reset, original);
}

#[test]
fn upgrades_gif87a_with_a_local_palette_when_adding_a_comment() {
    let input = include_bytes!("../data/gif87a-local.gif");
    let comment = TagSelector::qualified(Group::File, "Comment");
    let mut output = Vec::new();
    rewrite(
        &mut Cursor::new(input),
        &mut output,
        &EditPlan::from([Edit::set(comment.clone(), "Updated")]),
        &Default::default(),
    )
    .unwrap();
    let digest: String = Md5::digest(&output)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(digest, "a44f4589ec6f0fdb3586318ce41e71f1");
    // The complete interlaced frame, including its local palette, follows the comment.
    assert!(output.ends_with(&input[13..]));
    let metadata = read_bytes(&output, &Default::default()).unwrap();
    assert_eq!(
        metadata
            .get(&TagSelector::named("GIFVersion"))
            .unwrap()
            .display_value(),
        "89a"
    );
    assert_eq!(metadata.get(&comment).unwrap().display_value(), "Updated");
}

#[test]
fn reads_and_preserves_interleaved_gif_application_extensions() {
    let input = include_bytes!("../data/gif-interleaved-extensions.gif");
    let info = read_bytes(input, &Default::default()).unwrap();
    let tag = |name| info.get(&TagSelector::qualified(Group::Gif, name)).unwrap();
    for (name, expected) in [
        ("Text", "Hello GIF"),
        ("MIDIControlVersion", "1"),
        ("SequenceNumber", "2"),
        ("MelodicPolyphony", "4"),
        ("PercussivePolyphony", "8"),
        ("ChannelUsage", "0x1234"),
        ("DelayTime", "0.25 s"),
        ("FrameCount", "2"),
        ("Duration", "0.35 s"),
    ] {
        assert_eq!(tag(name).display_value(), expected, "{name}");
    }
    assert_eq!(tag("ChannelUsage").value().as_u64(), Some(0x1234));
    let song = tag("MIDISong").binary_value().unwrap().unwrap();
    assert_eq!(
        song,
        b"MThd\0\0\0\x06\0\0\0\x01\0\x60MTrk\0\0\0\x04\0\xff\x2f\0"
    );
    let mut options = WriteOptions::default();
    options.xmp_toolkit = Some("Image::ExifTool 13.64".into());
    for (edit, expected) in [
        (
            Edit::set(TagSelector::qualified(Group::File, "Comment"), "Updated"),
            "7c9c8fe6a914c0d87d54de768b0e5379",
        ),
        (
            Edit::set(TagSelector::qualified(Group::Xmp, "Title"), "Layers"),
            "3a3e417075580060e273e750b10b70c8",
        ),
    ] {
        let mut output = Vec::new();
        rewrite(
            &mut Cursor::new(input),
            &mut output,
            &EditPlan::from([edit]),
            &options,
        )
        .unwrap();
        let digest: String = Md5::digest(&output)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(digest, expected);
    }
}

#[test]
fn reads_and_removes_jumbf_in_still_image_variants() {
    let mut options = prasasti_gambar::ReadOptions::default();
    options.extract_jumbf_blocks = true;
    let raw = TagSelector::qualified(Group::Jumbf, "JUMBF");
    let jpeg = read_bytes(include_bytes!("../data/app11-jumbf.jpg"), &options).unwrap();
    let expected = jpeg.get(&raw).unwrap().binary_value().unwrap();
    let gif = include_bytes!("../data/gif-jumbf.gif");
    let png = include_bytes!("../data/png-jumbf.png");
    let webp = include_bytes!("../data/webp-jumbf.webp");
    for input in [
        gif.as_slice(),
        include_bytes!("../data/svg-jumbf.svg"),
        png,
        webp,
    ] {
        let metadata = read_bytes(input, &options).unwrap();
        assert!(metadata.diagnostics().is_empty());
        assert_eq!(
            metadata.get(&raw).unwrap().binary_value().unwrap(),
            expected
        );
        for (name, path, value) in [
            ("Title", &[1, 1][..], "demo"),
            ("AuthorName", &[1, 2][..], "Ada"),
            ("ExampleDataType", &[1, 3][..], "text/plain, note.txt"),
        ] {
            let tag = metadata
                .get(&TagSelector::qualified(Group::Jumbf, name))
                .unwrap();
            assert_eq!(tag.document_path(), path);
            assert_eq!(tag.display_value(), value);
        }
    }

    let remove = EditPlan::from([Edit::remove(TagSelector::qualified(Group::Jumbf, "All"))]);
    let mut output = Vec::new();
    let report = rewrite(
        &mut Cursor::new(gif),
        &mut output,
        &remove,
        &Default::default(),
    )
    .unwrap();
    assert!(report.changed());
    let digest: String = Md5::digest(&output)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    // ExifTool 13.64 with -JUMBF:all=, including preservation of the other extensions.
    assert_eq!(digest, "6230e61d5ead69d6b7b47919cb555f88");
    let metadata = read_bytes(&output, &options).unwrap();
    assert!(
        !metadata
            .tags()
            .iter()
            .any(|tag| tag.group() == Group::Jumbf)
    );
    for (input, reference) in [
        (
            png.as_slice(),
            include_bytes!("../data/animated.png").as_slice(),
        ),
        (
            webp.as_slice(),
            include_bytes!("../data/animated.webp").as_slice(),
        ),
    ] {
        output.clear();
        let report = rewrite(
            &mut Cursor::new(input),
            &mut output,
            &remove,
            &Default::default(),
        )
        .unwrap();
        assert!(report.changed());
        assert_eq!(output, reference);
    }
}

#[test]
fn reads_jumbf_and_brob_boxes_in_jp2_and_jxl() {
    use std::io::Write;

    let mut read_options = prasasti_gambar::ReadOptions::default();
    read_options.extract_jumbf_blocks = true;
    let raw = TagSelector::qualified(Group::Jumbf, "JUMBF");
    let jpeg = read_bytes(include_bytes!("../data/app11-jumbf.jpg"), &read_options).unwrap();
    let jumb_box = jpeg.get(&raw).unwrap().binary_value().unwrap().unwrap();
    let make_box = |id: &[u8; 4], body: &[u8]| -> Vec<u8> {
        let mut out = u32::try_from(body.len() + 8)
            .unwrap()
            .to_be_bytes()
            .to_vec();
        out.extend_from_slice(id);
        out.extend_from_slice(body);
        out
    };

    let jp2 = include_bytes!("../data/resolution.jp2");
    let jxl = include_bytes!("../data/dup-xmp.jxl");
    for carrier in [
        [jp2.as_slice(), jumb_box].concat(),
        [jxl.as_slice(), jumb_box].concat(),
    ] {
        let metadata = read_bytes(&carrier, &read_options).unwrap();
        assert!(metadata.diagnostics().is_empty());
        assert!(metadata.get(&raw).is_none());
        for (name, path, value) in [
            ("Title", &[1, 1][..], "demo"),
            ("AuthorName", &[1, 2][..], "Ada"),
            ("ExampleDataType", &[1, 3][..], "text/plain, note.txt"),
        ] {
            let tag = metadata
                .get(&TagSelector::qualified(Group::Jumbf, name))
                .unwrap();
            assert_eq!(tag.document_path(), path);
            assert_eq!(tag.display_value(), value);
        }
    }

    // JUMBF nested inside jp2h gets Doc1, followed by a top-level box at Doc2.
    let mut jp2_nested = jp2[..12].to_vec();
    let mut pos = 12;
    while pos < jp2.len() {
        let size = u32::from_be_bytes(jp2[pos..pos + 4].try_into().unwrap()) as usize;
        if &jp2[pos + 4..pos + 8] == b"jp2h" {
            jp2_nested.extend(make_box(
                b"jp2h",
                &[&jp2[pos + 8..pos + size], jumb_box].concat(),
            ));
        } else {
            jp2_nested.extend_from_slice(&jp2[pos..pos + size]);
        }
        pos += size;
    }
    jp2_nested.extend_from_slice(jumb_box);
    let nested = read_bytes(&jp2_nested, &Default::default()).unwrap();
    assert_eq!(
        nested
            .select(&TagSelector::qualified(Group::Jumbf, "Title"))
            .map(|tag| (tag.document_path().to_vec(), tag.display_value()))
            .collect::<Vec<_>>(),
        [(vec![1, 1], "demo".into()), (vec![2, 1], "demo".into())]
    );

    // Brotli-compressed 'jumb' boxes allocate a document without emitting nested tags.
    let mut compressed = Vec::new();
    {
        let mut encoder = brotli::CompressorWriter::new(&mut compressed, 4096, 5, 20);
        encoder.write_all(jumb_box).unwrap();
    }
    let brob_jumb = make_box(b"brob", &[b"jumb".as_slice(), &compressed].concat());
    let brob_case = make_box(b"brob", &[b"JuMb".as_slice(), &compressed].concat());
    let brob_bad = make_box(b"brob", b"jumb\xff\xff\xff");

    for carrier in [
        [jxl.as_slice(), &brob_jumb, jumb_box].concat(),
        [jp2.as_slice(), &brob_jumb, jumb_box].concat(),
    ] {
        let metadata = read_bytes(&carrier, &Default::default()).unwrap();
        assert!(metadata.diagnostics().is_empty());
        let title = metadata
            .get(&TagSelector::qualified(Group::Jumbf, "Title"))
            .unwrap();
        assert_eq!(title.document_path(), [2, 1]);
        assert_eq!(title.display_value(), "demo");
    }

    let case_read = read_bytes(
        &[jxl.as_slice(), &brob_case, jumb_box].concat(),
        &Default::default(),
    )
    .unwrap();
    assert_eq!(
        case_read
            .diagnostics()
            .iter()
            .map(|item| item.message.as_str())
            .collect::<Vec<_>>(),
        ["Incorrect case for Brotli 'JuMb' data (should be 'jumb')"]
    );
    assert_eq!(
        case_read
            .get(&TagSelector::qualified(Group::Jumbf, "Title"))
            .unwrap()
            .document_path(),
        [2, 1]
    );

    let corrupt_read =
        read_bytes(&[jxl.as_slice(), &brob_bad].concat(), &Default::default()).unwrap();
    assert_eq!(
        corrupt_read
            .diagnostics()
            .iter()
            .map(|item| item.message.as_str())
            .collect::<Vec<_>>(),
        [
            "Error decoding 'jumb' brob box",
            "Try updating to IO::Uncompress::Brotli 0.004 or later",
        ]
    );

    // ExifTool leaves JUMBF boxes intact on -JUMBF:All= and preserves them during EXIF/XMP edits.
    let remove = EditPlan::from([Edit::remove(TagSelector::qualified(Group::Jumbf, "All"))]);
    for carrier in [
        [jp2.as_slice(), jumb_box].concat(),
        [jxl.as_slice(), jumb_box].concat(),
    ] {
        let mut output = Vec::new();
        let report = rewrite(
            &mut Cursor::new(&carrier),
            &mut output,
            &remove,
            &Default::default(),
        )
        .unwrap();
        assert!(!report.changed());
        assert_eq!(output, carrier);
    }

    let edits = EditPlan::from([
        Edit::set(TagSelector::qualified(Group::Ifd0, "Artist"), "Variant"),
        Edit::set(TagSelector::qualified(Group::Xmp, "Title"), "Variant"),
    ]);
    let mut write_options = WriteOptions::default();
    write_options.xmp_toolkit = Some("Image::ExifTool 13.64".into());
    for (carrier, expected) in [
        (
            [jp2.as_slice(), jumb_box].concat(),
            "afebe89dacd2c37f5384db86de2d4b3f",
        ),
        (
            [jxl.as_slice(), jumb_box].concat(),
            "6e5f9e7cf72f9df763b3620b2502ab78",
        ),
    ] {
        let mut output = Vec::new();
        let report = rewrite(
            &mut Cursor::new(&carrier),
            &mut output,
            &edits,
            &write_options,
        )
        .unwrap();
        assert!(report.changed());
        let digest: String = Md5::digest(&output)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(digest, expected);
    }
}

#[test]
fn rewrites_legacy_png_raw_profiles() {
    use prasasti_gambar::Value;

    let mut profile = vec![0; 132];
    profile[..4].copy_from_slice(&132u32.to_be_bytes());
    profile[12..24].copy_from_slice(b"scnrRGB XYZ ");
    profile[36..40].copy_from_slice(b"acsp");
    let artist = Edit::set(TagSelector::qualified(Group::Ifd0, "Artist"), "Frames");
    let title = Edit::set(TagSelector::qualified(Group::Xmp, "Title"), "Frames");
    let icc = Edit::set(TagSelector::named("ICC_Profile"), Value::Bytes(profile));
    let mut options = WriteOptions::default();
    options.xmp_toolkit = Some("Image::ExifTool 13.64".into());
    for (input, edit, expected) in [
        (
            include_bytes!("../data/raw-app1.png").as_slice(),
            artist.clone(),
            "2dbcac3a642f4f85ec355917ba42b045",
        ),
        (
            include_bytes!("../data/raw-exif.png").as_slice(),
            artist,
            "49bb8dc72f25d3417fb116c89fdadab1",
        ),
        (
            include_bytes!("../data/raw-xmp.png").as_slice(),
            title,
            "c6569709b30c80d12dd68a138677b001",
        ),
        (
            include_bytes!("../data/raw-icm.png").as_slice(),
            icc,
            "d3619f3b4257663970048cac392aa6ca",
        ),
        // without a group: PNG text first, then the XMP copy in the raw profile
        (
            include_bytes!("../data/raw-xmp.png").as_slice(),
            Edit::set(TagSelector::named("Make"), "Nikon"),
            "17e17ae3f7262ce552c2e45890732c62",
        ),
    ] {
        let mut output = Vec::new();
        let report = rewrite(
            &mut Cursor::new(input),
            &mut output,
            &EditPlan::from([edit]),
            &options,
        )
        .unwrap();
        assert!(report.changed());
        let digest: String = Md5::digest(inflated(&output))
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(digest, expected);
        assert_eq!(image_chunks(&output), image_chunks(input));
    }

    let input = include_bytes!("../data/raw-exif.png");
    let mut output = Vec::new();
    let report = rewrite(
        &mut Cursor::new(input),
        &mut output,
        &EditPlan::from([Edit::ClearExif]),
        &options,
    )
    .unwrap();
    assert!(!report.changed());
    assert_eq!(output, input);
}

#[test]
fn edits_each_repeated_png_metadata_chunk() {
    // two chunks of one family; the expected files are ExifTool 13.64's
    // output, which edits each chunk on its own
    let mut options = WriteOptions::default();
    options.xmp_toolkit = Some("Image::ExifTool 13.64".into());
    let city = TagSelector::qualified(Group::Iptc, "City");
    for (input, edit, expected) in [
        (
            include_bytes!("../data/dup-xmp.png").as_slice(),
            Edit::set(TagSelector::qualified(Group::Xmp, "Title"), "new"),
            include_bytes!("../data/dup-xmp-title.png").as_slice(),
        ),
        (
            include_bytes!("../data/dup-exif.png").as_slice(),
            Edit::ClearExif,
            include_bytes!("../data/dup-exif-cleared.png").as_slice(),
        ),
        (
            include_bytes!("../data/dup-iptc.png").as_slice(),
            Edit::set(city, "new"),
            include_bytes!("../data/dup-iptc-city.png").as_slice(),
        ),
        (
            include_bytes!("../data/dup-icc.png").as_slice(),
            Edit::remove(TagSelector::named("ICC_Profile")),
            include_bytes!("../data/dup-icc-removed.png").as_slice(),
        ),
    ] {
        let mut output = Vec::new();
        rewrite(
            &mut Cursor::new(input),
            &mut output,
            &EditPlan::from([edit]),
            &options,
        )
        .unwrap();
        assert_eq!(inflated(&output), inflated(expected));
    }

    // the reference fails on any other edit of repeated EXIF
    let edit = Edit::set(TagSelector::named("Artist"), "new");
    let result = rewrite(
        &mut Cursor::new(include_bytes!("../data/dup-exif.png")),
        &mut Vec::new(),
        &EditPlan::from([edit]),
        &options,
    );
    assert!(matches!(
        result,
        Err(prasasti_gambar::Error::UnsafeRewrite(_))
    ));
}

#[test]
fn writes_native_png_density_color_and_timestamp() {
    use prasasti_gambar::Value;

    let source = include_bytes!("../data/animated.png");
    let png = |name| TagSelector::qualified(Group::Png, name);
    let density = png("PixelsPerUnitX");
    let time = png("ModifyDate");
    let gamma = png("Gamma");
    let srgb = png("SRGBRendering");
    let edits = EditPlan::from([
        Edit::set(density.clone(), 3200),
        Edit::set(time.clone(), "2024:01:02 03:04:05"),
        Edit::set(gamma.clone(), Value::Float(2.2)),
        Edit::set(srgb.clone(), 1),
        Edit::set(png("Comment"), "Changed"),
    ]);
    let mut out = Vec::new();
    rewrite(
        &mut Cursor::new(source),
        &mut out,
        &edits,
        &Default::default(),
    )
    .unwrap();
    assert_eq!(
        Md5::digest(inflated(&out))
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>(),
        "bee1d12c072a1e3a6240ef40ec6474bf"
    );
    assert_eq!(image_chunks(source), image_chunks(&out));
    let info = read_bytes(&out, &Default::default()).unwrap();
    for (selector, value) in [
        (density, "3200"),
        (png("PixelsPerUnitY"), "2834"),
        (png("PixelUnits"), "meters"),
        (time, "2024:01:02 03:04:05"),
        (gamma.clone(), "2.2"),
        (srgb.clone(), "Relative Colorimetric"),
    ] {
        assert_eq!(info.get(&selector).unwrap().display_value(), value);
    }

    let mut profile = vec![0; 132];
    profile[..4].copy_from_slice(&132u32.to_be_bytes());
    profile[12..24].copy_from_slice(b"mntrRGB XYZ ");
    profile[36..40].copy_from_slice(b"acsp");
    let edits = EditPlan::from([
        Edit::set(TagSelector::named("ICC_Profile"), Value::Bytes(profile)),
        Edit::set(png("ProfileName"), "MyICC"),
        Edit::set(gamma, Value::Float(2.2)),
        Edit::set(srgb, 1),
    ]);
    out.clear();
    rewrite(
        &mut Cursor::new(source),
        &mut out,
        &edits,
        &Default::default(),
    )
    .unwrap();
    assert_eq!(
        Md5::digest(inflated(&out))
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>(),
        "8e080425d58a6093f3bc467cb392a2a2"
    );
}

#[test]
fn reads_jpeg_2000_capture_and_display_resolution_boxes() {
    let info = read_bytes(
        include_bytes!("../data/resolution.jp2"),
        &Default::default(),
    )
    .unwrap();
    for (name, value) in [
        ("CaptureYResolution", "150"),
        ("CaptureXResolution", "300"),
        ("CaptureYResolutionUnit", "mm"),
        ("CaptureXResolutionUnit", "100 m"),
        ("DisplayYResolution", "72"),
        ("DisplayXResolution", "96"),
        ("DisplayYResolutionUnit", "m"),
        ("DisplayXResolutionUnit", "um"),
    ] {
        let selector = TagSelector::qualified(Group::Jpeg2000, name);
        assert_eq!(info.get(&selector).unwrap().display_value(), value);
    }
}

#[test]
fn edits_jpeg_xl_without_changing_codestream_fragments() {
    let source = include_bytes!("../data/split.jxl");
    let mut options = WriteOptions::default();
    options.xmp_toolkit = Some("Image::ExifTool 13.64".into());
    let artist = TagSelector::qualified(Group::Ifd0, "Artist");
    let title = TagSelector::qualified(Group::Xmp, "Title");
    let edits = EditPlan::from([Edit::set(artist, "Frames"), Edit::set(title, "Frames")]);
    let mut output = Vec::new();
    let original = read_bytes(source, &Default::default()).unwrap();
    assert!(original.get(&TagSelector::named("ImageWidth")).is_some());
    rewrite(&mut Cursor::new(source), &mut output, &edits, &options).unwrap();
    assert_eq!(
        Md5::digest(inflated(&output))
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>(),
        "4ddc0ead10e7195ed37166e19130d303"
    );
    assert_eq!(&output[..source.len()], source.as_slice());
}

#[test]
fn edits_avif_grid_metadata_and_preserves_every_tile() {
    check_avif_media(
        include_bytes!("../data/grid.avif"),
        "d3a6bb15ea6480877f084640586e8e6c",
        [128, 128],
    );
}

#[test]
fn reads_content_light_and_preserves_hdr_avif_media() {
    let input = include_bytes!("../data/hdr.avif");
    let image = read_bytes(input, &Default::default()).unwrap();
    for (name, value) in [
        ("MaxContentLightLevel", "1000"),
        ("MaxPicAverageLightLevel", "400"),
        ("ImagePixelDepth", "10 10 10"),
    ] {
        let tag = TagSelector::qualified(Group::QuickTime, name);
        assert_eq!(image.get(&tag).unwrap().display_value(), value);
    }
    check_avif_media(input, "9c245d2353119841c19f1235e1a171c0", [128, 128]);
}

#[test]
fn reads_hdr_avif_crop_and_pixel_aspect_ratio() {
    // avifenc --depth 10 --cicp 9/16/9 -r limited --clli 1000,250
    // --pasp 4,3 --crop 0,0,20,10 on a generated 24x16 RGBA image.
    let input = include_bytes!("../data/hdr-cropped.avif");
    let image = read_bytes(input, &Default::default()).unwrap();
    assert!(image.diagnostics().is_empty());
    for (name, value, display) in [
        ("PixelAspectRatio", "4 3", "4 3"),
        ("CleanAperture", "20 10 -2 -3", "20 10 -2 -3"),
        ("MaxContentLightLevel", "1000", "1000"),
        ("MaxPicAverageLightLevel", "250", "250"),
        (
            "TransferCharacteristics",
            "16",
            "SMPTE ST 2084, ITU BT.2100 PQ",
        ),
    ] {
        let tag = image
            .get(&TagSelector::qualified(Group::QuickTime, name))
            .unwrap();
        assert_eq!(tag.document_number(), None);
        assert_eq!(tag.display_value(), display);
        assert_eq!(tag.value().to_string(), value);
    }
    check_avif_media(input, "8fded4d305ed3e5452b6c2bbcf286877", [24, 16]);
}

#[test]
fn reads_separate_avif_metadata_and_edits_only_the_primary_image() {
    use std::io::Read;

    let artist = TagSelector::qualified(Group::Ifd0, "Artist");
    let title = TagSelector::qualified(Group::Xmp, "Title");
    let primary = TagSelector::qualified(Group::QuickTime, "PrimaryItemReference");
    let check = |data: &[u8], expected: &str| {
        let info = read_bytes(data, &Default::default()).unwrap();
        assert!(info.diagnostics().is_empty());
        assert_eq!(info.get(&primary).unwrap().value().as_u64(), Some(1));
        let extents = TagSelector::qualified(Group::QuickTime, "ImageSpatialExtent");
        assert_eq!(
            info.select(&extents)
                .map(|tag| (tag.document_number(), tag.display_value()))
                .collect::<Vec<_>>(),
            [
                (None, "24x16".into()),
                (Some(4), "8x4".into()),
                (Some(2), "18x10".into())
            ]
        );
        let alpha = TagSelector::qualified(Group::QuickTime, "AuxiliaryImageType");
        let alpha = info.get(&alpha).unwrap();
        assert_eq!(alpha.document_number(), Some(3));
        assert_eq!(
            alpha.display_value(),
            "urn:mpeg:mpegB:cicp:systems:auxiliary:alpha"
        );
        for (selector, document) in [(&artist, 1), (&title, 2)] {
            assert_eq!(info.get(selector).unwrap().display_value(), expected);
            assert_eq!(
                info.select(selector)
                    .map(|tag| (tag.document_number(), tag.display_value()))
                    .collect::<Vec<_>>(),
                [
                    (None, expected.into()),
                    (Some(document), "Secondary".into())
                ]
            );
        }
    };
    let edits = EditPlan::from([
        Edit::set(artist.clone(), "Edited"),
        Edit::set(title.clone(), "Edited"),
    ]);
    let mut options = WriteOptions::default();
    options.xmp_toolkit = Some("Image::ExifTool 13.64".into());
    for (source, compressed_xmp_offset, expected) in [
        (
            include_bytes!("../data/avif-multiple-images.avif").as_slice(),
            None,
            Some("11314f56a532aa800805b882d0706fad"),
        ),
        (
            include_bytes!("../data/avif-compressed-xmp.avif").as_slice(),
            Some((1214usize, 1510usize)),
            None,
        ),
    ] {
        check(source, "Primary");
        let mut output = Vec::new();
        let report = rewrite(&mut Cursor::new(source), &mut output, &edits, &options).unwrap();
        assert!(report.changed());
        check(&output, "Edited");

        // On the compressed XMP variant, inflate the zlib extent to verify the XMP payload
        // and confirm the media payload tail stays intact regardless of deflate encoder.
        if let Some((xmp_start, source_tail_start)) = compressed_xmp_offset {
            let mut decoder = flate2::read::ZlibDecoder::new(&output[xmp_start..]);
            let mut xmp = Vec::new();
            decoder.read_to_end(&mut xmp).unwrap();
            let compressed_end = xmp_start + decoder.total_in() as usize;
            assert!(
                std::str::from_utf8(&xmp).unwrap().contains("Edited"),
                "inflated XMP should carry edited value"
            );
            assert_eq!(&output[compressed_end..], &source[source_tail_start..]);
        }
        if let Some(expected_digest) = expected {
            let digest: String = Md5::digest(&output)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            assert_eq!(digest, expected_digest);
        }
    }
}

#[test]
fn keeps_unreadable_avif_xmp_while_editing_other_items() {
    let source = include_bytes!("../data/avif-compressed-xmp.avif");
    let mut invalid_zlib = source.to_vec();
    assert_eq!(invalid_zlib[1214], 0x78);
    invalid_zlib[1214] = 0;
    let mut unsupported = source.to_vec();
    let type_and_encoding = b"application/rdf+xml\0deflate\0";
    let at = source
        .windows(type_and_encoding.len())
        .position(|bytes| bytes == type_and_encoding)
        .unwrap();
    unsupported[at..at + type_and_encoding.len()]
        .copy_from_slice(b"application/rdf+xml\0gzip\0\0\0\0");

    let artist = TagSelector::qualified(Group::Ifd0, "Artist");
    let title = TagSelector::qualified(Group::Xmp, "Title");
    for (source, warning, digest) in [
        (
            &invalid_zlib,
            "Error inflating XMP metadata",
            "9530f37aca099f1614ad74f12d052584",
        ),
        (
            &unsupported,
            "Can't currently decode gzip encoded application/rdf+xml metadata",
            "ea1cf8ecf77752a4ddfc91cc8eb44b2c",
        ),
    ] {
        let check = |bytes: &[u8], expected_artist| {
            let info = read_bytes(bytes, &Default::default()).unwrap();
            assert_eq!(info.diagnostics()[0].message, warning);
            assert_eq!(info.get(&title).unwrap().display_value(), "Secondary");
            assert_eq!(info.get(&artist).unwrap().display_value(), expected_artist);
        };
        check(source, "Primary");
        let mut output = Vec::new();
        let edit = EditPlan::from([Edit::set(title.clone(), "New")]);
        let report = rewrite(
            &mut Cursor::new(source),
            &mut output,
            &edit,
            &Default::default(),
        )
        .unwrap();
        assert!(!report.changed());
        assert_eq!(report.warnings(), [warning]);
        assert_eq!(&output, source);

        output.clear();
        let edit = EditPlan::from([Edit::set(artist.clone(), "Changed")]);
        let report = rewrite(
            &mut Cursor::new(source),
            &mut output,
            &edit,
            &Default::default(),
        )
        .unwrap();
        assert!(report.changed());
        assert!(report.warnings().is_empty());
        assert_eq!(
            Md5::digest(&output)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>(),
            digest
        );
        check(&output, "Changed");
    }
}

#[test]
fn reads_heic_thumbnail_and_alpha_associations() {
    let source = include_bytes!("../data/heic-multiple-images.heic");
    let title = TagSelector::qualified(Group::Xmp, "Title");
    let artist = TagSelector::qualified(Group::Ifd0, "Artist");
    let info = read_bytes(source, &Default::default()).unwrap();
    assert!(info.diagnostics().is_empty());
    let aux = info
        .get(&TagSelector::qualified(
            Group::QuickTime,
            "AuxiliaryImageType",
        ))
        .unwrap();
    assert_eq!(aux.document_number(), Some(2));
    assert_eq!(aux.display_value(), "urn:mpeg:hevc:2015:auxid:1");

    let edits = EditPlan::from([
        Edit::set(artist, "Edited"),
        Edit::set(title.clone(), "Edited"),
    ]);
    let mut options = WriteOptions::default();
    options.xmp_toolkit = Some("Image::ExifTool 13.64".into());
    let mut output = Vec::new();
    rewrite(&mut Cursor::new(source), &mut output, &edits, &options).unwrap();
    let digest: String = Md5::digest(&output)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(digest, "3800c52a1938e0a8d2ccfd0d24b87553");
    assert_eq!(
        read_bytes(&output, &Default::default())
            .unwrap()
            .select(&title)
            .map(|tag| (tag.document_number(), tag.display_value()))
            .collect::<Vec<_>>(),
        [(None, "Edited".into()), (Some(1), "Secondary".into())]
    );
}

#[test]
fn edits_heic_with_exif_and_xmp_on_both_images() {
    let artist = TagSelector::qualified(Group::Ifd0, "Artist");
    let title = TagSelector::qualified(Group::Xmp, "Title");
    let check = |bytes: &[u8], primary: &str, collision: bool| {
        let info = read_bytes(bytes, &Default::default()).unwrap();
        let warnings: Vec<_> = info
            .diagnostics()
            .iter()
            .map(|diagnostic| diagnostic.message.as_str())
            .collect();
        if collision {
            assert_eq!(
                warnings,
                ["IFD0 pointer references previous EXIF directory"]
            );
        } else {
            assert!(warnings.is_empty());
        }
        assert_eq!(
            info.select(&TagSelector::named("ExifByteOrder"))
                .map(|tag| (tag.document_number(), tag.raw_value().to_string()))
                .collect::<Vec<_>>(),
            [(None, "MM".into()), (Some(1), "MM".into())]
        );
        for (selector, document) in [(&artist, 1), (&title, 2)] {
            let mut expected = vec![(None, primary.into())];
            if !collision || document != 1 {
                expected.push((Some(document), "Secondary".into()));
            }
            assert_eq!(
                info.select(selector)
                    .map(|tag| (tag.document_number(), tag.display_value()))
                    .collect::<Vec<_>>(),
                expected
            );
        }
    };
    let edits = EditPlan::from([
        Edit::set(artist.clone(), "Edited"),
        Edit::set(title.clone(), "Edited"),
    ]);
    let mut options = WriteOptions::default();
    options.xmp_toolkit = Some("Image::ExifTool 13.64".into());
    // Two generated images with EXIF and XMP. The second layout has an
    // ExifTool directory address collision before the edit relocates its items.
    for (source, collision, digest) in [
        (
            include_bytes!("../data/heic-multiple-exif.heic").as_slice(),
            false,
            "8ccc544dd0d1666eccee666864002291",
        ),
        (
            include_bytes!("../data/heic-exif-offset-collision.heic").as_slice(),
            true,
            "3b7e41eaefc8a4589553d8b71d86ed82",
        ),
    ] {
        check(source, "Primary", collision);
        let mut output = Vec::new();
        rewrite(&mut Cursor::new(source), &mut output, &edits, &options).unwrap();
        assert_eq!(
            Md5::digest(&output)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>(),
            digest
        );
        check(&output, "Edited", false);
    }
}

fn check_avif_media(source: &[u8], expected: &str, dimensions: [u64; 2]) {
    let before = read_bytes(source, &Default::default()).unwrap();
    let width = TagSelector::named("ImageWidth");
    let height = TagSelector::named("ImageHeight");
    for (selector, dimension) in [&width, &height].into_iter().zip(dimensions) {
        assert_eq!(
            before.get(selector).unwrap().value().as_u64(),
            Some(dimension)
        );
    }
    let artist = TagSelector::qualified(Group::Ifd0, "Artist");
    let title = TagSelector::qualified(Group::Xmp, "Title");
    let edits = EditPlan::from([
        Edit::set(artist.clone(), "Frames"),
        Edit::set(title.clone(), "Frames"),
    ]);
    let mut options = WriteOptions::default();
    options.xmp_toolkit = Some("Image::ExifTool 13.64".into());
    let mut out = Vec::new();
    rewrite(&mut Cursor::new(source), &mut out, &edits, &options).unwrap();
    assert_eq!(
        Md5::digest(inflated(&out))
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>(),
        expected
    );
    let after = read_bytes(&out, &Default::default()).unwrap();
    for selector in [&artist, &title] {
        assert_eq!(after.get(selector).unwrap().display_value(), "Frames");
    }
    let media_offset = TagSelector::named("MediaDataOffset");
    let find_media = |image: &prasasti_gambar::Metadata| {
        image.get(&media_offset).unwrap().value().as_u64().unwrap() as usize
    };
    let data = &source[find_media(&before)..];
    assert_eq!(&out[out.len() - data.len()..], data);
}

#[test]
fn reads_multipart_avif_xmp_and_matches_its_write_policy() {
    let source = include_bytes!("../data/multi-extent.avif");
    let artist = TagSelector::qualified(Group::Ifd0, "Artist");
    let title = TagSelector::qualified(Group::Xmp, "Title");
    let info = read_bytes(source, &Default::default()).unwrap();
    assert_eq!(info.get(&title).unwrap().display_value(), "Frames");

    let mut output = Vec::new();
    let edits = EditPlan::from([Edit::set(title.clone(), "More")]);
    let error = rewrite(
        &mut Cursor::new(source),
        &mut output,
        &edits,
        &Default::default(),
    )
    .unwrap_err();
    assert!(matches!(
        error,
        prasasti_gambar::Error::UnsafeRewrite("HEIF metadata item is not a single file extent")
    ));
    assert!(output.is_empty());

    let edits = EditPlan::from([Edit::set(artist.clone(), "More")]);
    rewrite(
        &mut Cursor::new(source),
        &mut output,
        &edits,
        &Default::default(),
    )
    .unwrap();
    assert_eq!(
        Md5::digest(inflated(&output))
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>(),
        "29d7013f8dc4a3495e3b3be94c42e31a"
    );
    let info = read_bytes(&output, &Default::default()).unwrap();
    assert_eq!(info.get(&artist).unwrap().display_value(), "More");
    assert_eq!(info.get(&title).unwrap().display_value(), "Frames");
}

#[test]
fn reads_quicktime_image_files_and_refuses_edits() {
    // a JPEG sample description, an ICC profile and the image atom; the values
    // are ExifTool 13.64's for the same file
    let data = include_bytes!("../data/simple.qtif");
    let info = read_bytes(data, &Default::default()).unwrap();
    for (name, value) in [
        ("CompressorID", "jpeg"),
        ("VendorID", "Apple"),
        ("SourceImageWidth", "8"),
        ("SourceImageHeight", "8"),
        ("XResolution", "72"),
        ("CompressorName", "Photo - JPEG"),
        ("BitDepth", "24"),
    ] {
        let selector = TagSelector::qualified(Group::QuickTime, name);
        assert_eq!(info.get(&selector).unwrap().display_value(), value);
    }
    let image = info
        .get(&TagSelector::named("ImageData"))
        .unwrap()
        .binary_value()
        .unwrap()
        .unwrap();
    assert_eq!(image.len(), 251);
    assert_eq!(
        info.get(&TagSelector::named("ProfileDescription"))
            .unwrap()
            .display_value(),
        "Nikon Adobe RGB 4.0.0.3000"
    );
    let edits = EditPlan::from([Edit::set(TagSelector::named("Artist"), "Blocked")]);
    let result = rewrite(
        &mut Cursor::new(data),
        &mut Vec::new(),
        &edits,
        &WriteOptions::default(),
    );
    assert!(matches!(
        result,
        Err(prasasti_gambar::Error::UnsafeRewrite(_))
    ));
}

#[test]
fn no_op_edits_match_the_reference_on_unsupported_families() {
    let options = WriteOptions::default();
    let unchanged = |data: &[u8], edit: Edit| {
        let mut output = Vec::new();
        let report = rewrite(
            &mut Cursor::new(data),
            &mut output,
            &EditPlan::from([edit]),
            &options,
        )
        .unwrap();
        assert!(!report.changed());
        assert_eq!(output, data);
        report
    };
    // deleting a tag the carrier cannot hold changes nothing, as in the reference
    let city = TagSelector::qualified(Group::Iptc, "City");
    unchanged(
        include_bytes!("../data/simple.webp"),
        Edit::remove(city.clone()),
    );
    // a JPEG XL profile is part of the codestream, which the reference leaves alone
    let profile = Value::Bytes(vec![0; 132]);
    unchanged(
        include_bytes!("../data/split.jxl"),
        Edit::set(TagSelector::named("ICC_Profile"), profile),
    );

    // text after the image data is reported even when nothing is written
    let source = include_bytes!("../data/animated.png");
    let end = source.len() - 12;
    let mut late = source[..end].to_vec();
    let body = b"tEXtComment\0late";
    late.extend(u32::try_from(body.len() - 4).unwrap().to_be_bytes());
    late.extend(body);
    late.extend(crc32fast::hash(body).to_be_bytes());
    late.extend(&source[end..]);
    let report = unchanged(&late, Edit::remove(city));
    assert_eq!(
        report.warnings(),
        ["[minor] Text/EXIF chunk(s) found after PNG IDAT (fixed)"]
    );
}

#[test]
fn edits_each_repeated_flif_and_gif_metadata_block() {
    let mut options = WriteOptions::default();
    options.xmp_toolkit = Some("Image::ExifTool 13.64".into());
    let title = Edit::set(TagSelector::qualified(Group::Xmp, "Title"), "new");
    let icc = Edit::remove(TagSelector::named("ICC_Profile"));
    for (source, edit, expected, warning) in [
        (
            include_bytes!("../data/dup-metadata.flif").as_slice(),
            title.clone(),
            include_bytes!("../data/dup-metadata-title.flif").as_slice(),
            None,
        ),
        (
            include_bytes!("../data/dup-metadata.gif").as_slice(),
            title,
            include_bytes!("../data/dup-metadata-title.gif").as_slice(),
            None,
        ),
        (
            include_bytes!("../data/dup-metadata.flif").as_slice(),
            icc.clone(),
            include_bytes!("../data/dup-metadata-no-icc.flif").as_slice(),
            Some("ICC_Profile deleted. Image colors may be affected"),
        ),
        (
            include_bytes!("../data/dup-metadata.gif").as_slice(),
            icc,
            include_bytes!("../data/dup-metadata-no-icc.gif").as_slice(),
            Some("ICC_Profile deleted. Image colors may be affected"),
        ),
    ] {
        let mut output = Vec::new();
        let report = rewrite(
            &mut Cursor::new(source),
            &mut output,
            &EditPlan::from([edit]),
            &options,
        )
        .unwrap();
        assert_eq!(inflated(&output), inflated(expected));
        assert_eq!(
            report
                .warnings()
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            warning.into_iter().collect::<Vec<_>>()
        );
    }
}

#[test]
fn repeated_flif_exif_requires_clearing_before_recreating_it() {
    let source = include_bytes!("../data/dup-metadata.flif");
    let mut output = Vec::new();
    let artist = Edit::set(TagSelector::qualified(Group::Ifd0, "Artist"), "C");
    let options = WriteOptions::default();
    assert!(matches!(
        rewrite(
            &mut Cursor::new(source),
            &mut output,
            &EditPlan::from([artist.clone()]),
            &options
        ),
        Err(prasasti_gambar::Error::UnsafeRewrite(
            "IFD0 pointer references previous IFD0 directory"
        ))
    ));
    assert!(output.is_empty());
    let report = rewrite(
        &mut Cursor::new(source),
        &mut output,
        &EditPlan::from([Edit::ClearExif, artist]),
        &options,
    )
    .unwrap();
    let expected = include_bytes!("../data/dup-metadata-reset-exif.flif");
    assert_eq!(&output[..12], &expected[..12]);
    let flif_exif = |bytes: &[u8]| -> (Vec<u8>, usize) {
        let mut pos = 12;
        let mut len = 0usize;
        loop {
            let byte = bytes[pos];
            pos += 1;
            len = (len << 7) | usize::from(byte & 0x7f);
            if byte & 0x80 == 0 {
                break;
            }
        }
        let end = pos + len;
        let mut exif = Vec::new();
        std::io::Read::read_to_end(
            &mut flate2::read::DeflateDecoder::new(&bytes[pos..end]),
            &mut exif,
        )
        .unwrap();
        (exif, end)
    };
    let (actual_exif, actual_end) = flif_exif(&output);
    let (expected_exif, expected_end) = flif_exif(expected);
    assert_eq!(actual_exif, expected_exif);
    assert_eq!(&output[actual_end..], &expected[expected_end..]);
    assert_eq!(report.warnings(), ["[minor] Not recreating duplicate EXIF"]);
}

#[test]
fn gif_refuses_to_emit_xmp_containing_a_nul() {
    let source = include_bytes!("../data/nul-xmp.gif");
    let edit = Edit::set(TagSelector::qualified(Group::Xmp, "Title"), "new");
    let mut output = Vec::new();
    assert!(matches!(
        rewrite(
            &mut Cursor::new(source),
            &mut output,
            &EditPlan::from([edit]),
            &WriteOptions::default()
        ),
        Err(prasasti_gambar::Error::UnsafeRewrite(
            "GIF XMP packet contains NUL"
        ))
    ));
    assert!(output.is_empty());
}

#[test]
fn edits_repeated_webp_metadata_and_writes_the_actual_riff_length() {
    let source = include_bytes!("../data/dup-metadata.webp");
    let mut options = WriteOptions::default();
    options.xmp_toolkit = Some("Image::ExifTool 13.64".into());
    let profile = TagSelector::named("ICC_Profile");
    for (edit, expected, warning) in [
        (
            Edit::set(TagSelector::qualified(Group::Xmp, "Title"), "new"),
            include_bytes!("../data/dup-metadata-title.webp").as_slice(),
            "Duplicate 'XMP ' chunk",
        ),
        (
            Edit::set(
                profile.clone(),
                prasasti_gambar::Value::Bytes(include_bytes!("../data/structured.icc").to_vec()),
            ),
            include_bytes!("../data/dup-metadata-one-icc.webp").as_slice(),
            "Duplicate 'ICCP' chunk",
        ),
        (
            Edit::remove(profile),
            include_bytes!("../data/dup-metadata-no-icc.webp").as_slice(),
            "ICC_Profile deleted. Image colors may be affected",
        ),
        (
            Edit::set(TagSelector::qualified(Group::Ifd0, "Artist"), "new"),
            include_bytes!("../data/dup-metadata-artist.webp").as_slice(),
            "Duplicate 'EXIF' chunk",
        ),
        (
            Edit::ClearExif,
            include_bytes!("../data/dup-metadata-no-exif.webp").as_slice(),
            "Duplicate 'EXIF' chunk",
        ),
    ] {
        let mut output = Vec::new();
        let report = rewrite(
            &mut Cursor::new(source),
            &mut output,
            &EditPlan::from([edit]),
            &options,
        )
        .unwrap();
        assert_eq!(report.warnings(), [warning]);
        assert_eq!(&output[..4], &expected[..4]);
        assert_eq!(&output[8..], &expected[8..]);
        assert_eq!(
            u32::from_le_bytes(output[4..8].try_into().unwrap()) as usize + 8,
            output.len()
        );
        read_bytes(&output, &prasasti_gambar::ReadOptions::default()).unwrap();
    }
}

#[test]
fn edits_metadata_on_a_mixed_webp_animation_with_transparency() {
    fn animation_chunks(mut bytes: &[u8]) -> Vec<&[u8]> {
        bytes = &bytes[12..];
        let mut chunks = Vec::new();
        while !bytes.is_empty() {
            let length = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
            let (chunk, rest) = bytes.split_at(8 + length + length % 2);
            if matches!(&chunk[..4], b"ANIM" | b"ANMF") {
                chunks.push(chunk);
            }
            bytes = rest;
        }
        chunks
    }

    let source = include_bytes!("../data/webp-mixed-icc.webp");
    let metadata = read_bytes(source, &Default::default()).unwrap();
    let display = |name| {
        metadata
            .get(&TagSelector::named(name))
            .unwrap()
            .display_value()
    };
    assert_eq!(display("WebP_Flags"), "Animation, Alpha, ICC Profile");
    assert_eq!(display("AnimationLoopCount"), "inf");
    assert_eq!(display("BackgroundColor"), "255 128 64 32");
    assert_eq!(display("Duration"), "0.65 s");

    let mut options = WriteOptions::default();
    options.xmp_toolkit = Some("Image::ExifTool 13.64".into());
    let mut input = source.to_vec();
    // ExifTool 13.64 with -XMP:Title=Mixed, followed by -ICC_Profile=.
    for (edit, expected, warnings) in [
        (
            Edit::set(TagSelector::qualified(Group::Xmp, "Title"), "Mixed"),
            "e34cbbbfac9191bd4d84d85e86d6f4cc",
            &[][..],
        ),
        (
            Edit::remove(TagSelector::named("ICC_Profile")),
            "3f053bcbde8a8f6f11edf45a8623aed4",
            &["ICC_Profile deleted. Image colors may be affected"][..],
        ),
    ] {
        let mut output = Vec::new();
        let report = rewrite(
            &mut Cursor::new(input),
            &mut output,
            &EditPlan::from([edit]),
            &options,
        )
        .unwrap();
        assert_eq!(report.warnings(), warnings);
        let digest: String = Md5::digest(&output)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(digest, expected);
        assert_eq!(animation_chunks(&output), animation_chunks(source));
        input = output;
    }
}

#[test]
fn edits_each_repeated_jp2_and_jxl_metadata_box() {
    let mut options = WriteOptions::default();
    options.xmp_toolkit = Some("Image::ExifTool 13.64".into());
    let title = Edit::set(TagSelector::qualified(Group::Xmp, "Title"), "new");
    let artist = Edit::set(TagSelector::qualified(Group::Ifd0, "Artist"), "new");
    let reset = EditPlan::from([
        Edit::ClearExif,
        Edit::set(TagSelector::qualified(Group::Ifd0, "Artist"), "C"),
    ]);
    let jp2 = include_bytes!("../data/dup-metadata.jp2").as_slice();
    let jxl = include_bytes!("../data/dup-metadata.jxl").as_slice();
    for (input, plan, expected, warnings) in [
        (
            jp2,
            EditPlan::from([title.clone()]),
            include_bytes!("../data/dup-metadata-title.jp2").as_slice(),
            &[][..],
        ),
        (
            jp2,
            EditPlan::from([artist]),
            include_bytes!("../data/dup-metadata-artist.jp2").as_slice(),
            &[],
        ),
        (
            jp2,
            reset.clone(),
            include_bytes!("../data/dup-metadata-reset.jp2").as_slice(),
            &["[minor] Not recreating EXIF in uuid (should be in UUID-EXIF)"],
        ),
        (
            include_bytes!("../data/dup-header.jp2").as_slice(),
            EditPlan::from([Edit::set(
                TagSelector::qualified(Group::Jpeg2000, "ColorSpace"),
                17u32,
            )]),
            include_bytes!("../data/dup-header-grayscale.jp2").as_slice(),
            &[],
        ),
        (
            include_bytes!("../data/dup-xmp.jxl").as_slice(),
            EditPlan::from([title.clone()]),
            include_bytes!("../data/dup-xmp-title.jxl").as_slice(),
            &[],
        ),
        (
            jxl,
            EditPlan::from([Edit::ClearExif]),
            include_bytes!("../data/dup-metadata-no-exif.jxl").as_slice(),
            &[],
        ),
        (
            jxl,
            reset,
            include_bytes!("../data/dup-metadata-reset.jxl").as_slice(),
            &[],
        ),
    ] {
        let mut output = Vec::new();
        let report = rewrite(&mut Cursor::new(input), &mut output, &plan, &options).unwrap();
        assert_eq!(inflated(&output), inflated(expected));
        assert_eq!(report.warnings(), warnings);
    }

    let mut output = Vec::new();
    assert!(matches!(
        rewrite(
            &mut Cursor::new(jxl),
            &mut output,
            &EditPlan::from([title]),
            &options,
        ),
        Err(prasasti_gambar::Error::UnsafeRewrite(
            "IFD0 pointer references previous IFD0 directory"
        ))
    ));
    assert!(output.is_empty());
}

#[test]
fn reads_fragmented_jpx_and_refuses_even_no_op_edits() {
    let source = include_bytes!("../data/fragmented.jpx");
    let metadata = read_bytes(source, &Default::default()).unwrap();
    let tag = |name| metadata.get(&TagSelector::named(name)).unwrap();
    assert_eq!(tag("FileType").display_value(), "JPX");
    assert_eq!(
        tag("MajorBrand").display_value(),
        "JPEG 2000 with extensions (.JPX)"
    );
    assert_eq!(tag("CompatibleBrands").display_value(), "jpxb");
    assert_eq!(tag("ImageWidth").value().as_u64(), Some(16));
    assert_eq!(tag("ImageHeight").value().as_u64(), Some(16));
    assert!(metadata.diagnostics().is_empty());

    let artist = TagSelector::qualified(Group::Ifd0, "Artist");
    for edit in [Edit::set(artist.clone(), "Variant"), Edit::remove(artist)] {
        let mut output = Vec::new();
        let result = rewrite(
            &mut Cursor::new(source),
            &mut output,
            &EditPlan::from([edit]),
            &Default::default(),
        );
        assert!(matches!(
            result,
            Err(prasasti_gambar::Error::UnsafeRewrite(
                "fragmented JPX files are read-only"
            ))
        ));
        assert!(output.is_empty());
    }
}

#[test]
fn edits_contiguous_jpeg_2000_variants() {
    fn codestream(mut boxes: &[u8]) -> &[u8] {
        while !boxes.is_empty() {
            let length = u32::from_be_bytes(boxes[..4].try_into().unwrap()) as usize;
            let (item, rest) = boxes.split_at(length);
            if &item[4..8] == b"jp2c" {
                return &item[8..];
            }
            boxes = rest;
        }
        panic!("missing JPEG 2000 codestream");
    }

    let edits = EditPlan::from([
        Edit::set(TagSelector::qualified(Group::Ifd0, "Artist"), "Variant"),
        Edit::set(TagSelector::qualified(Group::Xmp, "Title"), "Variant"),
    ]);
    let mut options = WriteOptions::default();
    options.xmp_toolkit = Some("Image::ExifTool 13.64".into());
    // ExifTool 13.64 whole-file digests for -EXIF:Artist=Variant -XMP:Title=Variant.
    for (source, file_type, expected) in [
        (
            include_bytes!("../data/contiguous.jpf").as_slice(),
            "JPX",
            "97c0ec60027be769a14d70d019947262",
        ),
        (
            include_bytes!("../data/high-throughput.jph").as_slice(),
            "JPH",
            "4d3d2ce94bc274840b7a05e2b261e9fe",
        ),
        (
            include_bytes!("../data/single-page.jpm").as_slice(),
            "JPM",
            "db45135765379815bbc8da1d0dd5749c",
        ),
    ] {
        let info = read_bytes(source, &Default::default()).unwrap();
        assert_eq!(
            info.get(&TagSelector::named("FileType"))
                .unwrap()
                .display_value(),
            file_type
        );
        let mut output = Vec::new();
        let report = rewrite(&mut Cursor::new(source), &mut output, &edits, &options).unwrap();
        assert!(report.changed());
        let digest: String = Md5::digest(&output)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(digest, expected);
        assert_eq!(codestream(&output), codestream(source));
        if file_type == "JPM" {
            assert!(
                output.starts_with(source),
                "JPM page and object offsets must stay valid"
            );
        }
    }
}

#[test]
fn edits_jxl_with_extended_and_end_of_file_codestream_boxes() {
    fn codestreams(mut bytes: &[u8]) -> Vec<&[u8]> {
        let mut payloads = Vec::new();
        while !bytes.is_empty() {
            let (length, header) = match u32::from_be_bytes(bytes[..4].try_into().unwrap()) {
                0 => (bytes.len(), 8),
                1 => (
                    u64::from_be_bytes(bytes[8..16].try_into().unwrap()) as usize,
                    16,
                ),
                length => (length as usize, 8),
            };
            let (item, rest) = bytes.split_at(length);
            if matches!(&item[4..8], b"jxlc" | b"jxlp") {
                payloads.push(&item[header..]);
            }
            bytes = rest;
        }
        payloads
    }

    let edits = EditPlan::from([
        Edit::set(TagSelector::qualified(Group::Ifd0, "Artist"), "Variant"),
        Edit::set(TagSelector::qualified(Group::Xmp, "Title"), "Variant"),
    ]);
    let mut options = WriteOptions::default();
    options.xmp_toolkit = Some("Image::ExifTool 13.64".into());
    for (source, expected) in [
        (
            include_bytes!("../data/extended-contiguous.jxl").as_slice(),
            "bdf4c94bb583d68d7eee534d83dc0980",
        ),
        (
            include_bytes!("../data/extended-to-end.jxl").as_slice(),
            "236fa186509403ff0deeae56dfbb773c",
        ),
    ] {
        let metadata = read_bytes(source, &Default::default()).unwrap();
        let dimensions = |name| {
            metadata
                .get(&TagSelector::named(name))
                .unwrap()
                .value()
                .as_u64()
        };
        assert_eq!(dimensions("ImageWidth"), Some(16));
        assert_eq!(dimensions("ImageHeight"), Some(8));
        let mut output = Vec::new();
        let report = rewrite(&mut Cursor::new(source), &mut output, &edits, &options).unwrap();
        assert!(report.changed());
        let digest: String = Md5::digest(&output)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(digest, expected);
        assert_eq!(codestreams(&output), codestreams(source));
    }
}

#[test]
fn reads_quicktime_sample_description_child_atoms() {
    let data = include_bytes!("../data/sample-description.qtif");
    let info = read_bytes(data, &Default::default()).unwrap();
    for (name, raw, display) in [
        ("ColorProfiles", "nclx".into(), "nclx"),
        ("ColorPrimaries", 12u32.into(), "SMPTE EG 432-1"),
        ("TransferCharacteristics", 13u32.into(), "sRGB or sYCC"),
        (
            "MatrixCoefficients",
            13u32.into(),
            "Chromaticity-derived constant luminance",
        ),
        ("VideoFullRangeFlag", 1u32.into(), "Full"),
        ("PixelAspectRatio", "16:15".into(), "16:15"),
        ("Gamma", 2.2.into(), "2.2"),
        ("VideoFieldOrder", "1 6".into(), "Progressive; 6"),
    ] {
        let selector = TagSelector::qualified(Group::QuickTime, name);
        let tag = info.get(&selector).unwrap();
        assert_eq!(tag.raw_value(), &raw);
        assert_eq!(tag.display_value(), display);
    }
}

#[test]
fn edits_iptc_in_a_png_raw_photoshop_profile() {
    let city = TagSelector::qualified(Group::Iptc, "City");
    let set = Edit::set(city.clone(), "New");
    let remove = Edit::remove(city);
    let raw = include_bytes!("../data/raw-photoshop.png").as_slice();
    let no_city = include_bytes!("../data/raw-photoshop-no-city.png").as_slice();

    // The two-frame image is kept byte for byte outside the changed metadata.
    // ExifTool adds a dedicated IPTC profile when it sets a value here.
    for (input, edit, expected, warnings) in [
        (
            raw,
            set.clone(),
            include_bytes!("../data/raw-photoshop-city.png").as_slice(),
            &["[minor] Creating non-standard IPTC in PNG"][..],
        ),
        (
            no_city,
            set,
            include_bytes!("../data/raw-photoshop-insert-city.png").as_slice(),
            &["[minor] Creating non-standard IPTC in PNG"],
        ),
        (raw, remove.clone(), no_city, &[]),
        (
            include_bytes!("../data/raw-photoshop-and-iptc.png").as_slice(),
            remove.clone(),
            no_city,
            &[],
        ),
        (
            include_bytes!("../data/raw-photoshop-iptc-only.png").as_slice(),
            remove,
            include_bytes!("../data/animated.png").as_slice(),
            &[],
        ),
    ] {
        let mut output = Vec::new();
        let report = rewrite(
            &mut Cursor::new(input),
            &mut output,
            &EditPlan::from([edit]),
            &WriteOptions::default(),
        )
        .unwrap();
        assert!(report.changed());
        assert_eq!(report.warnings(), warnings);
        assert_eq!(inflated(&output), inflated(expected));
    }
}

#[test]
fn reads_openexr_parts_with_separate_attributes_and_main_dimensions() {
    // A 3x2 part and a 1x1 part, combined with exrmultipart and annotated
    // with exrstdattr. ExifTool 13.64 labels the two groups Main and Doc1.
    let data = include_bytes!("../data/multipart.exr");
    let name = TagSelector::qualified(Group::OpenExr, "Name");
    let mut options = prasasti_gambar::ReadOptions::default();
    let main = read_bytes(data, &options).unwrap();
    assert_eq!(main.select(&name).count(), 1);
    assert_eq!(main.get(&name).unwrap().display_value(), "left");

    options.extract_exr_parts = true;
    let both = read_bytes(data, &options).unwrap();
    assert!(both.diagnostics().is_empty());
    for (tag, display, raw) in [
        ("Name", ["left", "right"], ["left", "right"]),
        ("Comments", ["first", "second"], ["first", "second"]),
        ("DataWindow", ["0 0 2 1", "0 0 0 0"], ["0 0 2 1", "0 0 0 0"]),
        (
            "GPSAltitude",
            ["123.7 m Below Sea Level", "123.7 m Above Sea Level"],
            ["-123.75", "123.75"],
        ),
        (
            "GPSLatitude",
            ["40 deg 7' 30.00\" N", "40 deg 7' 30.00\" S"],
            ["40.125", "-40.125"],
        ),
        (
            "GPSLongitude",
            ["105 deg 15' 0.00\" W", "105 deg 15' 0.00\" E"],
            ["-105.25", "105.25"],
        ),
        ("ExposureTime", ["1/8", "2.5"], ["0.125", "2.5"]),
        ("TimeZone", ["-05:45", "+00:30"], ["-20700", "1800"]),
    ] {
        let selector = TagSelector::qualified(Group::OpenExr, tag);
        let tags: Vec<_> = both.select(&selector).collect();
        assert_eq!(tags.len(), 2);
        for (index, tag) in tags.into_iter().enumerate() {
            assert_eq!(tag.document_number(), (index != 0).then_some(index));
            assert_eq!(tag.display_value(), display[index]);
            assert_eq!(tag.value().to_string(), raw[index]);
        }
    }
    assert_eq!(both.get(&name).unwrap().display_value(), "left");
    for (tag, expected) in [("ImageWidth", 3u32), ("ImageHeight", 2u32)] {
        let tag = both.get(&TagSelector::qualified(Group::File, tag)).unwrap();
        assert_eq!(tag.document_number(), None);
        assert_eq!(tag.value(), &expected.into());
    }
    options.max_metadata_bytes = 800;
    assert!(matches!(
        read_bytes(data, &options),
        Err(prasasti_gambar::Error::LimitExceeded("metadata bytes"))
    ));
    options.extract_exr_parts = false;
    assert!(read_bytes(data, &options).is_ok());
}

#[test]
fn projects_xisf_structures_and_keeps_flat_binary_values() {
    let xml = br#"<xisf version="1.0">
<Image geometry="2:3:1"><Data encoding="base64">AQID</Data></Image>
<Image id="Calibration" geometry="1:1:1">
<Property id="Instrument:Model" value="Example"/>
<Resolution horizontal="72" unit="inch"/>
</Image>
</xisf>"#;
    let mut data = b"XISF0100".to_vec();
    data.extend(u32::try_from(xml.len()).unwrap().to_le_bytes());
    data.extend([0; 4]);
    data.extend(xml);

    let image = TagSelector::qualified(Group::Xml, "Image");
    let mut options = prasasti_gambar::ReadOptions::default();
    let flat = read_bytes(&data, &options).unwrap();
    assert!(flat.get(&image).is_none());
    options.extract_xisf_structures = true;
    let projected = read_bytes(&data, &options).unwrap();
    let structure = projected.get(&image).unwrap();
    let expected = Value::Struct(vec![
        (
            "Data".into(),
            Value::Struct(vec![("Encoding".into(), "base64".into())]),
        ),
        ("Geometry".into(), "2:3:1".into()),
    ]);
    assert_eq!(structure.value(), &expected);
    assert_eq!(structure.printed_value(), expected);
    assert_eq!(
        projected
            .get(&TagSelector::qualified(Group::Xml, "ImageData"))
            .unwrap()
            .binary_value()
            .unwrap(),
        Some(b"AQID".as_slice())
    );

    let calibration = projected
        .get(&TagSelector::qualified(Group::Xml, "Calibration"))
        .unwrap();
    assert_eq!(
        calibration.value(),
        &Value::Struct(vec![
            ("Geometry".into(), "1:1:1".into()),
            ("Model".into(), "Example".into()),
            (
                "Resolution".into(),
                Value::Struct(vec![
                    ("Horizontal".into(), "72".into()),
                    ("Unit".into(), "inch".into()),
                ]),
            ),
        ])
    );
    assert!(projected.tags().iter().any(|tag| {
        tag.location() == "XML-Instrument"
            && tag.name() == "CalibrationModel"
            && tag.display_value() == "Example"
    }));
    assert_eq!(
        projected
            .get(&TagSelector::named("ImageWidth"))
            .unwrap()
            .value(),
        &2u32.into()
    );
}

#[test]
fn reads_compound_document_titles_in_the_declared_code_page() {
    // A compound file with one SummaryInformation stream. Both properties
    // are in the first mini stream sector, following the 48-byte set header.
    let header = 2048 + 48;
    let code_page = header + 24 + 4;
    let title_length = header + 32 + 4;
    let title = title_length + 4;
    for (page, encoded, expected) in [
        (1252u16, &b"\x93Caf\xe9\x94"[..], "“Café”"),
        (1251, b"\xcf\xf0\xe8\xe2\xe5\xf2", "Привет"),
        (437, b"\x82\x9c\xea", "é£Ω"),
        (866, b"\x80\xe0", "Ар"),
        (10000, b"\x8e\xd2\xdb", "é“€"),
        (1258, b"\xc3\xde", "Ă\u{303}"),
        (874, b"\xa1\xa2", "กข"),
        (65001, "café".as_bytes(), "café"),
        (1200, b"\xa9\x03e\0\0", "Ωe"),
        (50001, b"abc", "abc"),
    ] {
        let mut data = include_bytes!("../data/compound-title.ppt").to_vec();
        data[code_page..code_page + 2].copy_from_slice(&page.to_le_bytes());
        data[title_length..title]
            .copy_from_slice(&u32::try_from(encoded.len() + 1).unwrap().to_le_bytes());
        data[title..title + encoded.len()].copy_from_slice(encoded);
        data[title + encoded.len()] = 0;
        let info = read_bytes(&data, &Default::default()).unwrap();
        assert!(info.diagnostics().is_empty());
        let name = TagSelector::qualified(Group::FlashPix, "Title");
        assert_eq!(info.get(&name).unwrap().display_value(), expected);
        let page_tag = TagSelector::qualified(Group::FlashPix, "CodePage");
        assert_eq!(
            info.get(&page_tag).unwrap().value().as_u64(),
            Some(u64::from(page))
        );
    }
}

#[test]
fn extracts_pict_quicktime_preview_after_bitmap_opcodes() {
    // The 512-byte file header precedes the upstream PICT resource's clip
    // and packed bitmap opcodes, a comment, a QuickTime JPEG opcode, and OpEndPic.
    let data = include_bytes!("../data/quicktime-preview.pict");
    let preview = TagSelector::qualified(Group::File, "PreviewImage");
    let mut options = prasasti_gambar::ReadOptions::default();
    assert!(read_bytes(data, &options).unwrap().get(&preview).is_none());

    options.unknown_tags = true;
    for bytes in [data.as_slice(), &data[512..]] {
        let info = read_bytes(bytes, &options).unwrap();
        assert!(info.diagnostics().is_empty());
        let jpeg = info.get(&preview).unwrap().binary_value().unwrap().unwrap();
        // ExifTool 13.64 -u -b -PreviewImage returns these exact bytes.
        assert_eq!(
            Md5::digest(jpeg)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>(),
            "abf327dbac2d5f1c6ccbef27b930d140"
        );
    }

    let opcode = 512 + 158;
    let info = read_bytes(&data[..opcode + 6], &options).unwrap();
    assert!(info.get(&preview).is_none());
    assert_eq!(
        info.diagnostics()
            .iter()
            .map(|item| item.message.as_str())
            .collect::<Vec<_>>(),
        [
            "Error reading CompressedQuickTime information",
            "End of picture not found"
        ]
    );

    let jpeg = opcode + 6 + 68 + 86;
    let mut malformed = data.to_vec();
    malformed[jpeg..jpeg + 3].fill(0);
    let info = read_bytes(&malformed, &options).unwrap();
    assert!(matches!(
        info.get(&preview).unwrap().binary_value(),
        Err(prasasti_gambar::Error::InvalidJpeg(
            "PreviewImage is not a valid JPEG image"
        ))
    ));

    options.max_metadata_bytes = 256;
    assert!(matches!(
        read_bytes(data, &options),
        Err(prasasti_gambar::Error::LimitExceeded("metadata bytes"))
    ));
}

/// PNG and FLIF with their deflated metadata inflated, anything else as is.
/// prasasti-gambar's pure-Rust deflate does not give ExifTool's zlib bytes, so
/// comparisons with ExifTool outputs use the inflated content.
fn inflated(data: &[u8]) -> Vec<u8> {
    use std::io::Read;
    fn inflate(data: &[u8], raw: bool) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        if raw {
            flate2::read::DeflateDecoder::new(data)
                .read_to_end(&mut out)
                .ok()?;
        } else {
            flate2::read::ZlibDecoder::new(data)
                .read_to_end(&mut out)
                .ok()?;
        }
        Some(out)
    }
    fn flif_int(data: &[u8], at: &mut usize) -> usize {
        let mut value = 0;
        loop {
            let byte = data[*at];
            *at += 1;
            value = value << 7 | usize::from(byte & 127);
            if byte < 128 {
                return value;
            }
        }
    }
    let nul =
        |data: &[u8], from: usize| data[from..].iter().position(|b| *b == 0).map(|p| from + p);
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        let (mut out, mut at) = (data[..8].to_vec(), 8);
        while at + 8 <= data.len() {
            let size = u32::from_be_bytes(data[at..at + 4].try_into().unwrap()) as usize;
            let kind = &data[at + 4..at + 8];
            let mut body = data[at + 8..(at + 8 + size).min(data.len())].to_vec();
            let split = match kind {
                b"iCCP" | b"zTXt" => nul(&body, 0).map(|n| n + 2),
                b"iTXt" if nul(&body, 0).is_some_and(|n| body.get(n + 1) == Some(&1)) => {
                    let lang = nul(&body, 0).unwrap() + 3;
                    nul(&body, lang)
                        .and_then(|n| nul(&body, n + 1))
                        .map(|n| n + 1)
                }
                _ => None,
            };
            if let Some(split) = split
                && let Some(text) = inflate(&body[split..], false)
            {
                body.truncate(split);
                body.extend(text);
            }
            out.extend(kind);
            out.extend((body.len() as u32).to_be_bytes());
            out.extend(body);
            at += 12 + size;
        }
        out.extend(data.get(at..).unwrap_or_default());
        return out;
    }
    if data.starts_with(b"FLIF") {
        let mut at = 6;
        flif_int(data, &mut at);
        flif_int(data, &mut at);
        if data[4] > b'H' {
            flif_int(data, &mut at);
        }
        let mut out = data[..at].to_vec();
        while data[at] >= 32 {
            let kind = &data[at..at + 4];
            at += 4;
            let size = flif_int(data, &mut at);
            let body = inflate(&data[at..at + size], true).expect("FLIF chunk inflates");
            out.extend(kind);
            out.extend((body.len() as u64).to_be_bytes());
            out.extend(body);
            at += size;
        }
        out.extend(&data[at..]);
        return out;
    }
    data.to_vec()
}

fn md5_hex(bytes: &[u8]) -> String {
    use md5::{Digest, Md5};
    Md5::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[test]
fn edits_jxl_partial_codestreams_and_nonzero_exif_offset() {
    use prasasti_gambar::{Edit, EditPlan, Group, TagSelector, WriteOptions, read_bytes, rewrite};
    use std::io::Cursor;

    let jxl_bare = include_bytes!("../../../../sandbox/exiftool-13.70/t/images/JXL.jxl");
    let mid = jxl_bare.len() / 2;
    let mk_box = |id: &[u8; 4], body: &[u8]| {
        let mut out = u32::try_from(8 + body.len())
            .unwrap()
            .to_be_bytes()
            .to_vec();
        out.extend_from_slice(id);
        out.extend_from_slice(body);
        out
    };
    let mut ifd = b"II\x2a\0".to_vec();
    ifd.extend(8u32.to_le_bytes());
    ifd.extend(1u16.to_le_bytes());
    ifd.extend(0x013bu16.to_le_bytes());
    ifd.extend(2u16.to_le_bytes());
    ifd.extend(4u32.to_le_bytes());
    ifd.extend_from_slice(b"Old\0");
    ifd.extend(0u32.to_le_bytes());
    let mut exif_body = 2u32.to_be_bytes().to_vec();
    exif_body.extend_from_slice(b"XX");
    exif_body.extend_from_slice(&ifd);

    let mut p0 = 0u32.to_be_bytes().to_vec();
    p0.extend_from_slice(&jxl_bare[..mid]);
    let mut p1 = 0x8000_0001u32.to_be_bytes().to_vec();
    p1.extend_from_slice(&jxl_bare[mid..]);

    let mut source = Vec::new();
    source.extend(mk_box(b"JXL ", b"\x0d\x0a\x87\x0a"));
    source.extend(mk_box(b"ftyp", b"jxl \0\0\0\0jxl "));
    source.extend(mk_box(b"Exif", &exif_body));
    source.extend(mk_box(b"jxlp", &p0));
    source.extend(mk_box(b"jxlp", &p1));

    let info = read_bytes(&source, &prasasti_gambar::ReadOptions::default()).unwrap();
    assert_eq!(
        info.get(&TagSelector::named("Artist"))
            .unwrap()
            .display_value(),
        "Old"
    );

    let mut out = Vec::new();
    let mut options = WriteOptions::default();
    options.xmp_toolkit = Some("Image::ExifTool 13.64".into());
    rewrite(
        &mut Cursor::new(&source),
        &mut out,
        &EditPlan::from([
            Edit::set(TagSelector::named("Artist"), "NewJxl"),
            Edit::set(TagSelector::qualified(Group::Xmp, "Title"), "SplitJxl"),
        ]),
        &options,
    )
    .unwrap();
    assert_eq!(md5_hex(&out), "8644792864c6c705c02dc879c3f7a1cd");
}

#[test]
fn edits_multiframe_apng_gif_comment_priority_and_webp_anim() {
    use prasasti_gambar::{
        Edit, EditPlan, Group, ReadOptions, TagSelector, WriteOptions, read_bytes, rewrite,
    };
    use std::io::Cursor;

    let png_chunk = |id: &[u8; 4], body: &[u8]| {
        let mut crc = crc32fast::Hasher::new();
        crc.update(id);
        crc.update(body);
        let mut out = u32::try_from(body.len()).unwrap().to_be_bytes().to_vec();
        out.extend_from_slice(id);
        out.extend_from_slice(body);
        out.extend_from_slice(&crc.finalize().to_be_bytes());
        out
    };
    let raw_img: &[u8] = b"x\x9cc`dbfaec\x80P\x00\x01\x11\x00+";
    let mid = raw_img.len() / 2;
    let mut ihdr = Vec::new();
    for val in [2u32, 2] {
        ihdr.extend_from_slice(&val.to_be_bytes());
    }
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    let mut fctl0 = [0u32; 7];
    fctl0[1] = 2;
    fctl0[2] = 2;
    fctl0[5] = 1;
    fctl0[6] = 10;
    let mut fctl1 = fctl0;
    fctl1[0] = 1;
    fctl1[5] = 2;
    let ser_fctl = |vals: &[u32; 7]| {
        let mut out = Vec::new();
        for v in &vals[..5] {
            out.extend_from_slice(&v.to_be_bytes());
        }
        out.extend_from_slice(&u16::try_from(vals[5]).unwrap().to_be_bytes());
        out.extend_from_slice(&u16::try_from(vals[6]).unwrap().to_be_bytes());
        out.extend_from_slice(&[0, 0]);
        out
    };
    let mut fdat0 = 2u32.to_be_bytes().to_vec();
    fdat0.extend_from_slice(&raw_img[..mid]);
    let mut fdat1 = 3u32.to_be_bytes().to_vec();
    fdat1.extend_from_slice(&raw_img[mid..]);
    let mut apng = b"\x89PNG\r\n\x1a\n".to_vec();
    apng.extend(png_chunk(b"IHDR", &ihdr));
    apng.extend(png_chunk(b"acTL", &[0, 0, 0, 2, 0, 0, 0, 0]));
    apng.extend(png_chunk(b"fcTL", &ser_fctl(&fctl0)));
    apng.extend(png_chunk(b"IDAT", raw_img));
    apng.extend(png_chunk(b"fcTL", &ser_fctl(&fctl1)));
    apng.extend(png_chunk(b"fdAT", &fdat0));
    apng.extend(png_chunk(b"fdAT", &fdat1));
    apng.extend(png_chunk(b"IEND", &[]));

    let mut options = WriteOptions::default();
    options.xmp_toolkit = Some("Image::ExifTool 13.64".into());
    let mut out_apng = Vec::new();
    rewrite(
        &mut Cursor::new(&apng),
        &mut out_apng,
        &EditPlan::from([
            Edit::set(TagSelector::named("Artist"), "ApngArt"),
            Edit::set(TagSelector::qualified(Group::Xmp, "Title"), "MultiApng"),
            Edit::set(TagSelector::qualified(Group::Png, "Comment"), "First"),
        ]),
        &options,
    )
    .unwrap();
    assert_eq!(md5_hex(&out_apng), "27b1b36bb676e518d66df6ca0fccc975");

    // GIF89a with two Comment extensions, PlainText, GraphicControl, LocalColorTable.
    let mut gif = b"GIF89a".to_vec();
    gif.extend_from_slice(&[2, 0, 2, 0, 0x80, 0, 0, 0, 0, 0, 0xff, 0xff, 0xff]);
    gif.extend_from_slice(b"\x21\xff\x0bNETSCAPE2.0\x03\x01\0\0\0");
    let c1 = b"FirstGifComment";
    gif.extend_from_slice(&[0x21, 0xfe, u8::try_from(c1.len()).unwrap()]);
    gif.extend_from_slice(c1);
    gif.push(0);
    gif.extend_from_slice(b"\x21\xf9\x04\0\x0a\0\0\0");
    gif.extend_from_slice(
        b"\x2c\0\0\0\0\x02\0\x02\0\x80\x11\x22\x33\x44\x55\x66\x02\x02\x44\x01\0",
    );
    let c2 = b"SecondGifComment";
    gif.extend_from_slice(&[0x21, 0xfe, u8::try_from(c2.len()).unwrap()]);
    gif.extend_from_slice(c2);
    gif.push(0);
    gif.extend_from_slice(b"\x21\x01\x0c\0\0\0\0\0\0\0\0\0\0\0\0\x05Hello\0\x3b");

    let gif_info = read_bytes(&gif, &ReadOptions::default()).unwrap();
    assert_eq!(
        gif_info
            .get(&TagSelector::named("Comment"))
            .unwrap()
            .display_value(),
        "FirstGifComment"
    );
    let mut out_gif = Vec::new();
    rewrite(
        &mut Cursor::new(&gif),
        &mut out_gif,
        &EditPlan::from([Edit::set(
            TagSelector::qualified(Group::Xmp, "Title"),
            "GifXmp",
        )]),
        &options,
    )
    .unwrap();
    assert_eq!(md5_hex(&out_gif), "cc8127908b0952c9b3d096635e146f47");

    // WebP animated lossless (VP8X + ANIM + ANMF(VP8L)).
    let rchunk = |id: &[u8; 4], body: &[u8]| {
        let mut out = id.to_vec();
        out.extend_from_slice(&u32::try_from(body.len()).unwrap().to_le_bytes());
        out.extend_from_slice(body);
        if !body.len().is_multiple_of(2) {
            out.push(0);
        }
        out
    };
    let inner_vp8l = rchunk(b"VP8L", b"\x2f\0\0\0\x10");
    let mut anmf_data = vec![0u8; 12];
    anmf_data.extend_from_slice(&[0x64, 0, 0, 0]);
    anmf_data.extend_from_slice(&inner_vp8l);
    let anim_data = [0u8, 0, 0, 255, 0, 0];
    let vp8x_data = [2u8, 0, 0, 0, 1, 0, 0, 1, 0, 0];
    let mut riff_body = b"WEBP".to_vec();
    riff_body.extend(rchunk(b"VP8X", &vp8x_data));
    riff_body.extend(rchunk(b"ANIM", &anim_data));
    riff_body.extend(rchunk(b"ANMF", &anmf_data));
    let mut webp = b"RIFF".to_vec();
    webp.extend_from_slice(&u32::try_from(riff_body.len()).unwrap().to_le_bytes());
    webp.extend(riff_body);

    let mut out_webp = Vec::new();
    rewrite(
        &mut Cursor::new(&webp),
        &mut out_webp,
        &EditPlan::from([
            Edit::set(TagSelector::named("Artist"), "WebpAnim"),
            Edit::set(TagSelector::qualified(Group::Xmp, "Title"), "WebpTitle"),
        ]),
        &options,
    )
    .unwrap();
    assert_eq!(md5_hex(&out_webp), "4f22414459b25f6e773d54a54874e1d7");

    // J2C multi-CME Latin registration + Priority => 0 first comment wins.
    let j2c_bare = include_bytes!("../../../../sandbox/exiftool-13.70/t/images/Jpeg2000.j2c");
    let siz_len = usize::from(u16::from_be_bytes([j2c_bare[4], j2c_bare[5]]));
    let split = 4 + siz_len;
    let cme_body = b"\x00\x01Caf\xe9";
    let mut j2c_lat = j2c_bare[..split].to_vec();
    j2c_lat.extend_from_slice(&[0xff, 0x64]);
    j2c_lat.extend_from_slice(&u16::try_from(2 + cme_body.len()).unwrap().to_be_bytes());
    j2c_lat.extend_from_slice(cme_body);
    j2c_lat.extend_from_slice(&j2c_bare[split..]);
    let j2c_info = read_bytes(&j2c_lat, &ReadOptions::default()).unwrap();
    assert_eq!(
        j2c_info
            .get(&TagSelector::named("Comment"))
            .unwrap()
            .display_value(),
        "Café"
    );
}

#[test]
fn honors_stage_one_extension_aliases() {
    use prasasti_gambar::{ReadOptions, TagSelector, read_path};

    let dir = std::env::temp_dir().join(format!("prasasti-gambar-aliases-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let cases = [
        (
            "jpe",
            include_bytes!("../../../../sandbox/exiftool-13.70/t/images/Writer.jpg").as_slice(),
            ("JPEG", "jpg", "image/jpeg"),
        ),
        (
            "mpo",
            include_bytes!("../../../../sandbox/exiftool-13.70/t/images/Writer.jpg").as_slice(),
            ("MPO", "mpo", "image/jpeg"),
        ),
        (
            "jpf",
            include_bytes!("../../../../sandbox/exiftool-13.70/t/images/Jpeg2000.jp2").as_slice(),
            ("JP2", "jp2", "image/jp2"),
        ),
        (
            "j2k",
            include_bytes!("../../../../sandbox/exiftool-13.70/t/images/Jpeg2000.j2c").as_slice(),
            ("J2C", "j2c", "image/x-j2c"),
        ),
        (
            "jpc",
            include_bytes!("../../../../sandbox/exiftool-13.70/t/images/Jpeg2000.j2c").as_slice(),
            ("J2C", "j2c", "image/x-j2c"),
        ),
        (
            "dib",
            include_bytes!("../../../../sandbox/exiftool-13.70/t/images/BMP.bmp").as_slice(),
            ("DIB", "dib", "image/bmp"),
        ),
        (
            "cur",
            include_bytes!("../../../../sandbox/exiftool-13.70/t/images/ICO.ico").as_slice(),
            ("CUR", "cur", "image/x-cursor"),
        ),
        (
            "wdp",
            include_bytes!("../data/alpha.jxr").as_slice(),
            ("WDP", "wdp", "image/vnd.ms-photo"),
        ),
    ];
    for (ext, bytes, (kind, ext_name, mime)) in cases {
        let path = dir.join(format!("sample.{ext}"));
        std::fs::write(&path, bytes).unwrap();
        let meta = read_path(&path, &ReadOptions::default()).unwrap();
        let get = |name: &str| meta.get(&TagSelector::named(name)).unwrap().display_value();
        assert_eq!(
            (
                get("FileType").as_str(),
                get("FileTypeExtension").as_str(),
                get("MIMEType").as_str()
            ),
            (kind, ext_name, mime),
            "{ext}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn reads_and_rewrites_jpeg_camera_aliases() {
    use prasasti_gambar::{ReadOptions, read_path, rewrite_path};

    let dir = std::env::temp_dir().join(format!(
        "prasasti-gambar-camera-aliases-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let input = include_bytes!("../../../../sandbox/exiftool-13.70/t/images/Writer.jpg");
    let options = WriteOptions::default();
    let artist = TagSelector::qualified(Group::Ifd0, "Artist");
    let edit = EditPlan::from([Edit::set(artist.clone(), "Metagambar")]);
    for extension in ["thm", "insp"] {
        let path = dir.join(format!("sample.{extension}"));
        std::fs::write(&path, input).unwrap();
        let check_alias = |metadata: &prasasti_gambar::Metadata| {
            let get = |name| {
                metadata
                    .get(&TagSelector::named(name))
                    .unwrap()
                    .display_value()
            };
            assert_eq!(get("FileType"), extension.to_ascii_uppercase());
            assert_eq!(get("FileTypeExtension"), extension);
            assert_eq!(get("MIMEType"), "image/jpeg");
        };
        check_alias(&read_path(&path, &ReadOptions::default()).unwrap());
        rewrite_path(&path, &path, &edit, &options, false).unwrap();
        let output = std::fs::read(&path).unwrap();
        // ExifTool 13.64 -overwrite_original -IFD0:Artist=Metagambar.
        assert_eq!(md5_hex(&output), "2d078b38a5f322dd89584acb89e213c9");
        let scan = output
            .windows(2)
            .position(|bytes| bytes == b"\xff\xda")
            .unwrap();
        assert_eq!(&output[scan..], &input[232..]);
        let metadata = read_path(&path, &ReadOptions::default()).unwrap();
        check_alias(&metadata);
        assert_eq!(metadata.get(&artist).unwrap().display_value(), "Metagambar");
        rewrite_path(&path, &path, &edit, &options, false).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), output);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn reads_lfr_alias_and_embedded_lytro_preview() {
    use prasasti_gambar::read_path;

    let mut bytes =
        include_bytes!("../../../../sandbox/exiftool-13.70/t/images/Lytro.lfp").to_vec();
    let preview = include_bytes!("../../../../sandbox/exiftool-13.70/t/images/Writer.jpg");
    bytes.extend_from_slice(b"\x89LFC\r\n\x1a\n\0\0\0\0");
    bytes.extend_from_slice(&u32::try_from(preview.len()).unwrap().to_be_bytes());
    bytes.extend_from_slice(&[0; 80]);
    bytes.extend_from_slice(preview);
    bytes.resize(bytes.len().next_multiple_of(16), 0);

    let path =
        std::env::temp_dir().join(format!("prasasti-gambar-lytro-{}.lfr", std::process::id()));
    std::fs::write(&path, bytes).unwrap();
    let metadata = read_path(&path, &Default::default()).unwrap();
    std::fs::remove_file(path).unwrap();
    // ExifTool 13.64 reports LFP and returns the JPEG verbatim for -b -EmbeddedImage.
    let file_type = metadata.get(&TagSelector::named("FileType")).unwrap();
    assert_eq!(file_type.display_value(), "LFP");
    let image = metadata
        .get(&TagSelector::qualified(Group::Lytro, "EmbeddedImage"))
        .unwrap();
    assert_eq!(image.binary_value().unwrap(), Some(preview.as_slice()));
}

#[test]
fn reads_and_writes_extended_png_textual_dates_and_chunks() {
    use prasasti_gambar::{EditOutcome, ReadOptions};

    let chunk = |id: &[u8; 4], payload: &[u8]| -> Vec<u8> {
        let mut body = id.to_vec();
        body.extend_from_slice(payload);
        let mut out = u32::try_from(payload.len()).unwrap().to_be_bytes().to_vec();
        out.extend_from_slice(&body);
        out.extend_from_slice(&crc32fast::hash(&body).to_be_bytes());
        out
    };

    let image = include_bytes!("../data/animated.png");
    let plan = EditPlan::from([
        Edit::set(TagSelector::named("CreationTime"), "2020:01:02 03:04:05"),
        Edit::set(
            TagSelector::qualified(Group::Png, "CreateDate"),
            "2020:01:02 03:04:05+02:00",
        ),
        Edit::set(
            TagSelector::qualified(Group::Png, "ModDate"),
            "2021:05:06 07:08:09Z",
        ),
        Edit::set(TagSelector::named("TimeStamp"), "2022:01:01 00:00:00"),
    ]);
    let mut out = Vec::new();
    let report = rewrite(
        &mut Cursor::new(image),
        &mut out,
        &plan,
        &WriteOptions::default(),
    )
    .unwrap();
    assert_eq!(report.outcomes(), &[EditOutcome::Applied; 4]);
    // Matches ExifTool 13.64 byte for byte.
    assert_eq!(md5_hex(&out), "e61011d45baa6d4503fe27026fad5fb2");

    let metadata = read_bytes(&out, &ReadOptions::default()).unwrap();
    for (name, expected) in [
        ("CreationTime", "2020:01:02 03:04:05"),
        ("CreateDate", "2020:01:02 03:04:05+02:00"),
        ("ModDate", "2021:05:06 07:08:09Z"),
        ("TimeStamp", "2022:01:01 00:00:00"),
    ] {
        assert_eq!(
            metadata
                .get(&TagSelector::qualified(Group::Png, name))
                .unwrap()
                .display_value(),
            expected
        );
    }

    // Read RFC-1123 Creation Time, unknown tEXt keys, cICP, sCAL, sTER, and vpAg.
    let iend = image.len() - 12;
    let mut extended = image[..iend].to_vec();
    extended.extend(chunk(b"cICP", &[9, 16, 9, 1]));
    extended.extend(chunk(b"sCAL", b"\x010.001\x000.002"));
    extended.extend(chunk(b"sTER", &[1]));
    extended.extend(chunk(b"vpAg", &[0, 0, 0, 100, 0, 0, 0, 200, 1]));
    extended.extend(chunk(
        b"tEXt",
        b"Creation Time\0Mon, 1 Jan 2018 12:10:22 EST",
    ));
    extended.extend(chunk(b"tEXt", b"foo bar\0hello world"));
    extended.extend(&image[iend..]);

    let meta = read_bytes(&extended, &ReadOptions::default()).unwrap();
    for (name, expected) in [
        ("ColorPrimaries", "BT.2020, BT.2100"),
        ("TransferCharacteristics", "SMPTE ST 2084, ITU BT.2100 PQ"),
        (
            "MatrixCoefficients",
            "BT.2020 non-constant luminance, BT.2100 YCbCr",
        ),
        ("VideoFullRangeFlag", "1"),
        ("SubjectUnits", "meters"),
        ("SubjectPixelWidth", "0.001"),
        ("SubjectPixelHeight", "0.002"),
        ("StereoMode", "Diverging-fuse Layout"),
        ("VirtualImageWidth", "100"),
        ("VirtualImageHeight", "200"),
        ("VirtualPageUnits", "1"),
        ("CreationTime", "2018:01:01 12:10:22-05:00"),
        ("FooBar", "hello world"),
    ] {
        assert_eq!(
            meta.get(&TagSelector::qualified(Group::Png, name))
                .unwrap_or_else(|| panic!("{name}"))
                .display_value(),
            expected,
            "{name}"
        );
    }
    assert_eq!(
        meta.get(&TagSelector::qualified(Group::Png, "ColorPrimaries"))
            .unwrap()
            .location(),
        "PNG-cICP"
    );
}

// items 1 to 3 and an entity group 4: a new item cannot reuse the group's ID,
// which breaks the HDR image in Safari; ExifTool 13.70 gives it 5
#[test]
fn numbers_new_heif_items_past_entity_groups() {
    let source = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../sandbox/exiftool-13.70/t/images/QuickTime.avif"
    ))
    .unwrap();
    let plan = EditPlan::from([Edit::set(TagSelector::qualified(Group::Xmp, "Title"), "x")]);
    let mut output = Vec::new();
    rewrite(
        &mut Cursor::new(source),
        &mut output,
        &plan,
        &WriteOptions::default(),
    )
    .unwrap();
    // the version 2 `infe` of each item: ID, protection index, then type
    let item = |id: u16| {
        let mut entry = b"infe\x02\0\0\x01".to_vec();
        entry.extend(id.to_be_bytes());
        entry.extend(b"\0\0mime");
        output.windows(entry.len()).any(|found| found == entry)
    };
    assert!(item(5) && !item(4));
}
