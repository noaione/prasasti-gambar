use metagambar::{ReadOptions, TagSelector, Value, read_bytes};

#[test]
fn reads_bigtiff_directories() {
    // header, offset size 8, root IFD at 16 with ImageWidth = 8 and
    // ImageHeight = 4 as LONG8
    let mut data = b"II\x2b\0\x08\0\0\0".to_vec();
    data.extend(16u64.to_le_bytes());
    data.extend(2u64.to_le_bytes());
    data.extend([0x00, 0x01, 3, 0]);
    data.extend(1u64.to_le_bytes());
    data.extend(8u64.to_le_bytes());
    data.extend([0x01, 0x01, 16, 0]);
    data.extend(1u64.to_le_bytes());
    data.extend(4u64.to_le_bytes());
    data.extend(0u64.to_le_bytes());
    let info = read_bytes(&data, &ReadOptions::default()).unwrap();
    let get = |name: &str| info.get(&TagSelector::named(name)).unwrap().value().clone();
    assert_eq!(get("FileType"), Value::from("BTF"));
    assert_eq!(get("ImageWidth"), Value::Unsigned(8));
    assert_eq!(get("ImageHeight"), Value::Unsigned(4));
    assert_eq!(get("ImageSize"), Value::from("8 4"));
    assert!(info.get(&TagSelector::named("ExifByteOrder")).is_none());
    let plan =
        metagambar::EditPlan::from([metagambar::Edit::set(TagSelector::named("Artist"), "Me")]);
    let mut output = Vec::new();
    let error = metagambar::rewrite(
        &mut std::io::Cursor::new(data),
        &mut output,
        &plan,
        &Default::default(),
    )
    .unwrap_err();
    assert!(matches!(
        error,
        metagambar::Error::UnsafeRewrite("BigTIFF writes")
    ));
    assert!(output.is_empty());
}

/// A little-endian TIFF with two strips, "abc" and "de", after IFD0.
fn two_strip_tiff() -> Vec<u8> {
    // little-endian TIFF, IFD0 at 8 with two strips stored after it
    let entry = |tag: u16, kind: u16, count: u32, value: u32| {
        [
            tag.to_le_bytes().as_slice(),
            &kind.to_le_bytes(),
            &count.to_le_bytes(),
            &value.to_le_bytes(),
        ]
        .concat()
    };
    let mut data = b"II\x2a\0\x08\0\0\0".to_vec();
    data.extend(3u16.to_le_bytes());
    // offsets (two LONGs at 50) and byte counts (two SHORTs inline)
    data.extend(entry(0x0100, 3, 1, 2));
    data.extend(entry(0x0111, 4, 2, 50));
    data.extend(entry(0x0117, 3, 2, 3 | (2 << 16)));
    data.extend(0u32.to_le_bytes());
    data.extend(58u32.to_le_bytes());
    data.extend(61u32.to_le_bytes());
    data.extend(b"abcde");
    data
}

fn edited<const N: usize>(data: &[u8], edits: [metagambar::Edit; N]) -> Vec<u8> {
    let mut out = Vec::new();
    metagambar::rewrite(
        &mut std::io::Cursor::new(data),
        &mut out,
        &metagambar::EditPlan::from(edits),
        &Default::default(),
    )
    .unwrap();
    out
}

#[test]
fn shared_names_reach_existing_xmp_copies() {
    use metagambar::{Edit, Group};

    let xmp = |name| TagSelector::qualified(Group::Xmp, name);
    let text = |data: &[u8], selector: &TagSelector| {
        let info = read_bytes(data, &ReadOptions::default()).unwrap();
        info.get(selector).map(|tag| tag.value().clone())
    };
    // like the reference: EXIF creates Artist and the XMP copy follows;
    // Rating is created in XMP and EXIF is left without one
    let data = edited(&two_strip_tiff(), [Edit::set(xmp("Artist"), "old")]);
    let data = edited(
        &data,
        [
            Edit::set(TagSelector::named("Artist"), "new"),
            Edit::set(TagSelector::named("Rating"), 3u32),
        ],
    );
    assert_eq!(text(&data, &xmp("Artist")), Some(Value::from("new")));
    assert_eq!(
        text(&data, &TagSelector::qualified(Group::Ifd0, "Artist")),
        Some(Value::from("new"))
    );
    assert!(text(&data, &xmp("Rating")).is_some());
    assert_eq!(
        text(&data, &TagSelector::qualified(Group::Ifd0, "Rating")),
        None
    );
}

#[test]
fn reads_and_edits_duplicate_iptc_and_xmp_across_tiff_pages() {
    use md5::{Digest, Md5};
    use metagambar::{Edit, Group};

    // Both pages carry TIFF IPTC, Photoshop IPTC and a Dublin Core title.
    let original = include_bytes!("data/tiff-metadata-precedence.tif").as_slice();
    let xml = include_bytes!("data/tiff-metadata-precedence-xml.tif").as_slice();
    let city = TagSelector::qualified(Group::Iptc, "City");
    let title = TagSelector::qualified(Group::Xmp, "Title");
    let image = read_bytes(original, &Default::default()).unwrap();
    assert!(image.diagnostics().is_empty());
    assert_eq!(
        image
            .select(&city)
            .map(|tag| (tag.location(), tag.display_value()))
            .collect::<Vec<_>>(),
        [
            ("IPTC", "Main IPTC".into()),
            ("IPTC2", "Main IRB".into()),
            ("IPTC3", "Page IPTC".into()),
            ("IPTC4", "Page IRB".into()),
        ]
    );
    assert_eq!(
        image
            .select(&title)
            .map(|tag| tag.display_value())
            .collect::<Vec<_>>(),
        ["Page One", "Page Two"]
    );
    for (name, expected) in [("City", "Main IPTC"), ("Title", "Page Two")] {
        let selector = TagSelector::named(name);
        let tag = image.get(&selector).unwrap();
        assert_eq!(tag.value(), &Value::from(expected));
        assert_eq!(tag.display_value(), expected);
    }

    // ExifTool 13.64 updates all copies for each of these edits.
    for (source, edit, digest) in [
        (
            original,
            Edit::set(TagSelector::named("City"), "Updated"),
            "6030c30a2846ea97490abe0e1261dd4e",
        ),
        (
            original,
            Edit::set(TagSelector::named("Title"), "Updated"),
            "269db004410c463b66d7e14eb53d31fa",
        ),
        (
            original,
            Edit::remove(city),
            "b1305c7eac9366d10658abe0c89a3437",
        ),
        (
            original,
            Edit::remove(title),
            "06614d73c13cc1970087e6cf1d2563f8",
        ),
        (
            original,
            Edit::set(TagSelector::qualified(Group::Xmp, "Description"), "Added"),
            "330d0ba05036546a1632d09a064af339",
        ),
        (
            original,
            Edit::set(TagSelector::qualified(Group::Iptc, "Headline"), "Added"),
            "5411ea40540d5c6f749110feeefea2af",
        ),
        (
            xml,
            Edit::set(TagSelector::named("Title"), "Updated"),
            "269db004410c463b66d7e14eb53d31fa",
        ),
    ] {
        let mut out = Vec::new();
        let mut options = metagambar::WriteOptions::default();
        options.xmp_toolkit = Some("Image::ExifTool 13.64".into());
        let report = metagambar::rewrite(
            &mut std::io::Cursor::new(source),
            &mut out,
            &metagambar::EditPlan::from([edit]),
            &options,
        )
        .unwrap();
        assert!(report.changed());
        let actual: String = Md5::digest(&out)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(actual, digest);
        let strips = |bytes: &[u8]| {
            let info = read_bytes(bytes, &Default::default()).unwrap();
            [Group::Ifd0, Group::Ifd1].map(|group| {
                let number = |name| {
                    info.get(&TagSelector::qualified(group, name))
                        .unwrap()
                        .value()
                        .as_u64()
                        .unwrap() as usize
                };
                let at = number("StripOffsets");
                bytes[at..at + number("StripByteCounts")].to_vec()
            })
        };
        assert_eq!(strips(&out), strips(source));
    }
}

#[test]
fn reads_and_edits_multiple_iptc_resources_in_one_photoshop_block() {
    use md5::{Digest, Md5};
    use metagambar::{Edit, Group};

    let original = include_bytes!("data/tiff-multiple-iptc-resources.tif");
    let city = TagSelector::qualified(Group::Iptc, "City");
    let values = |data: &[u8]| {
        let info = read_bytes(data, &Default::default()).unwrap();
        info.select(&city)
            .map(|tag| (tag.location().to_owned(), tag.display_value()))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        values(original),
        [
            ("IPTC".into(), "Main IPTC".into()),
            ("IPTC2".into(), "Main IRB".into()),
            ("IPTC3".into(), "Extra Place".into()),
            ("IPTC4".into(), "Page IPTC".into()),
            ("IPTC5".into(), "Page IRB".into()),
        ]
    );
    for (edit, digest) in [
        (
            Edit::set(city.clone(), "Changed"),
            "1773c6c72ed619ee7c14cd351e899432",
        ),
        (
            Edit::set(TagSelector::qualified(Group::Iptc, "Headline"), "Added"),
            "a4e6d6c1fa112f772406abdd90d577fa",
        ),
        (
            Edit::remove(city.clone()),
            "b1305c7eac9366d10658abe0c89a3437",
        ),
    ] {
        let output = edited(original, [edit]);
        let actual: String = Md5::digest(&output)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(actual, digest);
    }
    let keywords = TagSelector::qualified(Group::Iptc, "Keywords");
    assert_eq!(edited(original, [Edit::remove(keywords)]), original);

    let source = read_bytes(
        include_bytes!("data/tiff-metadata-precedence.tif"),
        &Default::default(),
    )
    .unwrap();
    let copies = ["Title", "City"].map(|name| {
        let selector = TagSelector::named(name);
        Edit::copy(source.get(&selector).unwrap(), selector)
    });
    let output = edited(original, copies);
    let actual: String = Md5::digest(&output)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(actual, "98f9f9cb50093801c402eb2f43b5d0bb");
}

#[test]
fn edits_move_every_strip() {
    use metagambar::{Edit, EditPlan, rewrite};
    use std::io::Cursor;

    let data = two_strip_tiff();
    let plan = EditPlan::from([Edit::set(TagSelector::named("Artist"), "Me")]);
    let mut out = Vec::new();
    rewrite(
        &mut Cursor::new(&data),
        &mut out,
        &plan,
        &Default::default(),
    )
    .unwrap();
    let info = read_bytes(&out, &ReadOptions::default()).unwrap();
    assert_eq!(
        info.get(&TagSelector::named("Artist")).unwrap().value(),
        &Value::from("Me")
    );
    let offsets = info
        .get(&TagSelector::named("StripOffsets"))
        .unwrap()
        .value()
        .clone();
    let Value::List(offsets) = offsets else {
        panic!("{offsets:?}")
    };
    let at = |index: usize| offsets[index].as_u64().unwrap() as usize;
    assert_eq!(&out[at(0)..at(0) + 3], b"abc");
    assert_eq!(&out[at(1)..at(1) + 2], b"de");
}

#[test]
fn preserves_strips_from_later_pages() {
    use metagambar::{Edit, EditPlan, Group, rewrite};
    use std::io::Cursor;

    let original = include_bytes!("data/pages.tif");
    let plan = EditPlan::from([Edit::set(TagSelector::named("Artist"), "A")]);
    let mut out = Vec::new();
    rewrite(
        &mut Cursor::new(original),
        &mut out,
        &plan,
        &Default::default(),
    )
    .unwrap();
    // ExifTool 13.64 -Artist=A on pages.tif.
    assert_eq!(out, include_bytes!("data/pages-artist.tif"));
    let image = read_bytes(&out, &Default::default()).unwrap();
    let strip = |group| {
        image
            .get(&TagSelector::qualified(group, "StripOffsets"))
            .unwrap()
            .value()
            .as_u64()
            .unwrap() as usize
    };
    assert_eq!(&out[strip(Group::Ifd0)..][..4], &[10; 4]);
    assert_eq!(&out[strip(Group::Ifd1)..][..3], &[20, 65, 75]);
}

#[test]
fn streams_tiff_with_a_strip_larger_than_the_metadata_budget() {
    use metagambar::{Edit, EditPlan, rewrite};
    use std::io::Cursor;

    let size = ReadOptions::default().max_metadata_bytes as u32 + 1;
    let mut data = b"II\x2a\0\x08\0\0\0\x02\0".to_vec();
    for (tag, value) in [(0x0111u16, 38), (0x0117, size)] {
        data.extend(tag.to_le_bytes());
        data.extend([4, 0, 1, 0, 0, 0]);
        data.extend(value.to_le_bytes());
    }
    data.extend([0; 4]);
    data.resize(38 + size as usize, 0x5a);
    let mut options = ReadOptions::default();
    options.max_metadata_bytes = 128;
    assert!(read_bytes(&data, &options).is_ok());
    let mut out = Vec::new();
    let plan = EditPlan::from([Edit::set(TagSelector::named("Artist"), "A")]);
    rewrite(
        &mut Cursor::new(&data),
        &mut out,
        &plan,
        &Default::default(),
    )
    .unwrap();
    let info = read_bytes(&out, &options).unwrap();
    assert_eq!(
        info.get(&TagSelector::named("Artist")).unwrap().value(),
        &Value::from("A")
    );
    let offset = info
        .get(&TagSelector::named("StripOffsets"))
        .unwrap()
        .value()
        .as_u64()
        .unwrap() as usize;
    assert_eq!(&out[offset..], &data[38..]);
}

#[test]
fn preserves_strips_in_an_array_of_subifds() {
    check_subifds(
        include_bytes!("data/subifds.tif"),
        include_bytes!("data/subifds-artist.tif"),
    );
}

#[test]
fn preserves_strips_in_chained_subifds() {
    check_subifds(
        include_bytes!("data/subifds-chain.tif"),
        include_bytes!("data/subifds-chain-artist.tif"),
    );
}

fn check_subifds(original: &[u8], expected: &[u8]) {
    use metagambar::{Edit, EditPlan, Group, rewrite};
    use std::io::Cursor;

    let plan = EditPlan::from([Edit::set(TagSelector::named("Artist"), "A")]);
    let mut out = Vec::new();
    rewrite(
        &mut Cursor::new(original),
        &mut out,
        &plan,
        &Default::default(),
    )
    .unwrap();
    // ExifTool 13.64 -Artist=A on a TIFF with two SubIFDs.
    assert_eq!(out, expected);
    let info = read_bytes(&out, &ReadOptions::default()).unwrap();
    let selector = TagSelector::qualified(Group::SubIfd, "StripOffsets");
    let mut tags = info.select(&selector);
    for (location, value) in [("SubIFD", 20), ("SubIFD1", 30)] {
        let tag = tags.next().unwrap();
        assert_eq!(tag.location(), location);
        let offset = tag.value().as_u64().unwrap() as usize;
        assert_eq!(&out[offset..offset + 4], &[value; 4]);
    }
    assert!(tags.next().is_none());
}

#[test]
fn edits_iptc_in_existing_tiff_photoshop_resources() {
    use metagambar::{Edit, EditPlan, Error, Group, rewrite};
    use std::io::Cursor;

    let original = include_bytes!("data/tiff-irb.tif");
    let city = TagSelector::qualified(Group::Iptc, "City");
    let plan = EditPlan::from([Edit::set(city.clone(), "Other")]);
    let mut out = Vec::new();
    rewrite(
        &mut Cursor::new(original),
        &mut out,
        &plan,
        &Default::default(),
    )
    .unwrap();
    // ExifTool 13.64 -IPTC:City=Other on tiff-irb.tif.
    assert_eq!(out, include_bytes!("data/tiff-irb-city.tif"));
    let info = read_bytes(&out, &ReadOptions::default()).unwrap();
    let locations: Vec<_> = info.select(&city).map(|tag| tag.location()).collect();
    assert_eq!(locations, ["IPTC", "IPTC2"]);

    out.clear();
    let remove = EditPlan::from([Edit::remove(city)]);
    let error = rewrite(
        &mut Cursor::new(original),
        &mut out,
        &remove,
        &Default::default(),
    )
    .unwrap_err();
    assert!(matches!(error, Error::UnsafeRewrite(_)));
    assert!(out.is_empty());
}

#[test]
fn rewrites_jpeg_xr_image_and_alpha_offsets() {
    use metagambar::{Edit, EditPlan, Group, WriteOptions, rewrite};
    use std::io::Cursor;

    let artist = TagSelector::qualified(Group::Ifd0, "Artist");
    let title = TagSelector::qualified(Group::Xmp, "Title");
    let edits = EditPlan::from([Edit::set(artist, "Frames"), Edit::set(title, "Frames")]);
    let mut options = WriteOptions::default();
    options.xmp_toolkit = Some("Image::ExifTool 13.64".into());
    for (name, kind, format, input, expected) in [
        (
            "simple.jxr",
            "JXR",
            "24-bit RGB",
            include_bytes!("data/simple.jxr").as_slice(),
            include_bytes!("data/simple-edited.jxr").as_slice(),
        ),
        (
            "alpha.jxr",
            "JXR",
            "Unknown (F5C7AD2D-6A8D-43DD-A7A8-A29935261AE9)",
            include_bytes!("data/alpha.jxr").as_slice(),
            include_bytes!("data/alpha-edited.jxr").as_slice(),
        ),
        (
            "gray16.hdp",
            "HDP",
            "16-bit Gray",
            include_bytes!("data/gray16.hdp").as_slice(),
            include_bytes!("data/gray16-edited.hdp").as_slice(),
        ),
        (
            "float-rgb.wdp",
            "WDP",
            "Unknown (E3FED78F-E8DB-4ACF-84C1-E97F6136B327)",
            include_bytes!("data/float-rgb.wdp").as_slice(),
            include_bytes!("data/float-rgb-edited.wdp").as_slice(),
        ),
    ] {
        let file_type = TagSelector::named("FileType");
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data")
            .join(name);
        let named = metagambar::read_path(path, &Default::default()).unwrap();
        assert_eq!(named.get(&file_type).unwrap().display_value(), kind);
        let pixel_format = TagSelector::qualified(Group::Ifd0, "PixelFormat");
        assert_eq!(named.get(&pixel_format).unwrap().display_value(), format);
        let original = read_bytes(input, &Default::default()).unwrap();
        assert_eq!(original.get(&file_type).unwrap().display_value(), "HDP");
        let mut out = Vec::new();
        rewrite(&mut Cursor::new(input), &mut out, &edits, &options).unwrap();
        assert_eq!(out, expected, "{name}");
        let edited = read_bytes(&out, &Default::default()).unwrap();
        let payload = |bytes: &[u8], info: &metagambar::Metadata, start, count| {
            let at = info.get(&TagSelector::named(start))?.value().as_u64()? as usize;
            let size = info.get(&TagSelector::named(count))?.value().as_u64()? as usize;
            Some(bytes[at..at + size].to_vec())
        };
        for (start, count) in [
            ("ImageOffset", "ImageByteCount"),
            ("AlphaOffset", "AlphaByteCount"),
        ] {
            assert_eq!(
                payload(input, &original, start, count),
                payload(&out, &edited, start, count)
            );
        }
    }
}

#[test]
fn rejects_jpeg_xr_with_an_out_of_bounds_alpha_plane() {
    use metagambar::{Edit, EditPlan, Error, rewrite};
    use std::io::Cursor;

    let mut input = include_bytes!("data/alpha.jxr").to_vec();
    let meta = read_bytes(&input, &Default::default()).unwrap();
    assert_eq!(
        meta.get(&TagSelector::named("AlphaByteCount"))
            .unwrap()
            .value(),
        &Value::Unsigned(82)
    );
    let count = input
        .windows(12)
        .position(|entry| entry == b"\xc3\xbc\x04\0\x01\0\0\0\x52\0\0\0")
        .unwrap();
    input[count + 8..count + 12].copy_from_slice(&348u32.to_le_bytes());
    let edits = EditPlan::from([Edit::set(TagSelector::named("Artist"), "Frames")]);
    let mut output = Vec::new();
    let error = rewrite(
        &mut Cursor::new(input),
        &mut output,
        &edits,
        &Default::default(),
    )
    .unwrap_err();
    assert!(matches!(
        error,
        Error::InvalidExif("image data outside the file")
    ));
    assert!(output.is_empty());
}

#[test]
fn rewrites_tiff_afcp_and_fotostation_trailers() {
    use metagambar::{Edit, Group};

    // A one-pixel TIFF with an odd strip, unknown suffix bytes and AFCP and
    // FotoStation trailers from the reference fixtures. The expected files
    // are complete ExifTool 13.64 rewrites.
    let source = include_bytes!("data/tiff-trailers.tif");
    let city = TagSelector::qualified(Group::Iptc, "City");
    for (edit, expected) in [
        (
            Edit::set(city.clone(), "New"),
            include_bytes!("data/tiff-trailers-city.tif").as_slice(),
        ),
        (
            Edit::remove(city.clone()),
            include_bytes!("data/tiff-trailers-no-city.tif").as_slice(),
        ),
        (
            Edit::set(TagSelector::qualified(Group::Ifd0, "Artist"), "Test name"),
            include_bytes!("data/tiff-trailers-artist.tif").as_slice(),
        ),
        (
            Edit::remove(TagSelector::qualified(Group::Iptc, "ExpirationTime")),
            source.as_slice(),
        ),
    ] {
        assert_eq!(edited(source, [edit]), expected);
    }

    let info = read_bytes(
        include_bytes!("data/tiff-trailers-city.tif"),
        &ReadOptions::default(),
    )
    .unwrap();
    let cities: Vec<_> = info
        .select(&city)
        .map(|tag| (tag.location(), tag.display_value()))
        .collect();
    assert_eq!(
        cities,
        [
            ("IPTC", "New".into()),
            ("IPTC2", "New".into()),
            ("IPTC3", "New".into()),
        ]
    );

    // If image data spans the suffix, its contents cannot be trailers.
    let mut within_strip = source.to_vec();
    let strip_count = u32::try_from(within_strip.len() - 122).unwrap();
    within_strip[114..118].copy_from_slice(&strip_count.to_le_bytes());
    let info = read_bytes(&within_strip, &ReadOptions::default()).unwrap();
    assert!(info.get(&city).is_none());
    assert_eq!(edited(&within_strip, [Edit::remove(city)]), within_strip);
}

#[test]
fn edits_tiff_iptc_in_directories_and_shifted_trailers_together() {
    use md5::{Digest, Md5};
    use metagambar::{Edit, EditPlan, Group, WriteOptions, rewrite};
    use std::io::Cursor;

    let mut source = include_bytes!("data/tiff-metadata-precedence.tif").to_vec();
    let trailer_fixture = include_bytes!("data/tiff-trailers.tif");
    let afcp = trailer_fixture
        .windows(4)
        .position(|bytes| bytes == b"AXS!")
        .unwrap();
    source.extend_from_slice(&trailer_fixture[afcp..]);
    let city = TagSelector::named("City");
    let title = TagSelector::named("Title");
    let edits = EditPlan::from([
        Edit::set(city.clone(), "Updated"),
        Edit::set(title.clone(), "Updated"),
    ]);
    let mut options = WriteOptions::default();
    options.xmp_toolkit = Some("Image::ExifTool 13.64".into());
    let mut output = Vec::new();
    let report = rewrite(&mut Cursor::new(source), &mut output, &edits, &options).unwrap();
    assert_eq!(report.warnings(), ["[minor] Adjusted AFCP offsets by 1041"]);
    let digest: String = Md5::digest(&output)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(digest, "ba55f6bac89beeb1ed29050fb355b75f");

    let info = read_bytes(&output, &ReadOptions::default()).unwrap();
    assert!(info.diagnostics().is_empty());
    assert_eq!(info.get(&city).unwrap().location(), "IPTC");
    assert_eq!(
        info.select(&city)
            .map(|tag| tag.display_value())
            .collect::<Vec<_>>(),
        ["Updated"; 6]
    );
    assert_eq!(
        info.select(&title)
            .map(|tag| tag.display_value())
            .collect::<Vec<_>>(),
        ["Updated"; 2]
    );
    let caption = TagSelector::qualified(Group::Iptc, "Caption-Abstract");
    assert_eq!(
        info.select(&caption)
            .map(|tag| tag.location())
            .collect::<Vec<_>>(),
        ["IPTC5", "IPTC6"]
    );
}
