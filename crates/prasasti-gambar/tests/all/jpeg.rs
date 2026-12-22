use std::io::Cursor;

use prasasti_gambar::{
    ByteOrder, Edit, EditOutcome, EditPlan, Error, Group, Rational, ReadOptions, TagSelector,
    Value, WriteOptions, read_bytes, rewrite,
};

// A small JPEG marker stream with a JFIF header, scan data, a stuffed FF
// byte, and a restart marker. The metadata library never decodes the pixels.
const JPEG: &[u8] = &[
    0xff, 0xd8, 0xff, 0xe0, 0, 16, b'J', b'F', b'I', b'F', 0, 1, 2, 1, 0, 72, 0, 72, 0, 0, 0xff,
    0xc0, 0, 11, 8, 0, 8, 0, 16, 1, 1, 0x11, 0, 0xff, 0xda, 0, 8, 1, 1, 0, 0, 63, 0, 0x21, 0xff, 0,
    0x42, 0xff, 0xd0, 0x51, 0xff, 0xd9,
];

fn with_exif(tiff: &[u8]) -> Vec<u8> {
    let mut image = JPEG[..2].to_vec();
    image.extend([0xff, 0xe1]);
    image.extend(u16::try_from(tiff.len() + 8).unwrap().to_be_bytes());
    image.extend(b"Exif\0\0");
    image.extend(tiff);
    image.extend(&JPEG[2..]);
    image
}

#[test]
fn round_trips_exact_gps_values_and_selects_signed_coordinates() {
    let angle = Value::List(vec![
        Rational::new(55, 1).into(),
        Rational::new(10, 1).into(),
        Rational::new(3, 2).into(),
    ]);
    let plan = EditPlan::from([
        Edit::set(TagSelector::named("Artist"), "Ada"),
        Edit::set(TagSelector::named("GPSLatitude"), angle.clone()),
        Edit::set(TagSelector::named("GPSLatitudeRef"), "S"),
    ]);
    let mut bytes = Vec::new();
    let mut options = WriteOptions::default();
    options.new_exif_byte_order = ByteOrder::Little;
    let report = rewrite(&mut Cursor::new(JPEG), &mut bytes, &plan, &options).unwrap();
    assert_eq!(report.outcomes(), &[EditOutcome::Applied; 3]);
    assert_eq!(&bytes[..20], &JPEG[..20]);
    assert_eq!(&bytes[30..34], b"II\x2a\0");
    assert!(bytes.ends_with(&JPEG[20..]));

    let info = read_bytes(&bytes, &ReadOptions::default()).unwrap();
    assert_eq!(
        info.get(&TagSelector::named("Artist")).unwrap().value(),
        &"Ada".into()
    );
    let gps = info
        .get(&TagSelector::qualified(Group::Gps, "GPSLatitude"))
        .unwrap();
    assert_eq!(gps.raw_value(), &angle);
    assert_eq!(gps.display_value(), "55 deg 10' 1.50\"");
    let signed = info.get(&TagSelector::named("GPSLatitude")).unwrap();
    assert_eq!(signed.group(), Group::Composite);
    assert_eq!(signed.display_value(), "55 deg 10' 1.50\" S");
}

#[test]
fn no_op_preserves_original_and_explicit_groups_keep_occurrences() {
    let remove = EditPlan::from([Edit::remove(TagSelector::named("Artist"))]);
    let mut bytes = Vec::new();
    let report = rewrite(
        &mut Cursor::new(JPEG),
        &mut bytes,
        &remove,
        &Default::default(),
    )
    .unwrap();
    assert_eq!(report.outcomes(), &[EditOutcome::Absent]);
    assert_eq!(bytes, JPEG);

    let plan = EditPlan::from([
        Edit::set(TagSelector::qualified(Group::Ifd0, "Artist"), "main"),
        Edit::set(TagSelector::qualified(Group::Ifd1, "Artist"), "thumbnail"),
    ]);
    bytes.clear();
    rewrite(
        &mut Cursor::new(JPEG),
        &mut bytes,
        &plan,
        &Default::default(),
    )
    .unwrap();
    let image = read_bytes(&bytes, &Default::default()).unwrap();
    let selector = TagSelector::named("ARTIST");
    assert_eq!(
        image
            .select(&selector)
            .map(|tag| tag.group())
            .collect::<Vec<_>>(),
        [Group::Ifd0, Group::Ifd1],
    );
    assert_eq!(image.get(&selector).unwrap().value(), &"main".into());

    let remove_thumbnail_artist =
        EditPlan::from([Edit::remove(TagSelector::qualified(Group::Ifd1, "Artist"))]);
    let mut removed = Vec::new();
    rewrite(
        &mut Cursor::new(&bytes),
        &mut removed,
        &remove_thumbnail_artist,
        &Default::default(),
    )
    .unwrap();
    let main_artist = EditPlan::from([Edit::set(TagSelector::named("Artist"), "main")]);
    let mut expected = Vec::new();
    rewrite(
        &mut Cursor::new(JPEG),
        &mut expected,
        &main_artist,
        &Default::default(),
    )
    .unwrap();
    assert_eq!(removed, expected);
}

#[test]
fn malformed_exif_is_reported_and_rewrite_preflight_leaves_output_empty() {
    let cyclic = with_exif(b"II\x2a\0\x08\0\0\0\0\0\x08\0\0\0");
    let info = read_bytes(&cyclic, &Default::default()).unwrap();
    assert_eq!(info.diagnostics().len(), 1);
    assert_eq!(
        info.get(&TagSelector::named("ImageWidth"))
            .unwrap()
            .value()
            .as_u64(),
        Some(16)
    );
    let plan = EditPlan::from([Edit::set(TagSelector::named("Artist"), "Ada")]);
    let mut bytes = Vec::new();
    assert!(matches!(
        rewrite(
            &mut Cursor::new(&cyclic),
            &mut bytes,
            &plan,
            &Default::default()
        ),
        Err(Error::InvalidExif(_)),
    ));
    assert!(bytes.is_empty());
}

#[test]
fn writes_and_reads_multi_segment_exif() {
    // too large for one APP1 segment: the reference continues it in a second
    let artist = "a".repeat(65535);
    let plan = EditPlan::from([Edit::set(TagSelector::named("Artist"), artist.as_str())]);
    let mut bytes = Vec::new();
    let report = rewrite(
        &mut Cursor::new(JPEG),
        &mut bytes,
        &plan,
        &Default::default(),
    )
    .unwrap();
    assert_eq!(
        report.warnings(),
        [
            "[minor] Writing large value for Artist",
            "[minor] Creating multi-segment EXIF"
        ]
    );
    let exif_segments = bytes
        .windows(10)
        .filter(|w| w[..2] == [0xff, 0xe1] && &w[4..] == b"Exif\0\0");
    assert_eq!(exif_segments.count(), 2);
    let info = read_bytes(&bytes, &Default::default()).unwrap();
    assert_eq!(
        info.diagnostics()[0].message,
        "[minor] File contains multi-segment EXIF"
    );
    let read = info.get(&TagSelector::named("Artist")).unwrap().value();
    assert_eq!(read, &Value::Text(artist));
}

#[test]
fn truncated_headers_do_not_hide_malformed_input() {
    let truncated = &JPEG[..10];
    assert!(matches!(
        read_bytes(truncated, &Default::default()),
        Err(Error::InvalidJpeg(_))
    ));
    assert!(matches!(
        read_bytes(b"no JPEG here", &Default::default()),
        Err(Error::UnsupportedFormat)
    ));
    let mut options = ReadOptions::default();
    options.max_metadata_bytes = 0;
    assert!(matches!(
        read_bytes(JPEG, &options),
        Err(Error::LimitExceeded("JPEG metadata bytes"))
    ));
}

#[test]
fn iptc_edits_create_then_remove_the_photoshop_segment() {
    let keywords = TagSelector::named("Keywords");
    let words = Value::List(vec!["a".into(), "b".into()]);
    let plan = EditPlan::from([
        Edit::set(keywords.clone(), words.clone()),
        Edit::set(TagSelector::named("DateCreated"), "2026:01:02"),
    ]);
    let mut created = Vec::new();
    let report = rewrite(
        &mut Cursor::new(JPEG),
        &mut created,
        &plan,
        &Default::default(),
    )
    .unwrap();
    assert_eq!(report.outcomes(), &[EditOutcome::Applied; 2]);
    // APP13 goes after the JFIF segment and the rest is untouched
    assert_eq!(&created[..20], &JPEG[..20]);
    assert_eq!(&created[20..22], &[0xff, 0xed]);
    assert!(created.ends_with(&JPEG[20..]));

    let info = read_bytes(&created, &ReadOptions::default()).unwrap();
    let tag = info.get(&keywords).unwrap();
    assert_eq!(tag.group(), Group::Iptc);
    assert!(tag.is_list());
    assert_eq!(tag.value(), &words);
    let date = info.get(&TagSelector::named("DateCreated")).unwrap();
    assert_eq!(date.value(), &"2026:01:02".into());
    assert!(info.get(&TagSelector::named("CurrentIPTCDigest")).is_some());

    let plan = EditPlan::from([
        Edit::remove(TagSelector::qualified(Group::Iptc, "Keywords")),
        Edit::remove(TagSelector::named("DateCreated")),
    ]);
    let mut removed = Vec::new();
    rewrite(
        &mut Cursor::new(&created),
        &mut removed,
        &plan,
        &Default::default(),
    )
    .unwrap();
    assert_eq!(removed, JPEG);
}

#[test]
fn rejects_invalid_iptc_values() {
    let plan = EditPlan::from([Edit::set(TagSelector::named("Urgency"), "high")]);
    let error = rewrite(
        &mut Cursor::new(JPEG),
        &mut Vec::new(),
        &plan,
        &Default::default(),
    );
    assert!(matches!(error, Err(Error::InvalidValue { .. })));
}

#[test]
fn reads_unknown_iptc_datasets_when_requested() {
    let mut block = Vec::new();
    for (record, id, data) in [
        (1, 0, &b"\0\x04"[..]),
        (2, 0, b"\0\x04"),
        (2, 222, b"caf\xe9\0!"),
        (2, 223, b"\0\x02"),
        (7, 222, b"pre"),
        (240, 224, b"tag"),
    ] {
        block.extend([0x1c, record, id, 0, u8::try_from(data.len()).unwrap()]);
        block.extend(data);
    }
    let mut app13 = b"Photoshop 3.0\0".to_vec();
    app13.extend(b"8BIM\x04\x04\0\0");
    app13.extend(u32::try_from(block.len()).unwrap().to_be_bytes());
    app13.extend(&block);
    app13.resize(app13.len().next_multiple_of(2), 0);
    let mut image = JPEG[..2].to_vec();
    image.extend([0xff, 0xed]);
    image.extend(u16::try_from(app13.len() + 2).unwrap().to_be_bytes());
    image.extend(app13);
    image.extend(&JPEG[2..]);

    let known = read_bytes(&image, &ReadOptions::default()).unwrap();
    let mut options = ReadOptions::default();
    options.unknown_tags = true;
    let expanded = read_bytes(&image, &options).unwrap();
    for (name, value) in [
        ("IPTC_ApplicationRecord_222", "caf?!".into()),
        ("IPTC_ApplicationRecord_223", Value::Unsigned(2)),
        ("IPTC_PreObjectData_222", "pre".into()),
        ("IPTC_FotoStation_224", "tag".into()),
    ] {
        let selector = TagSelector::qualified(Group::Iptc, name);
        assert!(known.get(&selector).is_none());
        assert_eq!(expanded.get(&selector).unwrap().value(), &value);
    }
}

#[test]
fn xmp_edits_create_then_remove_the_xmp_segment() {
    let subject = TagSelector::qualified(Group::Xmp, "Subject");
    let words = Value::List(vec!["a".into(), "b".into()]);
    let plan = EditPlan::from([
        Edit::set(subject.clone(), words.clone()),
        Edit::set(TagSelector::qualified(Group::Xmp, "Title"), "T"),
    ]);
    let mut created = Vec::new();
    let report = rewrite(
        &mut Cursor::new(JPEG),
        &mut created,
        &plan,
        &Default::default(),
    )
    .unwrap();
    assert_eq!(report.outcomes(), &[EditOutcome::Applied; 2]);
    assert!(created.ends_with(&JPEG[20..]));

    let info = read_bytes(&created, &ReadOptions::default()).unwrap();
    let tag = info.get(&subject).unwrap();
    assert_eq!(tag.location(), "XMP-dc");
    assert_eq!(tag.value(), &words);
    let toolkit = info.get(&TagSelector::named("XMPToolkit")).unwrap();
    assert!(toolkit.value().to_string().starts_with("prasasti-gambar "));

    let plan = EditPlan::from([
        Edit::remove(subject),
        Edit::remove(TagSelector::qualified(Group::Xmp, "Title")),
    ]);
    let mut removed = Vec::new();
    rewrite(
        &mut Cursor::new(&created),
        &mut removed,
        &plan,
        &Default::default(),
    )
    .unwrap();
    assert_eq!(removed, JPEG);
}

#[test]
fn reads_the_mpf_index_and_preview_image() {
    // a JPEG with an MPF index and a second JPEG after it, which the
    // reference reads as below
    let data = include_bytes!("../data/mpf.jpg");
    let info = read_bytes(data, &ReadOptions::default()).unwrap();
    let mpf: Vec<(&str, String, String)> = info
        .tags()
        .iter()
        .filter(|tag| tag.group() == Group::Mpf)
        .map(|tag| (tag.location(), tag.name().to_owned(), tag.display_value()))
        .collect();
    fn row<'a>(location: &'a str, name: &str, value: &str) -> (&'a str, String, String) {
        (location, name.to_owned(), value.to_owned())
    }
    assert_eq!(
        &mpf[..5],
        &[
            row("MPF0", "MPFVersion", "0100"),
            row("MPF0", "NumberOfImages", "2"),
            row("MPImage1", "MPImageFlags", "Representative image"),
            row("MPImage1", "MPImageFormat", "JPEG"),
            row("MPImage1", "MPImageType", "Baseline MP Primary Image"),
        ]
    );
    assert!(mpf.contains(&row("MPImage2", "MPImageStart", "137")));
    let preview = info.get(&TagSelector::named("PreviewImage")).unwrap();
    assert_eq!(preview.location(), "MPImage2");
    assert_eq!(preview.value(), &Value::Bytes(data[137..].to_vec()));
}

#[test]
fn trailers_are_copied() {
    let mut trailer = JPEG.to_vec();
    trailer.extend(b"unknown trailer");
    let plan = EditPlan::from([Edit::set(TagSelector::named("Artist"), "A")]);
    let mut edited = Vec::new();
    rewrite(
        &mut Cursor::new(&trailer),
        &mut edited,
        &plan,
        &Default::default(),
    )
    .unwrap();
    assert!(edited.ends_with(b"\xff\xd9unknown trailer"));
}

#[test]
fn reads_and_edits_duplicate_iptc_resources_in_jpeg_app13() {
    use md5::{Digest, Md5};

    let combined = include_bytes!("../data/jpeg-multiple-iptc-resources.jpg").as_slice();
    let separate = include_bytes!("../data/jpeg-separate-iptc-resources.jpg").as_slice();
    let city = TagSelector::qualified(Group::Iptc, "City");
    let digest = TagSelector::named("CurrentIPTCDigest");
    for source in [combined, separate] {
        let info = read_bytes(source, &Default::default()).unwrap();
        let copies = info
            .select(&city)
            .map(|tag| (tag.location(), tag.display_value()));
        assert_eq!(
            copies.collect::<Vec<_>>(),
            [
                ("IPTC", "First Place".into()),
                ("IPTC2", "Second Place".into())
            ]
        );
        assert_eq!(info.get(&city).unwrap().display_value(), "First Place");
        assert_eq!(
            info.get(&digest).unwrap().display_value(),
            "6a7dcf552e458ef9b0aabae4a937c5ff"
        );
    }

    for (source, edits, digest, warnings) in [
        (
            combined,
            EditPlan::from([
                Edit::set(TagSelector::named("City"), "Changed"),
                Edit::set(
                    TagSelector::qualified(Group::Photoshop, "IPTCDigest"),
                    "new",
                ),
            ]),
            "f3d6650c84063eab955bfda28639f0e9",
            &[][..],
        ),
        (
            combined,
            EditPlan::from([Edit::set(
                TagSelector::qualified(Group::Iptc, "Headline"),
                "Added",
            )]),
            "10352d63b72bc2461825beaa58d4c665",
            &[],
        ),
        (
            combined,
            EditPlan::from([Edit::remove(city)]),
            "51c2b74d699b80ac8c2d8f6e3570aff1",
            &[],
        ),
        (
            separate,
            EditPlan::from([Edit::set(TagSelector::named("City"), "Changed")]),
            "a580621c0319cc0618b15e6f4eb108a8",
            &["Multiple Photoshop records"],
        ),
    ] {
        let mut out = Vec::new();
        let report = rewrite(
            &mut Cursor::new(source),
            &mut out,
            &edits,
            &Default::default(),
        )
        .unwrap();
        assert_eq!(report.warnings(), warnings);
        let actual: String = Md5::digest(&out)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(actual, digest);
        // The fixture has no metadata after APP13.
        let scan = |bytes: &[u8]| {
            bytes
                .windows(2)
                .position(|pair| pair == b"\xff\xc0")
                .unwrap()
        };
        assert_eq!(out[scan(&out)..], source[scan(source)..]);
    }
}

/// `data/mpf.jpg` with an XMP segment after its MPF index, whose second
/// image the index points at: the original one after the JPEG, or a fake
/// one inside the XMP. Returns the file and that image's offset.
fn mpf_with_xmp(fake_inside: bool) -> (Vec<u8>, usize) {
    let data = include_bytes!("../data/mpf.jpg");
    // the MPF index ends at 0x6e; its TIFF header is at 28 and the second
    // image's length and start fields are at 0x62 and 0x66
    let mut xmp = b"http://ns.adobe.com/xap/1.0/\0\xff\xd8\xff\xd9".to_vec();
    xmp.extend(b"<x:xmpmeta xmlns:x='adobe:ns:meta/'></x:xmpmeta>");
    let mut file = data[..0x6e].to_vec();
    file.extend([0xff, 0xe1]);
    file.extend(u16::try_from(xmp.len() + 2).unwrap().to_be_bytes());
    let fake = file.len() + 29;
    file.extend(&xmp);
    file.extend(&data[0x6e..]);
    let image = if fake_inside {
        file[0x62..0x66].copy_from_slice(&4u32.to_be_bytes());
        fake
    } else {
        137 + xmp.len() + 4
    };
    file[0x66..0x6a].copy_from_slice(&u32::try_from(image - 28).unwrap().to_be_bytes());
    (file, image)
}

#[test]
fn edits_before_the_mpf_index_keep_its_offsets() {
    let data = include_bytes!("../data/mpf.jpg");
    // new EXIF goes after JFIF, before the MPF index, so the offsets hold;
    // the reference writes the same bytes for `-Artist=A`
    let plan = EditPlan::from([Edit::set(TagSelector::named("Artist"), "A")]);
    let mut edited = Vec::new();
    rewrite(
        &mut Cursor::new(data),
        &mut edited,
        &plan,
        &Default::default(),
    )
    .unwrap();
    assert_eq!(edited, include_bytes!("../data/mpf-artist.jpg"));
    let info = read_bytes(&edited, &ReadOptions::default()).unwrap();
    let preview = info.get(&TagSelector::named("PreviewImage")).unwrap();
    assert_eq!(preview.value(), &Value::Bytes(data[137..].to_vec()));
}

#[test]
fn repairs_mpf_offsets_when_a_segment_after_the_index_grows() {
    let (file, image) = mpf_with_xmp(false);
    let before = read_bytes(&file, &ReadOptions::default()).unwrap();
    let second = file[image..].to_vec();
    assert_eq!(
        before
            .get(&TagSelector::named("PreviewImage"))
            .unwrap()
            .value(),
        &Value::Bytes(second.clone())
    );
    // the reference copies the index unchanged here and loses the image
    let plan = EditPlan::from([Edit::set(TagSelector::qualified(Group::Xmp, "Title"), "T")]);
    let mut edited = Vec::new();
    rewrite(
        &mut Cursor::new(&file),
        &mut edited,
        &plan,
        &Default::default(),
    )
    .unwrap();
    let grown = edited.len() - file.len();
    assert!(grown > 0);
    let info = read_bytes(&edited, &ReadOptions::default()).unwrap();
    let preview = info.get(&TagSelector::named("PreviewImage")).unwrap();
    assert_eq!(preview.value(), &Value::Bytes(second));
    // only the start field of the index changes, in place
    let field = u32::try_from(image - 28 + grown).unwrap();
    assert_eq!(edited[0x66..0x6a], field.to_be_bytes());
    assert_eq!(edited[..0x66], file[..0x66]);
    assert_eq!(edited[0x6a..0x6e], file[0x6a..0x6e]);
}

#[test]
fn leaves_offsets_of_mpf_images_in_a_removed_trailer() {
    // the reference copies the index unchanged for `-XMP:Title=T
    // -Trailer:All=`, and so does this writer once the images are gone
    let (file, image) = mpf_with_xmp(false);
    let plan = EditPlan::from([
        Edit::set(TagSelector::qualified(Group::Xmp, "Title"), "T"),
        Edit::remove(TagSelector::qualified(Group::Trailer, "All")),
    ]);
    let mut edited = Vec::new();
    rewrite(
        &mut Cursor::new(&file),
        &mut edited,
        &plan,
        &Default::default(),
    )
    .unwrap();
    assert_eq!(edited[0x14..0x6e], file[0x14..0x6e]);
    // the trailer with the second image is gone
    assert!(file.ends_with(&file[image..]) && !edited.ends_with(&file[image..]));
}

#[test]
fn refuses_edits_inside_an_mpf_image() {
    let (file, _) = mpf_with_xmp(true);
    let plan = EditPlan::from([Edit::set(TagSelector::qualified(Group::Xmp, "Title"), "T")]);
    let result = rewrite(
        &mut Cursor::new(&file),
        &mut Vec::new(),
        &plan,
        &Default::default(),
    );
    assert!(
        matches!(
            result,
            Err(Error::UnsafeRewrite("an edit inside an MPF image"))
        ),
        "{result:?}"
    );
}

#[test]
fn refuses_to_move_a_trailer_that_maker_notes_may_point_into() {
    // IFD0 points to an EXIF IFD that holds a four-byte maker note
    let mut tiff = b"II\x2a\0\x08\0\0\0".to_vec();
    tiff.extend(b"\x01\0\x69\x87\x04\0\x01\0\0\0\x1a\0\0\0\0\0\0\0");
    tiff.extend(b"\x01\0\x7c\x92\x07\0\x04\0\0\0abcd\0\0\0\0");
    let mut data = with_exif(&tiff);
    data.extend(b"preview image");
    let plan = EditPlan::from([Edit::set(TagSelector::qualified(Group::Xmp, "Title"), "T")]);
    let result = rewrite(
        &mut Cursor::new(&data),
        &mut Vec::new(),
        &plan,
        &Default::default(),
    );
    assert!(matches!(result, Err(Error::UnsafeRewrite(_))), "{result:?}");
}

#[test]
fn clears_the_mpf_index_and_keeps_the_secondary_image() {
    let original = include_bytes!("../data/mpf.jpg");
    let selector = TagSelector::qualified(Group::Mpf, "All");
    let edits = EditPlan::from([Edit::remove(selector.clone()), Edit::remove(selector)]);
    let mut edited = Vec::new();
    let report = rewrite(
        &mut Cursor::new(original),
        &mut edited,
        &edits,
        &Default::default(),
    )
    .unwrap();
    assert_eq!(
        report.outcomes(),
        &[EditOutcome::Applied, EditOutcome::Absent]
    );
    // ExifTool 13.64 -MPF:All= removes the index from the main image.
    assert_eq!(edited, include_bytes!("../data/mpf-cleared.jpg"));
    assert!(edited.ends_with(&original[137..]));
    let image = read_bytes(&edited, &Default::default()).unwrap();
    assert!(image.tags().iter().all(|tag| tag.group() != Group::Mpf));
}

#[test]
fn extracts_and_preserves_a_google_gain_map_trailer() {
    use md5::{Digest, Md5};

    let source = include_bytes!("../data/google-gain-map.jpg");
    let expected_map = &source[source.len() - 633..];
    let map = TagSelector::qualified(Group::Trailer, "GainMapImage");
    let original = read_bytes(source, &Default::default()).unwrap();
    assert_eq!(
        original.get(&map).unwrap().binary_value().unwrap(),
        Some(expected_map)
    );

    let edit = EditPlan::from([Edit::set(
        TagSelector::qualified(Group::Ifd0, "Artist"),
        "Frames",
    )]);
    let mut updated = Vec::new();
    rewrite(
        &mut Cursor::new(source),
        &mut updated,
        &edit,
        &Default::default(),
    )
    .unwrap();
    assert_eq!(
        Md5::digest(&updated)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>(),
        "326fef17374c81ff8a3cc2c5f6718f19"
    );
    assert!(updated.ends_with(expected_map));

    let edit = EditPlan::from([Edit::remove(TagSelector::qualified(Group::Trailer, "All"))]);
    updated.clear();
    rewrite(
        &mut Cursor::new(source),
        &mut updated,
        &edit,
        &Default::default(),
    )
    .unwrap();
    assert_eq!(
        Md5::digest(&updated)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>(),
        "3d4068fa4cf99f69cc8a65c68bc5a727"
    );
}

#[test]
fn strips_and_adds_metadata_around_an_adobe_app14_segment() {
    // APP14 carries the colour transform; the reference protects it from
    // deletion, so every metadata change must copy it byte for byte
    let tiff = [
        b'M', b'M', 0, 42, 0, 0, 0, 8, 0, 1, 0x01, 0x3b, 0, 2, 0, 0, 0, 4, b'A', b'd', b'a', 0, 0,
        0, 0, 0,
    ];
    let adobe = [
        0xff, 0xee, 0, 14, b'A', b'd', b'o', b'b', b'e', 0, 100, 0, 0, 0, 0, 1,
    ];
    let mut image = with_exif(&tiff);
    let at = 4 + usize::from(u16::from_be_bytes([image[4], image[5]]));
    image.splice(at..at, adobe);
    let count = |bytes: &[u8]| bytes.windows(adobe.len()).filter(|w| *w == adobe).count();
    assert_eq!(count(&image), 1);

    let mut stage = image;
    for plan in [
        EditPlan::from([Edit::ClearExif]),
        EditPlan::from([
            Edit::set(TagSelector::qualified(Group::Xmp, "Title"), "Kept"),
            Edit::set(TagSelector::qualified(Group::Iptc, "City"), "Kept"),
        ]),
        EditPlan::from([
            Edit::remove(TagSelector::qualified(Group::Xmp, "Title")),
            Edit::remove(TagSelector::qualified(Group::Iptc, "City")),
        ]),
    ] {
        let mut output = Vec::new();
        rewrite(
            &mut Cursor::new(&stage),
            &mut output,
            &plan,
            &WriteOptions::default(),
        )
        .unwrap();
        assert_eq!(count(&output), 1, "APP14 lost or duplicated");
        stage = output;
    }
    // with everything else stripped, only the JFIF header, APP14 and the image remain
    let mut expected = JPEG[..2].to_vec();
    expected.extend(adobe);
    expected.extend(&JPEG[2..]);
    assert_eq!(stage, expected);
}

#[test]
fn edits_every_exif_segment_as_the_reference() {
    // Artist in the first EXIF segment, Copyright in the second; the
    // expected files are ExifTool's output for `-Artist=new` and `-Copyright=`
    let original = include_bytes!("../data/two-exif.jpg");
    let edit = |edit: Edit| {
        let mut output = Vec::new();
        let report = rewrite(
            &mut Cursor::new(original),
            &mut output,
            &EditPlan::from([edit]),
            &Default::default(),
        )
        .unwrap();
        (output, report)
    };
    let (output, report) = edit(Edit::set(TagSelector::named("Artist"), "new"));
    assert_eq!(output, include_bytes!("../data/two-exif-artist.jpg"));
    assert_eq!(report.warnings(), ["Multiple APP1 EXIF records"]);
    let (output, report) = edit(Edit::remove(TagSelector::named("Copyright")));
    assert_eq!(output, include_bytes!("../data/two-exif-no-copyright.jpg"));
    assert_eq!(report.outcomes(), [EditOutcome::Applied]);
}

#[test]
fn edits_split_exif_as_one_block() {
    // the first IFD0 is split over two segments, the second has its own TIFF
    // header; the expected file is ExifTool's output for `-Artist=x`
    let mut output = Vec::new();
    let plan = EditPlan::from([Edit::set(TagSelector::named("Artist"), "x")]);
    let original = include_bytes!("../data/split-exif.jpg");
    let report = rewrite(
        &mut Cursor::new(original),
        &mut output,
        &plan,
        &Default::default(),
    )
    .unwrap();
    assert_eq!(output, include_bytes!("../data/split-exif-artist.jpg"));
    assert_eq!(
        report.warnings(),
        [
            "[minor] File contains multi-segment EXIF",
            "Multiple APP1 EXIF records"
        ]
    );
}

#[test]
fn edits_each_modern_photoshop_record_and_preserves_legacy_app13() {
    let city = TagSelector::qualified(Group::Iptc, "City");
    let set_city = Edit::set(city.clone(), "New");
    let digest = Edit::set(
        TagSelector::qualified(Group::Photoshop, "IPTCDigest"),
        "new",
    );
    let both = EditPlan::from([set_city.clone(), digest.clone()]);
    let repeated = include_bytes!("../data/dup-app13.jpg").as_slice();
    let legacy = include_bytes!("../data/legacy-app13.jpg").as_slice();

    for (input, plan, expected, duplicate) in [
        (
            repeated,
            EditPlan::from([Edit::remove(city.clone())]),
            include_bytes!("../data/dup-app13-no-city.jpg").as_slice(),
            true,
        ),
        (
            repeated,
            EditPlan::from([digest]),
            include_bytes!("../data/dup-app13-digest.jpg").as_slice(),
            true,
        ),
        (
            repeated,
            both.clone(),
            include_bytes!("../data/dup-app13-city-and-digest.jpg").as_slice(),
            true,
        ),
        (
            include_bytes!("../data/mixed-app13.jpg").as_slice(),
            EditPlan::from([set_city]),
            include_bytes!("../data/mixed-app13-city.jpg").as_slice(),
            false,
        ),
        (
            legacy,
            both,
            include_bytes!("../data/legacy-app13-city-and-digest.jpg").as_slice(),
            false,
        ),
    ] {
        let mut output = Vec::new();
        let report = rewrite(
            &mut Cursor::new(input),
            &mut output,
            &plan,
            &Default::default(),
        )
        .unwrap();
        assert_eq!(output, expected);
        assert!(
            report
                .outcomes()
                .iter()
                .all(|outcome| *outcome == EditOutcome::Applied)
        );
        assert_eq!(
            report
                .warnings()
                .iter()
                .any(|warning| warning == "Multiple Photoshop records"),
            duplicate
        );
    }

    let mut output = Vec::new();
    let report = rewrite(
        &mut Cursor::new(legacy),
        &mut output,
        &EditPlan::from([Edit::remove(city)]),
        &Default::default(),
    )
    .unwrap();
    assert_eq!(report.outcomes(), [EditOutcome::Absent]);
    assert_eq!(output, legacy);
}

#[test]
fn reads_a_oneplus_trailer_and_copies_it_with_the_trailers_before_it() {
    // an MIE trailer, then a OnePlus one: the reference reads both, and a
    // write copies them unchanged, since it stops at the OnePlus trailer
    let mie = include_bytes!("../data/mie/no-meta.bin");
    let one_plus = include_bytes!("../data/oneplus-trailer.bin");
    let image = [JPEG, mie, one_plus].concat();
    let metadata = read_bytes(&image, &ReadOptions::default()).unwrap();
    let printed = |name| {
        metadata
            .get(&TagSelector::qualified(Group::Trailer, name))
            .map(|tag| tag.printed_value().to_string())
    };
    assert_eq!(
        printed("Device").as_deref(),
        Some("0x0102030405 OnePlus 9 Pro")
    );
    assert!(
        printed("JSONInfo")
            .unwrap()
            .starts_with("[{\"name\": \"watermark.device\"")
    );

    let plan = EditPlan::from([Edit::set(
        TagSelector::qualified(Group::Ifd0, "Artist"),
        "x",
    )]);
    let mut output = Vec::new();
    rewrite(
        &mut Cursor::new(&image),
        &mut output,
        &plan,
        &WriteOptions::default(),
    )
    .unwrap();
    assert!(output.ends_with(&[mie.as_slice(), one_plus].concat()));
}

#[test]
fn reads_icc_chunk_sets_like_the_reference() {
    // warnings printed by the reference for each chunk layout
    let icc = include_bytes!("../data/icc-profile.icc");
    let (a, b) = icc.split_at(icc.len() / 2);
    let segment = |number: u8, total: u8, data: &[u8]| {
        let mut body = b"ICC_PROFILE\0".to_vec();
        body.extend([number, total]);
        body.extend(data);
        let mut out = vec![0xff, 0xe2];
        out.extend(u16::try_from(body.len() + 2).unwrap().to_be_bytes());
        out.extend(body);
        out
    };
    for (chunks, warning, read) in [
        (vec![(2, 2, b), (1, 2, a)], None, true),
        (
            vec![(1, 2, a)],
            Some("[minor] Incomplete ICC_Profile record"),
            false,
        ),
        (
            vec![(1, 2, a), (2, 3, b)],
            Some("Invalid or extraneous ICC_Profile chunk(s)"),
            false,
        ),
        (vec![(1, 2, a), (3, 2, b)], None, true),
        (
            vec![(0, 0, &icc[..])],
            Some("ICC_Profile chunk count is zero"),
            true,
        ),
    ] {
        let mut image = JPEG[..2].to_vec();
        for (number, total, data) in &chunks {
            image.extend(segment(*number, *total, data));
        }
        image.extend(&JPEG[2..]);
        let metadata = read_bytes(&image, &ReadOptions::default()).unwrap();
        let warnings: Vec<_> = metadata
            .diagnostics()
            .iter()
            .map(|d| d.message.as_str())
            .collect();
        assert_eq!(
            warnings,
            warning.into_iter().collect::<Vec<_>>(),
            "{:?}",
            chunks.len()
        );
        let found = metadata
            .get(&TagSelector::named("ProfileDescription"))
            .is_some();
        assert_eq!(found, read, "{warnings:?}");
    }
}

#[test]
fn extracts_every_mpf_image_and_skips_those_outside_the_file() {
    // what the reference extracts with `-b`; its plain read has no warning
    let images = |data: &[u8]| {
        let metadata = read_bytes(data, &ReadOptions::default()).unwrap();
        let names: Vec<_> = metadata
            .tags()
            .iter()
            .filter(
                |tag| matches!(tag.value(), Value::Bytes(bytes) if bytes.starts_with(b"\xff\xd8")),
            )
            .map(|tag| tag.name().to_owned())
            .collect();
        let warnings: Vec<_> = metadata
            .diagnostics()
            .iter()
            .map(|d| d.message.clone())
            .collect();
        (names, warnings)
    };
    assert_eq!(
        images(include_bytes!("../data/mpf-three.jpg")),
        (vec!["PreviewImage".into(), "MPImage3".into()], vec![])
    );
    assert_eq!(
        images(include_bytes!("../data/mpf-preview-outside.jpg")),
        (vec!["MPImage3".into()], vec![])
    );
}

#[test]
fn reads_damaged_exif_and_its_values_like_the_reference() {
    // values and warnings printed by the reference for this file
    let image = include_bytes!("../data/exif-damaged.jpg");
    let metadata = read_bytes(image, &ReadOptions::default()).unwrap();
    let warnings: Vec<_> = metadata
        .diagnostics()
        .iter()
        .map(|d| d.message.as_str())
        .collect();
    assert_eq!(
        warnings,
        [
            "Bad offset for IFD0 ImageDescription [x2]",
            "Bad format (99) for IFD0 entry 3",
            "Invalid EXIF text encoding for UserComment",
        ]
    );
    for (group, name, expected) in [
        (Group::Ifd0, "Make", "Maker"),
        (Group::Ifd0, "Artist", "Artist"),
        (Group::Ifd0, "Copyright", "Phot\nEditor"),
        (Group::Ifd0, "XPTitle", "Hi"),
        // the reference's JSON drops the NULs it keeps
        (Group::ExifIfd, "ExifVersion", "\x02\x02"),
        (Group::ExifIfd, "ComponentsConfiguration", "Y, Cb, Cr, -"),
        (Group::ExifIfd, "ExposureCompensation", "+Inf"),
        (Group::ExifIfd, "Flash", "Auto, Fired, Return detected"),
        (Group::ExifIfd, "UserComment", "KONICACamera "),
        (Group::ExifIfd, "SubSecTime", "12"),
        (Group::ExifIfd, "ColorSpace", "Unknown (0x0)"),
        (Group::Gps, "GPSLatitude", ""),
        (Group::Gps, "GPSAltitude", "12 m"),
        (Group::InteropIfd, "InteropIndex", "Unknown (ASCIIR98)"),
        (Group::PrintIm, "PrintIMVersion", "0300"),
    ] {
        let tag = metadata
            .get(&TagSelector::qualified(group, name))
            .unwrap_or_else(|| panic!("{name}"));
        assert_eq!(tag.display_value().replace('\0', ""), expected, "{name}");
    }
    assert!(
        metadata
            .get(&TagSelector::named("PrintIM_0x0001"))
            .is_none()
    );

    let mut unknown = ReadOptions::default();
    unknown.unknown_tags = true;
    let metadata = read_bytes(image, &unknown).unwrap();
    let tag = metadata.get(&TagSelector::named("PrintIM_0x0001")).unwrap();
    assert_eq!(tag.display_value(), "0x00010203");

    // up to four bytes of garbage before the EXIF header
    let mut garbage = image[..4].to_vec();
    let length = u16::from_be_bytes([image[4], image[5]]) + 4;
    garbage.extend(length.to_be_bytes());
    garbage.extend(b"\xff\xe1\x12\x34");
    garbage.extend(&image[6..]);
    let metadata = read_bytes(&garbage, &ReadOptions::default()).unwrap();
    assert_eq!(
        metadata.diagnostics()[0].message,
        "[minor] Unknown garbage at start of EXIF segment"
    );
    assert!(metadata.get(&TagSelector::named("Make")).is_some());
}

#[test]
fn builds_the_optics_and_gps_composites_in_reference_order() {
    // the reference's composites for this file, in its order
    let metadata = read_bytes(
        include_bytes!("../data/exif-optics.jpg"),
        &ReadOptions::default(),
    )
    .unwrap();
    let composites: Vec<_> = metadata
        .tags()
        .iter()
        .filter(|tag| tag.group() == Group::Composite)
        .map(|tag| format!("{}: {}", tag.name(), tag.display_value()))
        .collect();
    assert_eq!(
        composites,
        [
            "Aperture: 2.8",
            "ImageSize: 16x8",
            "Megapixels: 0.000128",
            "ScaleFactor35efl: 1.5",
            "ShutterSpeed: 1/125",
            "GPSAltitude: 123.9 m Below Sea Level",
            "GPSDateTime: 2024:05:06 10:20:30.5Z",
            "GPSLatitude: 33 deg 51' 30.00\" S",
            "GPSLongitude: 151 deg 12' 45.00\" E",
            "CircleOfConfusion: 0.020 mm",
            "DOF: 0.28 m (2.37 - 2.65 m)",
            "FOV: 27.0 deg",
            "FocalLength35efl: 50.0 mm (35 mm equivalent: 75.0 mm)",
            "GPSPosition: 33 deg 51' 30.00\" S, 151 deg 12' 45.00\" E",
            "HyperfocalDistance: 44.57 m",
            "LightValue: 8.9",
        ]
    );
}

#[test]
fn reads_flashpix_streams_from_fpxr_segments() {
    // the reference's tags and warnings for these segments
    let metadata = read_bytes(include_bytes!("../data/fpxr.jpg"), &ReadOptions::default()).unwrap();
    let warnings: Vec<_> = metadata
        .diagnostics()
        .iter()
        .map(|d| d.message.as_str())
        .collect();
    assert_eq!(
        warnings,
        [
            "Extra data in FPXR segment (truncated)",
            "Unlisted FPXR segment (index 7)",
        ]
    );
    let flashpix: Vec<_> = metadata
        .tags()
        .iter()
        .filter(|tag| tag.group() == Group::FlashPix)
        .map(|tag| match tag.value() {
            Value::Bytes(bytes) => format!("{}: {bytes:?}", tag.name()),
            _ => format!("{}: {}", tag.name(), tag.display_value()),
        })
        .collect();
    assert_eq!(
        flashpix,
        [
            "CodePage: Unicode UTF-16, little endian",
            "UsedExtensionNumbers: 1",
            "ExtensionName: Screen Nail",
            "ExtensionClassID: 30020010-C06F-D011-BD01-00609719A180",
            "ExtensionPersistence: Invalidated By Modification",
            "ExtensionCreateDate: 2003:03:29 17:47:50",
            "ExtensionModifyDate: 2003:03:29 17:47:50",
            "CreatingApplication: Picoss",
            "ExtensionDescription: Presized image for LCD display",
            "Storage-StreamPathname: /\u{5}Screen Nail_bd0100609719a180",
            &format!("ScreenNail: {:?}", b"junk\xff\xd8\xff\xdbnail"),
            "PreviewImageWidth: 320",
            &format!("PreviewImage: {:?}", b"\xff\xd8\xff\xdbnail"),
        ]
    );
}

#[test]
fn reads_a_thumbnail_stored_past_the_exif_segment() {
    // the reference reads the IFD1 thumbnail from the file at its offset
    let metadata = read_bytes(
        include_bytes!("../data/thumb-outside.jpg"),
        &ReadOptions::default(),
    )
    .unwrap();
    let tag = metadata
        .get(&TagSelector::qualified(Group::Ifd1, "ThumbnailImage"))
        .unwrap();
    assert_eq!(
        tag.value(),
        &Value::Bytes(b"\xff\xd8\xff\xdbthumb\xff\xd9".to_vec())
    );
    assert!(metadata.diagnostics().is_empty());
}

#[test]
fn keeps_every_comment_byte_and_marks_invalid_utf8() {
    // the reference keeps the NUL and its JSON prints "abcd??é"
    let metadata = read_bytes(
        include_bytes!("../data/com-bytes.jpg"),
        &ReadOptions::default(),
    )
    .unwrap();
    let comment = metadata.get(&TagSelector::named("Comment")).unwrap();
    assert_eq!(comment.value(), &Value::from("ab\0cd??é"));
}

#[test]
fn reads_the_uncommon_app_segments_like_the_reference() {
    // printed by the reference with -a -G1 for this file
    let metadata = read_bytes(
        include_bytes!("../data/app-segments.jpg"),
        &ReadOptions::default(),
    )
    .unwrap();
    assert!(metadata.diagnostics().is_empty());
    let shown = |tag: &prasasti_gambar::Tag| match tag.value() {
        Value::Bytes(bytes) => format!(
            "(Binary data {} bytes, use -b option to extract)",
            bytes.len()
        ),
        _ => tag.display_value(),
    };
    let tags: Vec<_> = metadata
        .tags()
        .iter()
        .filter(|tag| !matches!(tag.group(), Group::File | Group::Jfif | Group::Composite))
        .map(|tag| (tag.location().to_owned(), tag.name().to_owned(), shown(tag)))
        .collect();
    let expected: Vec<_> = [
        ("AVI1", "InterleavedField", "Odd"),
        ("Ocad", "OcadRevision", "1234"),
        ("Ocad", "Ocad_Foo", "bar baz"),
        ("APP2", "UniformResourceName", "urn:example:hdr-gain"),
        ("JPS", "JPSSeparation", "5"),
        ("JPS", "JPSFlags", "Half height, Half width"),
        ("JPS", "JPSLayout", "Side By Side"),
        ("JPS", "JPSType", "Stereo"),
        ("JPS", "JPSComment", "hello"),
        ("Scalado", "PreviewImageWidth", "640"),
        ("Scalado", "PreviewImageHeight", "480"),
        ("Scalado", "PreviewQuality", "85"),
        ("NITF", "NITFVersion", "2.01"),
        ("NITF", "ImageFormat", "IMode B"),
        ("NITF", "BlocksPerRow", "3"),
        ("NITF", "BlocksPerColumn", "4"),
        ("NITF", "ImageColor", "Monochrome"),
        ("NITF", "BitDepth", "8"),
        ("NITF", "ImageClass", "General Purpose"),
        (
            "NITF",
            "JPEGProcess",
            "Baseline sequential DCT, Huffman coding, 8-bit samples",
        ),
        ("NITF", "Quality", "75"),
        ("NITF", "StreamColor", "Monochrome"),
        ("NITF", "StreamBitDepth", "8"),
        ("NITF", "Flags", "0x1f"),
        ("PrintIM", "PrintIMVersion", "0300"),
        ("SPIFF", "SPIFFVersion", "1.2"),
        ("SPIFF", "ProfileID", "Continuous-tone Base"),
        ("SPIFF", "ColorComponents", "3"),
        ("SPIFF", "ImageHeight", "8"),
        ("SPIFF", "ImageWidth", "16"),
        ("SPIFF", "ColorSpace", "YCbCr, ITU-R BT 601-1, RGB"),
        ("SPIFF", "BitsPerSample", "8"),
        ("SPIFF", "Compression", "JPEG"),
        ("SPIFF", "ResolutionUnit", "inches"),
        ("SPIFF", "YResolution", "72"),
        ("SPIFF", "XResolution", "96"),
        ("AROT", "HDRGainCurveSize", "2"),
        (
            "AROT",
            "HDRGainCurve",
            "(Binary data 3 bytes, use -b option to extract)",
        ),
        ("JPEG-HDR", "JPEG-HDRVersion", "11"),
        ("JPEG-HDR", "Ln0", "0.1"),
        ("JPEG-HDR", "Ln1", "2.5"),
        ("JPEG-HDR", "S2n", "1"),
        ("JPEG-HDR", "Alpha", "0.5"),
        ("JPEG-HDR", "Beta", "0.3"),
        ("JPEG-HDR", "CorrectionMethod", "1"),
        ("JPEG-HDR", "Xyz", "7"),
        (
            "JPEG-HDR",
            "RatioImage",
            "(Binary data 5 bytes, use -b option to extract)",
        ),
        ("Ducky", "Quality", "80%"),
        ("Ducky", "Comment", "Duck"),
        ("Ducky", "Copyright", "(c) me"),
        ("AdobeCM", "AdobeCMType", "3"),
        ("Adobe", "DCTEncodeVersion", "100"),
        ("Adobe", "APP14Flags0", "Encoded with Blend=1 downsampling"),
        ("Adobe", "APP14Flags1", "(none)"),
        ("Adobe", "ColorTransform", "YCbCr"),
        ("GraphConv", "Quality", "85"),
    ]
    .iter()
    .map(|(g, n, v)| ((*g).to_owned(), (*n).to_owned(), (*v).to_owned()))
    .collect();
    assert_eq!(tags, expected);
    let file = |name| {
        metadata
            .select(&TagSelector::qualified(Group::File, name))
            .map(|tag| tag.value().clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(file("FileType"), [Value::from("JPS")]);
    assert_eq!(file("Comment"), [Value::from("Hi é")]);
    assert_eq!(
        file("PreviewImage"),
        [
            Value::Bytes(b"\xff\xd8\xff\xdbABCD".to_vec()),
            Value::Bytes(b"\xff\xd8\xff\xdbP3Q4R5".to_vec()),
        ]
    );
    let size = metadata
        .get(&TagSelector::named("PreviewImageSize"))
        .unwrap();
    assert_eq!(size.display_value(), "640x480");
}

#[test]
fn a_later_zero_scalado_size_hides_the_preview_size_composite() {
    // the reference lists the width but keeps the later zero as primary
    let jpeg = hex(concat!(
        "ffd8ffe400365343414c41444f0000010000000000245744544800000001fffffd78",
        "4847485400000001000001b0574454480000000100000000",
        "ffc0000b080008001001011100ffda0008010100003f002142ffd9"
    ));
    let metadata = read_bytes(&jpeg, &ReadOptions::default()).unwrap();
    let width = metadata
        .get(&TagSelector::named("PreviewImageWidth"))
        .unwrap();
    assert_eq!(width.value(), &Value::Unsigned(648));
    assert!(
        metadata
            .get(&TagSelector::named("PreviewImageSize"))
            .is_none()
    );
}

fn hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap())
        .collect()
}

#[test]
fn reads_stim_and_media_jukebox_segments_like_the_reference() {
    // printed by the reference with -a -G1 for this file
    let metadata = read_bytes(
        include_bytes!("../data/app-stim.jpg"),
        &ReadOptions::default(),
    )
    .unwrap();
    assert!(metadata.diagnostics().is_empty());
    let tags: Vec<_> = metadata
        .tags()
        .iter()
        .filter(|tag| matches!(tag.group(), Group::Stim | Group::Xml))
        .map(|tag| {
            let shown = match tag.value() {
                Value::Bytes(bytes) => format!(
                    "(Binary data {} bytes, use -b option to extract)",
                    bytes.len()
                ),
                _ => tag.display_value(),
            };
            (tag.location().to_owned(), tag.name().to_owned(), shown)
        })
        .collect();
    let expected: Vec<_> = [
        ("Stim", "StimVersion", "0100"),
        (
            "Stim",
            "ApplicationData",
            "(Binary data 3 bytes, use -b option to extract)",
        ),
        ("Stim", "ImageArrangement", "Cross View Alignment"),
        ("Stim", "ImageRotation", "None"),
        ("Stim", "ScalingFactor", "0.5"),
        ("Stim", "CropXSize", "640"),
        ("Stim", "CropYSize", "480"),
        ("Stim", "CropXCommonOffset", "Individual Offset Setting"),
        ("Stim", "CropXViewpointNumber", "2"),
        ("Stim", "CropXOffset", "-5"),
        ("Stim", "CropXViewpointNumber2", "3"),
        ("Stim", "CropXOffset2", "7"),
        ("Stim", "ViewType", "Pop-up Effect"),
        ("Stim", "RepresentativeImage", "Left Viewpoint"),
        (
            "Stim",
            "ConvergenceBaseImage",
            "Equivalent for Both Viewpoints",
        ),
        ("Stim", "AssumedDisplaySize", "300 mm"),
        ("Stim", "AssumedDistanceView", "500 mm"),
        ("Stim", "RepresentativeDisparityNear", "-3"),
        ("Stim", "RepresentativeDisparityFar", "4"),
        ("Stim", "InitialDisplayEffect", "On"),
        ("Stim", "ConvergenceDistance", "inf"),
        ("Stim", "CameraArrangementInterval", "75 mm"),
        ("Stim", "ShootingCount", "2"),
        ("MediaJukebox", "Album", "Trip"),
        ("MediaJukebox", "Date", "2006:10:10 12:00:00"),
        ("MediaJukebox", "Name", "Pic"),
        ("MediaJukebox", "Tool_Name", "MC"),
        ("MediaJukebox", "Other", "x"),
    ]
    .iter()
    .map(|(g, n, v)| ((*g).to_owned(), (*n).to_owned(), (*v).to_owned()))
    .collect();
    assert_eq!(tags, expected);
}

const JUMBF_JPEG: &[u8] = include_bytes!("../data/app11-jumbf.jpg");

fn jumbf_fixture_parts() -> [&'static [u8]; 4] {
    let end = |start| {
        start
            + 2
            + usize::from(u16::from_be_bytes(
                JUMBF_JPEG[start + 2..start + 4].try_into().unwrap(),
            ))
    };
    let first_end = end(20);
    let second_end = end(first_end);
    [
        &JUMBF_JPEG[..20],
        &JUMBF_JPEG[20..first_end],
        &JUMBF_JPEG[first_end..second_end],
        &JUMBF_JPEG[second_end..],
    ]
}

#[test]
fn reads_fragmented_app11_jumbf_like_exiftool() {
    let mut options = ReadOptions::default();
    let metadata = read_bytes(JUMBF_JPEG, &options).unwrap();
    assert!(metadata.diagnostics().is_empty());
    let tag = |name| metadata.get(&TagSelector::qualified(Group::Jumbf, name));
    let kind = tag("JUMDType").unwrap();
    assert_eq!(kind.value(), &"6332706100110010800000aa00389b71".into());
    assert_eq!(kind.display_value(), "(c2pa)-0011-0010-800000aa00389b71");
    assert_eq!(kind.document_path(), [1]);
    let labels = TagSelector::qualified(Group::Jumbf, "JUMDLabel");
    assert_eq!(
        metadata
            .select(&labels)
            .map(|tag| (tag.document_path(), tag.display_value()))
            .collect::<Vec<_>>(),
        [
            (&[1][..], "c2pa".into()),
            (&[1, 1][..], "c2pa.claim".into()),
            (&[1, 2][..], "example.assertion".into()),
            (&[1, 3][..], "example.data".into()),
        ]
    );
    assert_eq!(tag("Title").unwrap().location(), "CBOR");
    assert_eq!(tag("Title").unwrap().display_value(), "demo");
    assert_eq!(
        tag("Hash").unwrap().binary_value().unwrap(),
        Some(&[0, 1, 2][..])
    );
    assert_eq!(tag("AuthorName").unwrap().location(), "JSON");
    assert_eq!(tag("AuthorName").unwrap().display_value(), "Ada");
    assert_eq!(tag("Actions").unwrap().display_value(), "opened, edited");
    assert_eq!(
        tag("ExampleAssertionSalt").unwrap().display_value(),
        "73616c74"
    );
    assert_eq!(
        tag("ExampleDataType").unwrap().display_value(),
        "text/plain, note.txt"
    );
    assert_eq!(
        tag("ExampleDataData").unwrap().binary_value().unwrap(),
        Some(&b"hello"[..])
    );
    assert!(tag("JUMDToggles").is_none());
    assert!(tag("JUMBF").is_none());

    options.extract_jumbf_blocks = true;
    options.unknown_tags = true;
    let metadata = read_bytes(JUMBF_JPEG, &options).unwrap();
    let tag = |name| {
        metadata
            .get(&TagSelector::qualified(Group::Jumbf, name))
            .unwrap()
    };
    assert_eq!(tag("JUMDToggles").display_value(), "Requestable, Label");
    let raw = tag("JUMBF").binary_value().unwrap().unwrap();
    let [_, first, second, _] = jumbf_fixture_parts();
    assert_eq!(raw, [&first[12..], &second[20..]].concat());
}

#[test]
fn app11_handles_out_of_order_duplicate_and_missing_packets() {
    let [prefix, first, second, suffix] = jumbf_fixture_parts();
    let jpeg = |packets: &[&[u8]]| [prefix, &packets.concat(), suffix].concat();
    let read = |data: &[u8]| read_bytes(data, &ReadOptions::default()).unwrap();
    let complete = read(JUMBF_JPEG);
    let reversed = read(&jpeg(&[second, first]));
    assert_eq!(reversed.tags(), complete.tags());
    assert!(reversed.diagnostics().is_empty());
    let duplicate = read(&jpeg(&[first, first, second]));
    assert_eq!(duplicate.tags(), complete.tags());
    assert_eq!(
        duplicate.diagnostics()[0].message,
        "Duplicate JUMBF sequence number"
    );
    let missing = read(&jpeg(&[first]));
    assert!(!missing.tags().iter().any(|tag| tag.group() == Group::Jumbf));
    assert_eq!(
        missing.diagnostics()[0].message,
        "Invalid JUMBF size or missing JUMBF chunk"
    );
    let mut options = ReadOptions::default();
    options.max_metadata_bytes = 18 + (first.len() - 4) as u64;
    assert!(matches!(
        read_bytes(JUMBF_JPEG, &options),
        Err(Error::LimitExceeded("JPEG metadata bytes"))
    ));
}

#[test]
fn app11_assembles_interleaved_instances_with_extended_lengths() {
    let [prefix, first, second, suffix] = jumbf_fixture_parts();
    let extended = |packet: &[u8]| {
        let size = u64::from(u32::from_be_bytes(packet[12..16].try_into().unwrap()));
        let length = u16::try_from(packet.len() + 6).unwrap();
        let mut extended = packet[..20].to_vec();
        extended[2..4].copy_from_slice(&length.to_be_bytes());
        extended[6..8].copy_from_slice(&2u16.to_be_bytes());
        extended[12..16].copy_from_slice(&1u32.to_be_bytes());
        extended.extend((size + 8).to_be_bytes());
        extended.extend(&packet[20..]);
        extended
    };
    let jpeg = [
        prefix,
        first,
        &extended(first),
        second,
        &extended(second),
        suffix,
    ]
    .concat();
    let mut options = ReadOptions::default();
    options.extract_jumbf_blocks = true;
    let metadata = read_bytes(&jpeg, &options).unwrap();
    assert!(metadata.diagnostics().is_empty());
    let title = TagSelector::qualified(Group::Jumbf, "Title");
    assert_eq!(
        metadata
            .select(&title)
            .map(|tag| tag.document_path())
            .collect::<Vec<_>>(),
        [&[1, 1][..], &[2, 1][..]]
    );
    let raw = TagSelector::qualified(Group::Jumbf, "JUMBF");
    let bytes: Vec<_> = metadata
        .select(&raw)
        .map(|tag| tag.binary_value().unwrap().unwrap())
        .collect();
    assert_eq!(bytes.len(), 2);
    assert_eq!(&bytes[0][8..], &bytes[1][16..]);
}

#[test]
fn prefers_first_file_comment_over_later_com_segment() {
    // ExifTool reads File:Comment at Priority => 0, keeping the first occurrence.
    let mut app10 = vec![0xff, 0xea, 0x00, 0x10];
    app10.extend_from_slice(b"UNICODE\0");
    app10.extend_from_slice(&[0x00, b'H', 0x00, b'i', 0x00, b'!']);
    let mut com = vec![0xff, 0xfe, 0x00, 0x07];
    com.extend_from_slice(b"later");
    let jpeg = [
        b"\xff\xd8".as_slice(),
        &app10,
        &com,
        b"\xff\xc0\x00\x0b\x08\x00\x08\x00\x10\x01\x01\x11\x00\xff\xda\x00\x08\x01\x01\x00\x00\x3f\x00\x21\x42\xff\xd9",
    ]
    .concat();
    let metadata = read_bytes(&jpeg, &ReadOptions::default()).unwrap();
    assert_eq!(
        metadata
            .get(&TagSelector::named("Comment"))
            .unwrap()
            .display_value(),
        "Hi!"
    );
    assert_eq!(
        metadata
            .select(&TagSelector::named("Comment"))
            .map(|tag| tag.display_value())
            .collect::<Vec<_>>(),
        ["Hi!", "later"]
    );
}

#[test]
fn writes_and_removes_windows_xp_tags_like_reference() {
    use md5::{Digest, Md5};

    let image = include_bytes!("../data/adobe-no-jfif.jpg");
    let plan = EditPlan::from([
        Edit::set(TagSelector::named("XPTitle"), "Héllo 世界"),
        Edit::set(TagSelector::named("XPComment"), "Note"),
        Edit::set(TagSelector::named("XPAuthor"), "Alice"),
        Edit::set(TagSelector::named("XPKeywords"), "a;b"),
        Edit::set(TagSelector::named("XPSubject"), ""),
    ]);

    for (order, digest) in [
        (ByteOrder::Little, "f04378276bc762e048af090094e3eff8"),
        (ByteOrder::Big, "013b7934a56aa615ebae75c9f8aac52f"),
    ] {
        let mut options = WriteOptions::default();
        options.new_exif_byte_order = order;
        let mut out = Vec::new();
        let report = rewrite(&mut Cursor::new(image), &mut out, &plan, &options).unwrap();
        assert_eq!(report.outcomes(), &[EditOutcome::Applied; 5]);
        let actual: String = Md5::digest(&out)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(actual, digest);

        let metadata = read_bytes(&out, &ReadOptions::default()).unwrap();
        for (name, expected) in [
            ("XPTitle", "Héllo 世界"),
            ("XPComment", "Note"),
            ("XPAuthor", "Alice"),
            ("XPKeywords", "a;b"),
            ("XPSubject", ""),
        ] {
            let tag = metadata
                .get(&TagSelector::qualified(Group::Ifd0, name))
                .unwrap_or_else(|| panic!("{name}"));
            assert_eq!(tag.display_value(), expected, "{name}");
        }

        // Edit::clear_except preserves raw UTF-16LE bytes through Edit::copy.
        let mut kept = Vec::new();
        let keep_plan = EditPlan::from([Edit::clear_except([TagSelector::named("XPTitle")])]);
        rewrite(&mut Cursor::new(&out), &mut kept, &keep_plan, &options).unwrap();
        let kept_meta = read_bytes(&kept, &ReadOptions::default()).unwrap();
        assert_eq!(
            kept_meta
                .get(&TagSelector::qualified(Group::Ifd0, "XPTitle"))
                .unwrap()
                .display_value(),
            "Héllo 世界"
        );
        assert!(kept_meta.get(&TagSelector::named("XPAuthor")).is_none());

        // Edit::remove_items matches decoded UTF-16LE text, and Edit::remove deletes.
        let mut trimmed = Vec::new();
        let remove_plan = EditPlan::from([
            Edit::remove_items(TagSelector::named("XPTitle"), "Nope"),
            Edit::remove_items(TagSelector::named("XPComment"), "Note"),
            Edit::remove(TagSelector::named("XPAuthor")),
        ]);
        let report = rewrite(&mut Cursor::new(&out), &mut trimmed, &remove_plan, &options).unwrap();
        assert_eq!(
            report.outcomes(),
            &[
                EditOutcome::Absent,
                EditOutcome::Applied,
                EditOutcome::Applied
            ]
        );
        let trimmed_meta = read_bytes(&trimmed, &ReadOptions::default()).unwrap();
        assert_eq!(
            trimmed_meta
                .get(&TagSelector::named("XPTitle"))
                .unwrap()
                .display_value(),
            "Héllo 世界"
        );
        assert!(trimmed_meta.get(&TagSelector::named("XPComment")).is_none());
        assert!(trimmed_meta.get(&TagSelector::named("XPAuthor")).is_none());
    }

    let invalid = EditPlan::from([Edit::set(TagSelector::named("XPTitle"), 42u32)]);
    let err = rewrite(
        &mut Cursor::new(image),
        &mut Vec::new(),
        &invalid,
        &WriteOptions::default(),
    );
    assert!(matches!(err, Err(Error::InvalidValue { .. })));
}

#[test]
fn writes_extended_exif_tiff_and_dng_tags_like_reference() {
    use md5::{Digest, Md5};

    let image = include_bytes!("../data/adobe-no-jfif.jpg");
    let plan = EditPlan::from([
        Edit::set(TagSelector::named("ProcessingSoftware"), "Tool"),
        Edit::set(TagSelector::named("DocumentName"), "Scan"),
        Edit::set(
            TagSelector::named("TimeZoneOffset"),
            Value::List(vec![(-5i32).into(), 2i32.into()]),
        ),
        Edit::set(TagSelector::named("AmbientTemperature"), 23.5),
        Edit::set(TagSelector::named("ImageTitle"), "Cover"),
        Edit::set(TagSelector::named("Photographer"), "Ada"),
        Edit::set(
            TagSelector::named("IntergraphMatrix"),
            Value::List(vec![1.5.into(), (-2.25).into()]),
        ),
        Edit::set(TagSelector::named("PanasonicTitle"), "Café"),
        Edit::set(TagSelector::named("JXLDistance"), 1.5),
    ]);

    for (order, digest) in [
        (ByteOrder::Little, "3aca551ce61a7ecac853ebf06d3b12be"),
        (ByteOrder::Big, "bba935d0677166c669fe6f341faf78e4"),
    ] {
        let mut options = WriteOptions::default();
        options.new_exif_byte_order = order;
        let mut out = Vec::new();
        let report = rewrite(&mut Cursor::new(image), &mut out, &plan, &options).unwrap();
        assert_eq!(report.outcomes(), &[EditOutcome::Applied; 9]);
        let actual: String = Md5::digest(&out)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(actual, digest);

        let metadata = read_bytes(&out, &ReadOptions::default()).unwrap();
        assert_eq!(
            metadata
                .get(&TagSelector::qualified(Group::Ifd0, "ProcessingSoftware"))
                .unwrap()
                .display_value(),
            "Tool"
        );
        assert_eq!(
            metadata
                .get(&TagSelector::qualified(Group::ExifIfd, "TimeZoneOffset"))
                .unwrap()
                .display_value(),
            "-5 2"
        );
        assert_eq!(
            metadata
                .get(&TagSelector::qualified(
                    Group::ExifIfd,
                    "AmbientTemperature"
                ))
                .unwrap()
                .display_value(),
            "23.5 C"
        );
        assert_eq!(
            metadata
                .get(&TagSelector::qualified(Group::Ifd0, "PanasonicTitle"))
                .unwrap()
                .display_value(),
            "Café"
        );
    }

    // SignedLong, hex-digest Byte, and invalid hex digits.
    let extra = EditPlan::from([
        Edit::set(TagSelector::named("OffsetSchema"), -128i32),
        Edit::set(
            TagSelector::named("RawImageDigest"),
            "0123456789abcdef0123456789abcdef",
        ),
    ]);
    let mut out = Vec::new();
    rewrite(
        &mut Cursor::new(image),
        &mut out,
        &extra,
        &WriteOptions::default(),
    )
    .unwrap();
    let metadata = read_bytes(&out, &ReadOptions::default()).unwrap();
    assert_eq!(
        metadata
            .get(&TagSelector::qualified(Group::ExifIfd, "OffsetSchema"))
            .unwrap()
            .display_value(),
        "-128"
    );
    assert_eq!(
        metadata
            .get(&TagSelector::qualified(Group::Ifd0, "RawImageDigest"))
            .unwrap()
            .display_value(),
        "0123456789abcdef0123456789abcdef"
    );

    let bad_hex = EditPlan::from([Edit::set(TagSelector::named("RawImageDigest"), "zz")]);
    assert!(matches!(
        rewrite(
            &mut Cursor::new(image),
            &mut Vec::new(),
            &bad_hex,
            &WriteOptions::default()
        ),
        Err(Error::InvalidValue { .. })
    ));
}
