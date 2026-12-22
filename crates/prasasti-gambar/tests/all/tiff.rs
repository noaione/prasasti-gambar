use prasasti_gambar::{ReadOptions, TagSelector, Value, read_bytes};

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
    let plan = prasasti_gambar::EditPlan::from([prasasti_gambar::Edit::set(
        TagSelector::named("Artist"),
        "Me",
    )]);
    let mut output = Vec::new();
    let error = prasasti_gambar::rewrite(
        &mut std::io::Cursor::new(data),
        &mut output,
        &plan,
        &Default::default(),
    )
    .unwrap_err();
    assert!(matches!(
        error,
        prasasti_gambar::Error::UnsafeRewrite("BigTIFF writes")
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

fn edited<const N: usize>(data: &[u8], edits: [prasasti_gambar::Edit; N]) -> Vec<u8> {
    let mut out = Vec::new();
    prasasti_gambar::rewrite(
        &mut std::io::Cursor::new(data),
        &mut out,
        &prasasti_gambar::EditPlan::from(edits),
        &Default::default(),
    )
    .unwrap();
    out
}

#[test]
fn shared_names_reach_existing_xmp_copies() {
    use prasasti_gambar::{Edit, Group};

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
    use prasasti_gambar::{Edit, Group};

    // Both pages carry TIFF IPTC, Photoshop IPTC and a Dublin Core title.
    let original = include_bytes!("../data/tiff-metadata-precedence.tif").as_slice();
    let xml = include_bytes!("../data/tiff-metadata-precedence-xml.tif").as_slice();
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
            "8b2f5cc457da316604764e51defe11d2",
        ),
        (
            original,
            Edit::remove(city),
            "b1305c7eac9366d10658abe0c89a3437",
        ),
        (
            original,
            Edit::remove(title),
            "60a78d9a83e0f2938d2209902a187d84",
        ),
        (
            original,
            Edit::set(TagSelector::qualified(Group::Xmp, "Description"), "Added"),
            "d9adc56b2e87b1f56bbbbafeb54afb2d",
        ),
        (
            original,
            Edit::set(TagSelector::qualified(Group::Iptc, "Headline"), "Added"),
            "5411ea40540d5c6f749110feeefea2af",
        ),
        (
            xml,
            Edit::set(TagSelector::named("Title"), "Updated"),
            "d65cba6e7fb9d9cca72ca8cfe2674fa7",
        ),
    ] {
        let mut out = Vec::new();
        let mut options = prasasti_gambar::WriteOptions::default();
        options.xmp_toolkit = Some("Image::ExifTool 13.64".into());
        let report = prasasti_gambar::rewrite(
            &mut std::io::Cursor::new(source),
            &mut out,
            &prasasti_gambar::EditPlan::from([edit]),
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
    use prasasti_gambar::{Edit, Group};

    let original = include_bytes!("../data/tiff-multiple-iptc-resources.tif");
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
        include_bytes!("../data/tiff-metadata-precedence.tif"),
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
    assert_eq!(actual, "6a7c68243b8c3f06325c596c47c861af");
}

#[test]
fn edits_move_every_strip() {
    use prasasti_gambar::{Edit, EditPlan, rewrite};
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
    use prasasti_gambar::{Edit, EditPlan, Group, rewrite};
    use std::io::Cursor;

    let original = include_bytes!("../data/pages.tif");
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
    assert_eq!(out, include_bytes!("../data/pages-artist.tif"));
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
    use prasasti_gambar::{Edit, EditPlan, rewrite};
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
        include_bytes!("../data/subifds.tif"),
        include_bytes!("../data/subifds-artist.tif"),
    );
}

#[test]
fn preserves_strips_in_chained_subifds() {
    check_subifds(
        include_bytes!("../data/subifds-chain.tif"),
        include_bytes!("../data/subifds-chain-artist.tif"),
    );
}

fn check_subifds(original: &[u8], expected: &[u8]) {
    use prasasti_gambar::{Edit, EditPlan, Group, rewrite};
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
    use prasasti_gambar::{Edit, EditPlan, Error, Group, rewrite};
    use std::io::Cursor;

    let original = include_bytes!("../data/tiff-irb.tif");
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
    assert_eq!(out, include_bytes!("../data/tiff-irb-city.tif"));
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
    use prasasti_gambar::{Edit, EditPlan, Group, WriteOptions, rewrite};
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
            include_bytes!("../data/simple.jxr").as_slice(),
            include_bytes!("../data/simple-edited.jxr").as_slice(),
        ),
        (
            "alpha.jxr",
            "JXR",
            "Unknown (F5C7AD2D-6A8D-43DD-A7A8-A29935261AE9)",
            include_bytes!("../data/alpha.jxr").as_slice(),
            include_bytes!("../data/alpha-edited.jxr").as_slice(),
        ),
        (
            "gray16.hdp",
            "HDP",
            "16-bit Gray",
            include_bytes!("../data/gray16.hdp").as_slice(),
            include_bytes!("../data/gray16-edited.hdp").as_slice(),
        ),
        (
            "float-rgb.wdp",
            "WDP",
            "Unknown (E3FED78F-E8DB-4ACF-84C1-E97F6136B327)",
            include_bytes!("../data/float-rgb.wdp").as_slice(),
            include_bytes!("../data/float-rgb-edited.wdp").as_slice(),
        ),
    ] {
        let file_type = TagSelector::named("FileType");
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data")
            .join(name);
        let named = prasasti_gambar::read_path(path, &Default::default()).unwrap();
        assert_eq!(named.get(&file_type).unwrap().display_value(), kind);
        let pixel_format = TagSelector::qualified(Group::Ifd0, "PixelFormat");
        assert_eq!(named.get(&pixel_format).unwrap().display_value(), format);
        let original = read_bytes(input, &Default::default()).unwrap();
        assert_eq!(original.get(&file_type).unwrap().display_value(), "HDP");
        let mut out = Vec::new();
        rewrite(&mut Cursor::new(input), &mut out, &edits, &options).unwrap();
        assert_eq!(out, expected, "{name}");
        let edited = read_bytes(&out, &Default::default()).unwrap();
        let payload = |bytes: &[u8], info: &prasasti_gambar::Metadata, start, count| {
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
    use prasasti_gambar::{Edit, EditPlan, Error, rewrite};
    use std::io::Cursor;

    let mut input = include_bytes!("../data/alpha.jxr").to_vec();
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
    use prasasti_gambar::{Edit, Group};

    // A one-pixel TIFF with an odd strip, unknown suffix bytes and AFCP and
    // FotoStation trailers from the reference fixtures. The expected files
    // are complete ExifTool 13.64 rewrites.
    let source = include_bytes!("../data/tiff-trailers.tif");
    let city = TagSelector::qualified(Group::Iptc, "City");
    for (edit, expected) in [
        (
            Edit::set(city.clone(), "New"),
            include_bytes!("../data/tiff-trailers-city.tif").as_slice(),
        ),
        (
            Edit::remove(city.clone()),
            include_bytes!("../data/tiff-trailers-no-city.tif").as_slice(),
        ),
        (
            Edit::set(TagSelector::qualified(Group::Ifd0, "Artist"), "Test name"),
            include_bytes!("../data/tiff-trailers-artist.tif").as_slice(),
        ),
        (
            Edit::remove(TagSelector::qualified(Group::Iptc, "ExpirationTime")),
            source.as_slice(),
        ),
    ] {
        assert_eq!(edited(source, [edit]), expected);
    }

    let info = read_bytes(
        include_bytes!("../data/tiff-trailers-city.tif"),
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
    use prasasti_gambar::{Edit, EditPlan, Group, WriteOptions, rewrite};
    use std::io::Cursor;

    let mut source = include_bytes!("../data/tiff-metadata-precedence.tif").to_vec();
    let trailer_fixture = include_bytes!("../data/tiff-trailers.tif");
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
    assert_eq!(
        report.warnings(),
        [
            "Not editing non-standard XMP at TIFF-IFD1-XMP",
            "[minor] Adjusted AFCP offsets by 1041"
        ]
    );
    let digest: String = Md5::digest(&output)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(digest, "0b43ecf567a62f4d5cabaf4d663d3d3c");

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
        ["Updated", "Page Two"]
    );
    let caption = TagSelector::qualified(Group::Iptc, "Caption-Abstract");
    assert_eq!(
        info.select(&caption)
            .map(|tag| tag.location())
            .collect::<Vec<_>>(),
        ["IPTC5", "IPTC6"]
    );
}

fn md5_hex(bytes: &[u8]) -> String {
    use md5::{Digest, Md5};
    Md5::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn iptc_record(record: u8, dataset: u8, value: &[u8]) -> Vec<u8> {
    let mut out = vec![0x1c, record, dataset];
    out.extend(u16::try_from(value.len()).unwrap().to_be_bytes());
    out.extend_from_slice(value);
    out
}

fn padded4(mut bytes: Vec<u8>) -> Vec<u8> {
    bytes.resize(bytes.len().next_multiple_of(4), 0);
    bytes
}

fn irb_item(id: u16, data: &[u8]) -> Vec<u8> {
    let mut out = b"8BIM".to_vec();
    out.extend(id.to_be_bytes());
    out.extend([0, 0]);
    out.extend(u32::try_from(data.len()).unwrap().to_be_bytes());
    out.extend_from_slice(data);
    if !data.len().is_multiple_of(2) {
        out.push(0);
    }
    out
}

fn xmp_doc(body: &str) -> Vec<u8> {
    format!(
        "<?xpacket begin='\u{feff}' id='W5M0MpCehiHzreSzNTczkc9d'?>\
         <x:xmpmeta xmlns:x='adobe:ns:meta/' x:xmptk='Image::ExifTool 13.64'>\
         <rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'>\
         <rdf:Description rdf:about='' \
         xmlns:pdf='http://ns.adobe.com/pdf/1.3/' \
         xmlns:dc='http://purl.org/dc/elements/1.1/' \
         xmlns:xmp='http://ns.adobe.com/xap/1.0/' \
         xmlns:tiff='http://ns.adobe.com/tiff/1.0/' \
         xmlns:exif='http://ns.adobe.com/exif/1.0/'>{body}</rdf:Description>\
         </rdf:RDF></x:xmpmeta><?xpacket end='w'?>"
    )
    .into_bytes()
}

fn minimal_icc(description: &str) -> Vec<u8> {
    let mut tag_data = b"desc\0\0\0\0".to_vec();
    let ascii_len = u32::try_from(description.len() + 1).unwrap();
    tag_data.extend(ascii_len.to_be_bytes());
    tag_data.extend_from_slice(description.as_bytes());
    tag_data.push(0);
    tag_data.extend([0; 8]);
    tag_data.resize(tag_data.len().next_multiple_of(4), 0);
    let tag_off = 128u32 + 4 + 12;
    let total = tag_off + u32::try_from(tag_data.len()).unwrap();
    let mut hdr = vec![0u8; 128];
    hdr[0..4].copy_from_slice(&total.to_be_bytes());
    hdr[4..8].copy_from_slice(b"TEST");
    hdr[8..12].copy_from_slice(&0x0210_0000u32.to_be_bytes());
    hdr[12..16].copy_from_slice(b"mntr");
    hdr[16..20].copy_from_slice(b"RGB ");
    hdr[20..24].copy_from_slice(b"XYZ ");
    hdr[36..40].copy_from_slice(b"acsp");
    hdr.extend(1u32.to_be_bytes());
    hdr.extend_from_slice(b"desc");
    hdr.extend(tag_off.to_be_bytes());
    hdr.extend(u32::try_from(tag_data.len()).unwrap().to_be_bytes());
    hdr.extend(tag_data);
    hdr
}

enum IfdVal {
    Inline(u32, u32), // (count, val)
    Bytes(u32, Vec<u8>),
}

/// Builds a chained little-endian TIFF where all IFDs contain sorted entries
/// and point their strips sequentially at the trailing `pixels` payload.
fn build_chained_tiff(ifds: &[Vec<(u16, u16, IfdVal)>], pixels: &[u8]) -> Vec<u8> {
    let ifd_size = |entries: &[(u16, u16, IfdVal)]| -> usize {
        let extra: usize = entries
            .iter()
            .filter_map(|(_, _, val)| match val {
                IfdVal::Bytes(_, b) if b.len() > 4 => Some(b.len() + (b.len() % 2)),
                _ => None,
            })
            .sum();
        2 + entries.len() * 12 + 4 + extra
    };
    let mut offs = Vec::with_capacity(ifds.len());
    let mut pos = 8usize;
    for entries in ifds {
        offs.push(pos);
        pos += ifd_size(entries);
    }
    let pix_off = pos as u32;
    let mut out = b"II\x2a\0".to_vec();
    out.extend((offs[0] as u32).to_le_bytes());
    for (i, entries) in ifds.iter().enumerate() {
        let mut sorted: Vec<_> = entries.iter().collect();
        sorted.sort_by_key(|(id, _, _)| *id);
        let dstart = offs[i] + 2 + sorted.len() * 12 + 4;
        let next_off = offs.get(i + 1).copied().unwrap_or(0) as u32;
        let mut extra = Vec::new();
        out.extend(u16::try_from(sorted.len()).unwrap().to_le_bytes());
        for (tag, kind, val) in sorted {
            out.extend(tag.to_le_bytes());
            out.extend(kind.to_le_bytes());
            match val {
                IfdVal::Inline(count, v) => {
                    let v = if *tag == 0x0111 && *v == 0 {
                        pix_off
                    } else {
                        *v
                    };
                    out.extend(count.to_le_bytes());
                    out.extend(v.to_le_bytes());
                }
                IfdVal::Bytes(count, b) => {
                    out.extend(count.to_le_bytes());
                    if b.len() <= 4 {
                        let mut buf = [0u8; 4];
                        buf[..b.len()].copy_from_slice(b);
                        out.extend(buf);
                    } else {
                        out.extend(u32::try_from(dstart + extra.len()).unwrap().to_le_bytes());
                        extra.extend_from_slice(b);
                        if b.len() % 2 != 0 {
                            extra.push(0);
                        }
                    }
                }
            }
        }
        out.extend(next_off.to_le_bytes());
        out.extend(extra);
    }
    out.extend_from_slice(pixels);
    out
}

fn base_ifd_entries(strip_offset: u32, strip_len: u32) -> Vec<(u16, u16, IfdVal)> {
    vec![
        (0x0100, 3, IfdVal::Inline(1, 2)),
        (0x0101, 3, IfdVal::Inline(1, 2)),
        (0x0102, 3, IfdVal::Inline(1, 8)),
        (0x0103, 3, IfdVal::Inline(1, 1)),
        (0x0106, 3, IfdVal::Inline(1, 1)),
        (0x0111, 4, IfdVal::Inline(1, strip_offset)),
        (0x0116, 3, IfdVal::Inline(1, 2)),
        (0x0117, 4, IfdVal::Inline(1, strip_len)),
    ]
}

fn edited_with_toolkit<const N: usize>(data: &[u8], edits: [prasasti_gambar::Edit; N]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut options = prasasti_gambar::WriteOptions::default();
    options.xmp_toolkit = Some("Image::ExifTool 13.64".into());
    prasasti_gambar::rewrite(
        &mut std::io::Cursor::new(data),
        &mut out,
        &prasasti_gambar::EditPlan::from(edits),
        &options,
    )
    .unwrap();
    out
}

#[test]
fn reads_and_edits_ifd0_irb_only_iptc_and_digest() {
    use prasasti_gambar::{Edit, Group};

    let mut ifd0 = base_ifd_entries(0, 4);
    let irb = irb_item(0x0404, &iptc_record(2, 90, b"Paris"));
    ifd0.push((0x8649, 1, IfdVal::Bytes(irb.len() as u32, irb)));
    let source = build_chained_tiff(&[ifd0], b"\x80\x80\x80\x80");

    let info = read_bytes(&source, &ReadOptions::default()).unwrap();
    let city = TagSelector::named("City");
    assert_eq!(info.get(&city).unwrap().location(), "IPTC2");
    assert_eq!(info.get(&city).unwrap().display_value(), "Paris");

    let out = edited_with_toolkit(
        &source,
        [
            Edit::set(TagSelector::qualified(Group::Iptc, "City"), "Edited"),
            Edit::set(
                TagSelector::qualified(Group::Photoshop, "IPTCDigest"),
                "new",
            ),
        ],
    );
    assert_eq!(md5_hex(&out), "98e53dfaad029670273506f6327c261e");

    let reread = read_bytes(&out, &ReadOptions::default()).unwrap();
    assert_eq!(
        reread
            .select(&city)
            .map(|t| (t.location(), t.display_value()))
            .collect::<Vec<_>>(),
        [("IPTC", "Edited".into()), ("IPTC2", "Edited".into())]
    );
}

#[test]
fn creates_ifd0_blocks_from_ifd1_and_routes_unqualified_artist() {
    use prasasti_gambar::{Edit, Group};

    let iptc1 = padded4(iptc_record(2, 90, b"Rome"));
    let xmp1 = xmp_doc(
        "<dc:title><rdf:Alt><rdf:li xml:lang='x-default'>Old</rdf:li></rdf:Alt></dc:title>\
         <tiff:Artist>OldArtist</tiff:Artist>",
    );
    let mut ifd1 = base_ifd_entries(0, 4);
    ifd1.push((0x02bc, 1, IfdVal::Bytes(xmp1.len() as u32, xmp1)));
    ifd1.push((0x83bb, 4, IfdVal::Bytes((iptc1.len() / 4) as u32, iptc1)));
    let source = build_chained_tiff(&[base_ifd_entries(0, 4), ifd1], b"\x80\x80\x80\x80");

    let info = read_bytes(&source, &ReadOptions::default()).unwrap();
    assert_eq!(
        info.get(&TagSelector::named("City")).unwrap().location(),
        "IPTC2"
    );

    let out_both = edited_with_toolkit(
        &source,
        [
            Edit::set(TagSelector::qualified(Group::Iptc, "City"), "Edited"),
            Edit::set(TagSelector::qualified(Group::Xmp, "Title"), "Edited"),
        ],
    );
    assert_eq!(md5_hex(&out_both), "b4fd7a34eea081a461dd1e114b315430");

    let out_artist = edited_with_toolkit(
        &source,
        [Edit::set(TagSelector::named("Artist"), "NewArtist")],
    );
    assert_eq!(md5_hex(&out_artist), "8b27fc9231bcac4d3a579e358dbab827");
    let reread = read_bytes(&out_artist, &ReadOptions::default()).unwrap();
    assert!(
        reread
            .select(&TagSelector::qualified(Group::Xmp, "Artist"))
            .count()
            == 1
    );
    assert_eq!(
        reread
            .get(&TagSelector::named("Artist"))
            .unwrap()
            .location(),
        "IFD0"
    );
}

#[test]
fn applies_xmp_avoid_and_priority_zero_rules_across_directories() {
    let x_pdf0 = xmp_doc("<pdf:Title>Pdf0</pdf:Title>");
    let x_dc1 = xmp_doc(
        "<dc:title><rdf:Alt><rdf:li xml:lang='x-default'>Dc1</rdf:li></rdf:Alt></dc:title>",
    );
    let mut ifd0 = base_ifd_entries(0, 4);
    ifd0.push((
        0x02bc,
        1,
        IfdVal::Bytes(x_pdf0.len() as u32, x_pdf0.clone()),
    ));
    let mut ifd1 = base_ifd_entries(0, 4);
    ifd1.push((0x02bc, 1, IfdVal::Bytes(x_dc1.len() as u32, x_dc1.clone())));
    let t_pdf_then_dc = build_chained_tiff(&[ifd0, ifd1], b"\x80\x80\x80\x80");
    let info = read_bytes(&t_pdf_then_dc, &ReadOptions::default()).unwrap();
    let title = TagSelector::named("Title");
    assert_eq!(info.get(&title).unwrap().display_value(), "Dc1");
    assert_eq!(info.get(&title).unwrap().location(), "XMP-dc");

    let mut ifd0_dc = base_ifd_entries(0, 4);
    ifd0_dc.push((0x02bc, 1, IfdVal::Bytes(x_dc1.len() as u32, x_dc1)));
    let mut ifd1_pdf = base_ifd_entries(0, 4);
    ifd1_pdf.push((0x02bc, 1, IfdVal::Bytes(x_pdf0.len() as u32, x_pdf0)));
    let t_dc_then_pdf = build_chained_tiff(&[ifd0_dc, ifd1_pdf], b"\x80\x80\x80\x80");
    let info2 = read_bytes(&t_dc_then_pdf, &ReadOptions::default()).unwrap();
    assert_eq!(info2.get(&title).unwrap().display_value(), "Dc1");

    // Two PRIORITY => 0 XMP tags keep the first occurrence, matching ExifTool.
    let x_t0 = xmp_doc("<tiff:Artist>Art0</tiff:Artist>");
    let x_t1 = xmp_doc("<tiff:Artist>Art1</tiff:Artist>");
    let mut a0 = base_ifd_entries(0, 4);
    a0.push((0x02bc, 1, IfdVal::Bytes(x_t0.len() as u32, x_t0)));
    let mut a1 = base_ifd_entries(0, 4);
    a1.push((0x02bc, 1, IfdVal::Bytes(x_t1.len() as u32, x_t1)));
    let t_artists = build_chained_tiff(&[a0, a1], b"\x80\x80\x80\x80");
    assert_eq!(
        read_bytes(&t_artists, &ReadOptions::default())
            .unwrap()
            .get(&TagSelector::named("Artist"))
            .unwrap()
            .display_value(),
        "Art0"
    );

    // XMP-xmp:CreateDate has Priority => 0, so ExifIFD:CreateDate wins even when
    // IFD0 0x02bc precedes 0x8769.
    let x_cd = xmp_doc("<xmp:CreateDate>2020-01-01T00:00:00</xmp:CreateDate>");
    let mut cd0 = base_ifd_entries(0, 4);
    cd0.push((0x02bc, 1, IfdVal::Bytes(x_cd.len() as u32, x_cd)));
    let with_xmp_cd = build_chained_tiff(&[cd0], b"\x80\x80\x80\x80");
    let with_both_cd = edited(
        &with_xmp_cd,
        [prasasti_gambar::Edit::set(
            TagSelector::qualified(prasasti_gambar::Group::ExifIfd, "CreateDate"),
            "2021:02:03 04:05:06",
        )],
    );
    let cd_tag = read_bytes(&with_both_cd, &ReadOptions::default())
        .unwrap()
        .get(&TagSelector::named("CreateDate"))
        .unwrap()
        .clone();
    assert_eq!(cd_tag.location(), "ExifIFD");
    assert_eq!(cd_tag.display_value(), "2021:02:03 04:05:06");
}

#[test]
fn preserves_three_pages_and_nested_subifds_with_numbered_iptc_and_xmp() {
    use prasasti_gambar::{Edit, Group};

    // Layout: IFD0 -> Sub0, IFD1, IFD2 -> Sub2, then five 4-byte pixel strips.
    let x_sub0 = xmp_doc(
        "<dc:title><rdf:Alt><rdf:li xml:lang='x-default'>Sub0T</rdf:li></rdf:Alt></dc:title>",
    );
    let x_ifd2 = xmp_doc(
        "<dc:title><rdf:Alt><rdf:li xml:lang='x-default'>Ifd2T</rdf:li></rdf:Alt></dc:title>",
    );
    let i_sub0 = padded4(iptc_record(2, 90, b"Sub0"));
    let i_ifd0 = padded4(iptc_record(2, 90, b"Ifd0"));
    let i_ifd1 = padded4(iptc_record(2, 90, b"Ifd1"));
    let i_sub2 = padded4(iptc_record(2, 90, b"Sub2"));
    let i_ifd2 = padded4(iptc_record(2, 90, b"Ifd2"));

    let entry_bytes = |entries: &[(u16, u16, &[u8], Option<u32>)]| -> usize {
        let extra: usize = entries
            .iter()
            .filter(|(_, _, b, ov)| ov.is_none() && b.len() > 4)
            .map(|(_, _, b, _)| b.len() + (b.len() % 2))
            .sum();
        2 + entries.len() * 12 + 4 + extra
    };
    fn make_base(
        strip_off: u32,
        extra: Vec<(u16, u16, &[u8], Option<u32>)>,
    ) -> Vec<(u16, u16, &[u8], Option<u32>)> {
        let mut es = vec![
            (0x0100, 3u16, &[][..], Some(2u32)),
            (0x0101, 3, &[][..], Some(2)),
            (0x0102, 3, &[][..], Some(8)),
            (0x0103, 3, &[][..], Some(1)),
            (0x0106, 3, &[][..], Some(1)),
            (0x0111, 4, &[][..], Some(strip_off)),
            (0x0116, 3, &[][..], Some(2)),
            (0x0117, 4, &[][..], Some(4)),
        ];
        es.extend(extra);
        es.sort_by_key(|(id, _, _, _)| *id);
        es
    }

    // First compute offsets iteratively.
    let e_ifd0_tpl = make_base(
        0,
        vec![(0x014a, 4, &[], Some(0)), (0x83bb, 4, &i_ifd0, None)],
    );
    let e_sub0_tpl = make_base(
        0,
        vec![(0x02bc, 1, &x_sub0, None), (0x83bb, 4, &i_sub0, None)],
    );
    let e_ifd1_tpl = make_base(0, vec![(0x83bb, 4, &i_ifd1, None)]);
    let e_ifd2_tpl = make_base(
        0,
        vec![
            (0x014a, 4, &[], Some(0)),
            (0x02bc, 1, &x_ifd2, None),
            (0x83bb, 4, &i_ifd2, None),
        ],
    );
    let e_sub2_tpl = make_base(0, vec![(0x83bb, 4, &i_sub2, None)]);

    let off_ifd0 = 8u32;
    let off_sub0 = off_ifd0 + entry_bytes(&e_ifd0_tpl) as u32;
    let off_ifd1 = off_sub0 + entry_bytes(&e_sub0_tpl) as u32;
    let off_ifd2 = off_ifd1 + entry_bytes(&e_ifd1_tpl) as u32;
    let off_sub2 = off_ifd2 + entry_bytes(&e_ifd2_tpl) as u32;
    let pix_base = off_sub2 + entry_bytes(&e_sub2_tpl) as u32;

    let write_ifd =
        |buf: &mut Vec<u8>, start: u32, next: u32, entries: &[(u16, u16, &[u8], Option<u32>)]| {
            let dstart = start as usize + 2 + entries.len() * 12 + 4;
            let mut extra = Vec::new();
            buf.extend(u16::try_from(entries.len()).unwrap().to_le_bytes());
            for (tag, kind, bytes, scalar) in entries {
                buf.extend(tag.to_le_bytes());
                buf.extend(kind.to_le_bytes());
                if let Some(v) = scalar {
                    buf.extend(1u32.to_le_bytes());
                    buf.extend(v.to_le_bytes());
                } else {
                    let count = if *kind == 4 {
                        bytes.len() / 4
                    } else {
                        bytes.len()
                    };
                    buf.extend(u32::try_from(count).unwrap().to_le_bytes());
                    buf.extend(u32::try_from(dstart + extra.len()).unwrap().to_le_bytes());
                    extra.extend_from_slice(bytes);
                    if bytes.len() % 2 != 0 {
                        extra.push(0);
                    }
                }
            }
            buf.extend(next.to_le_bytes());
            buf.extend(extra);
        };

    let mut source = b"II\x2a\0".to_vec();
    source.extend(off_ifd0.to_le_bytes());
    write_ifd(
        &mut source,
        off_ifd0,
        off_ifd1,
        &make_base(
            pix_base,
            vec![(0x014a, 4, &[], Some(off_sub0)), (0x83bb, 4, &i_ifd0, None)],
        ),
    );
    write_ifd(
        &mut source,
        off_sub0,
        0,
        &make_base(
            pix_base + 4,
            vec![(0x02bc, 1, &x_sub0, None), (0x83bb, 4, &i_sub0, None)],
        ),
    );
    write_ifd(
        &mut source,
        off_ifd1,
        off_ifd2,
        &make_base(pix_base + 8, vec![(0x83bb, 4, &i_ifd1, None)]),
    );
    write_ifd(
        &mut source,
        off_ifd2,
        0,
        &make_base(
            pix_base + 12,
            vec![
                (0x014a, 4, &[], Some(off_sub2)),
                (0x02bc, 1, &x_ifd2, None),
                (0x83bb, 4, &i_ifd2, None),
            ],
        ),
    );
    write_ifd(
        &mut source,
        off_sub2,
        0,
        &make_base(pix_base + 16, vec![(0x83bb, 4, &i_sub2, None)]),
    );
    source.extend_from_slice(b"ifd0sub0ifd1ifd2sub2");

    let info = read_bytes(&source, &ReadOptions::default()).unwrap();
    let city = TagSelector::named("City");
    assert_eq!(
        info.select(&city)
            .map(|t| (t.location(), t.display_value()))
            .collect::<Vec<_>>(),
        [
            ("IPTC2", "Sub0".into()),
            ("IPTC", "Ifd0".into()),
            ("IPTC3", "Ifd1".into()),
            ("IPTC4", "Sub2".into()),
            ("IPTC5", "Ifd2".into()),
        ]
    );

    let out = edited_with_toolkit(
        &source,
        [
            Edit::set(TagSelector::qualified(Group::Iptc, "City"), "Edited"),
            Edit::set(TagSelector::qualified(Group::Xmp, "Title"), "Edited"),
        ],
    );
    assert_eq!(md5_hex(&out), "5b132ef6ceb0d89837bc53bd3fdce4a6");
}

#[test]
fn reads_and_edits_multi_ifd_icc_profile_blocks() {
    use prasasti_gambar::Edit;

    let icc0 = minimal_icc("ProfileZero");
    let icc1 = minimal_icc("ProfileOne");
    let icc_new = minimal_icc("ProfileNew");
    let desc = TagSelector::named("ProfileDescription");
    let icc_tag = TagSelector::named("ICC_Profile");

    let mut both_0 = base_ifd_entries(0, 4);
    both_0.push((0x8773, 7, IfdVal::Bytes(icc0.len() as u32, icc0)));
    let mut both_1 = base_ifd_entries(0, 4);
    both_1.push((0x8773, 7, IfdVal::Bytes(icc1.len() as u32, icc1.clone())));
    let both = build_chained_tiff(&[both_0, both_1], b"\x80\x80\x80\x80");

    let info = read_bytes(&both, &ReadOptions::default()).unwrap();
    assert_eq!(
        info.select(&desc)
            .map(|t| (t.location(), t.display_value()))
            .collect::<Vec<_>>(),
        [
            ("ICC_Profile", "ProfileZero".into()),
            ("ICC_Profile2", "ProfileOne".into()),
        ]
    );
    assert_eq!(info.get(&desc).unwrap().location(), "ICC_Profile2");

    let both_set = edited(
        &both,
        [Edit::set(icc_tag.clone(), Value::Bytes(icc_new.clone()))],
    );
    assert_eq!(md5_hex(&both_set), "1c3da768e28e2f4254887944a7857664");
    let both_del = edited(&both, [Edit::remove(icc_tag.clone())]);
    assert_eq!(md5_hex(&both_del), "160a7560a760d9439cfc5adafdd36346");

    let mut ifd1_only = base_ifd_entries(0, 4);
    ifd1_only.push((0x8773, 7, IfdVal::Bytes(icc1.len() as u32, icc1)));
    let single_ifd1 = build_chained_tiff(&[base_ifd_entries(0, 4), ifd1_only], b"\x80\x80\x80\x80");
    let info_ifd1 = read_bytes(&single_ifd1, &ReadOptions::default()).unwrap();
    assert_eq!(info_ifd1.get(&desc).unwrap().display_value(), "ProfileOne");
    assert_eq!(info_ifd1.get(&desc).unwrap().location(), "ICC_Profile");

    let ifd1_set = edited(
        &single_ifd1,
        [Edit::set(icc_tag.clone(), Value::Bytes(icc_new))],
    );
    assert_eq!(md5_hex(&ifd1_set), "1c3da768e28e2f4254887944a7857664");
    let ifd1_del = edited(&single_ifd1, [Edit::remove(icc_tag)]);
    assert_eq!(md5_hex(&ifd1_del), "160a7560a760d9439cfc5adafdd36346");
}

#[test]
fn reads_and_edits_photoshop_irb_xmp_in_tiff() {
    use prasasti_gambar::{Edit, Group};

    let irb = irb_item(
        0x0424,
        &xmp_doc(
            "<dc:title><rdf:Alt><rdf:li xml:lang='x-default'>IrbTitle</rdf:li></rdf:Alt></dc:title>",
        ),
    );
    let mut ifd0_irb = base_ifd_entries(0, 4);
    ifd0_irb.push((0x8649, 1, IfdVal::Bytes(irb.len() as u32, irb.clone())));
    let irb_only = build_chained_tiff(&[ifd0_irb], b"\x80\x80\x80\x80");

    assert_eq!(
        read_bytes(&irb_only, &ReadOptions::default())
            .unwrap()
            .get(&TagSelector::named("Title"))
            .unwrap()
            .display_value(),
        "IrbTitle"
    );

    let set_out = edited_with_toolkit(
        &irb_only,
        [Edit::set(
            TagSelector::qualified(Group::Xmp, "Title"),
            "NewTitle",
        )],
    );
    assert_eq!(md5_hex(&set_out), "42ce00d86131961825be083e3a22daad");

    let art_out = edited_with_toolkit(
        &irb_only,
        [Edit::set(TagSelector::named("Artist"), "NewArtist")],
    );
    assert_eq!(md5_hex(&art_out), "367a35b0c2d95b2d3c36a4279696d392");

    let del_out = edited_with_toolkit(
        &irb_only,
        [Edit::remove(TagSelector::qualified(Group::Xmp, "Title"))],
    );
    assert_eq!(md5_hex(&del_out), "43491e4b2110b613895ed6dee6c2c269");

    let x0 = xmp_doc(
        "<dc:title><rdf:Alt><rdf:li xml:lang='x-default'>TiffTitle</rdf:li></rdf:Alt></dc:title>",
    );
    let mut both_0 = base_ifd_entries(0, 4);
    both_0.push((0x02bc, 1, IfdVal::Bytes(x0.len() as u32, x0)));
    both_0.push((0x8649, 1, IfdVal::Bytes(irb.len() as u32, irb)));
    let both = build_chained_tiff(&[both_0], b"\x80\x80\x80\x80");
    assert_eq!(
        read_bytes(&both, &ReadOptions::default())
            .unwrap()
            .get(&TagSelector::named("Title"))
            .unwrap()
            .display_value(),
        "IrbTitle"
    );
    let both_set = edited_with_toolkit(
        &both,
        [Edit::set(
            TagSelector::qualified(Group::Xmp, "Title"),
            "NewTitle",
        )],
    );
    assert_eq!(md5_hex(&both_set), "42ce00d86131961825be083e3a22daad");
    let both_del = edited_with_toolkit(
        &both,
        [Edit::remove(TagSelector::qualified(Group::Xmp, "Title"))],
    );
    assert_eq!(md5_hex(&both_del), "43491e4b2110b613895ed6dee6c2c269");
}

#[test]
fn precedes_and_rewrites_multipage_tiff_with_mie_trailer() {
    use prasasti_gambar::{Edit, Group};

    let stacked = include_bytes!("../data/mie-stacked.tif");
    let start = stacked.windows(4).position(|w| w == b"0MIE").unwrap() - 4;
    let mie_tail = &stacked[start..];

    let x0 = xmp_doc("<dc:format>image/png</dc:format>");
    let x1 = xmp_doc("<dc:format>image/tiff</dc:format>");
    let mut ifd0 = base_ifd_entries(0, 4);
    ifd0.push((0x02bc, 1, IfdVal::Bytes(x0.len() as u32, x0)));
    let mut ifd1 = base_ifd_entries(0, 4);
    ifd1.push((0x02bc, 1, IfdVal::Bytes(x1.len() as u32, x1)));
    let mut source = build_chained_tiff(&[ifd0, ifd1], b"\x80\x80\x80\x80");
    source.extend_from_slice(mie_tail);

    let info = read_bytes(&source, &ReadOptions::default()).unwrap();
    let fmt = TagSelector::named("Format");
    assert_eq!(info.get(&fmt).unwrap().display_value(), "image/jpeg");
    assert_eq!(
        info.get(&TagSelector::named("Keywords"))
            .unwrap()
            .location(),
        "IPTC2"
    );

    let out = edited_with_toolkit(
        &source,
        [
            Edit::set(TagSelector::qualified(Group::Xmp, "Format"), "image/webp"),
            Edit::set(TagSelector::qualified(Group::Iptc, "Keywords"), "edited"),
        ],
    );
    assert_eq!(md5_hex(&out), "1880f77c6ed8cd2e89c51957117aac16");
}

#[test]
fn relocates_tiled_and_big_endian_tiff_preserving_geotiff_and_strips() {
    use prasasti_gambar::{Edit, Group};

    // Little-endian tiled TIFF (2 tiles) with GeoTIFF tags preserved.
    let mut doubles = Vec::new();
    for v in [1.0f64, 1.0, 0.0] {
        doubles.extend(v.to_le_bytes());
    }
    let geodir: Vec<u8> = [1u16, 1, 0, 0]
        .into_iter()
        .flat_map(u16::to_le_bytes)
        .collect();
    let counts: Vec<u8> = [8u32, 8].into_iter().flat_map(u32::to_le_bytes).collect();
    let dstart = 8u32 + 2 + 11 * 12 + 4;
    let offs_at = dstart;
    let cnts_at = offs_at + 8;
    let dbl_at = cnts_at + 8;
    let geo_at = dbl_at + 24;
    let pix_at = geo_at + 8;
    let mut tiled = b"II\x2a\0".to_vec();
    tiled.extend(8u32.to_le_bytes());
    tiled.extend(11u16.to_le_bytes());
    let le_entries: [(u16, u16, u32, u32); 11] = [
        (0x0100, 3, 1, 4),
        (0x0101, 3, 1, 4),
        (0x0102, 3, 1, 8),
        (0x0103, 3, 1, 1),
        (0x0106, 3, 1, 1),
        (0x0142, 3, 1, 2),
        (0x0143, 3, 1, 2),
        (0x0144, 4, 2, offs_at),
        (0x0145, 4, 2, cnts_at),
        (0x830e, 12, 3, dbl_at),
        (0x87af, 3, 4, geo_at),
    ];
    for (tag, kind, count, val) in le_entries {
        tiled.extend(tag.to_le_bytes());
        tiled.extend(kind.to_le_bytes());
        tiled.extend(count.to_le_bytes());
        tiled.extend(val.to_le_bytes());
    }
    tiled.extend(0u32.to_le_bytes());
    tiled.extend(pix_at.to_le_bytes());
    tiled.extend((pix_at + 8).to_le_bytes());
    tiled.extend(counts);
    tiled.extend(doubles);
    tiled.extend(geodir);
    tiled.extend_from_slice(b"TILE1111TILE2222");

    let out_tiled = edited_with_toolkit(
        &tiled,
        [Edit::set(TagSelector::named("Artist"), "TiledArtist")],
    );
    assert_eq!(md5_hex(&out_tiled), "ae0d8a11810255d4f3824d8f62f78fde");
    let tiled_info = read_bytes(&out_tiled, &ReadOptions::default()).unwrap();
    assert_eq!(
        tiled_info
            .get(&TagSelector::named("GeoTiffVersion"))
            .unwrap()
            .display_value(),
        "1.1.0"
    );
    assert!(out_tiled.ends_with(b"TILE1111TILE2222"));

    // Big-endian MM\0* TIFF rewrite with strip relocation + XMP creation.
    let strip_at = 8u32 + 2 + 8 * 12 + 4;
    let mm_entries: [(u16, u16, u32, u32); 8] = [
        (0x0100, 3, 1, 2 << 16),
        (0x0101, 3, 1, 4 << 16),
        (0x0102, 3, 1, 8 << 16),
        (0x0103, 3, 1, 1 << 16),
        (0x0106, 3, 1, 1 << 16),
        (0x0111, 4, 1, strip_at),
        (0x0116, 3, 1, 4 << 16),
        (0x0117, 4, 1, 8),
    ];
    let mut mm = b"MM\0\x2a".to_vec();
    mm.extend(8u32.to_be_bytes());
    mm.extend(8u16.to_be_bytes());
    for (tag, kind, count, val) in mm_entries {
        mm.extend(tag.to_be_bytes());
        mm.extend(kind.to_be_bytes());
        mm.extend(count.to_be_bytes());
        mm.extend(val.to_be_bytes());
    }
    mm.extend(0u32.to_be_bytes());
    mm.extend_from_slice(b"BIGEND12");

    let out_mm = edited_with_toolkit(
        &mm,
        [
            Edit::set(TagSelector::named("Artist"), "BigEndianArtist"),
            Edit::set(TagSelector::qualified(Group::Xmp, "Title"), "MMTitle"),
        ],
    );
    assert_eq!(md5_hex(&out_mm), "53527ed15a6eb36a357188d18a7734e2");
    assert!(out_mm.ends_with(b"BIGEND12"));
}

#[test]
fn names_olympus_raw_from_the_header_and_refuses_to_rewrite_it() {
    // an Olympus ORF header: "IIRO", then an IFD0 with one Make entry
    let mut orf = b"IIRO\x08\0\0\0".to_vec();
    orf.extend(b"\x01\0\x0f\x01\x02\0\x08\0\0\0\x1a\0\0\0\0\0\0\0OLYMPUS\0");
    let info = read_bytes(&orf, &ReadOptions::default()).unwrap();
    let file_type = info.get(&TagSelector::named("FileType")).unwrap();
    assert_eq!(file_type.value(), &Value::Text("ORF".into()));
    let plan = prasasti_gambar::EditPlan::from([prasasti_gambar::Edit::set(
        TagSelector::named("Artist"),
        "A",
    )]);
    let result = prasasti_gambar::rewrite(
        &mut std::io::Cursor::new(&orf),
        &mut Vec::new(),
        &plan,
        &Default::default(),
    );
    assert!(
        matches!(result, Err(prasasti_gambar::Error::UnsafeRewrite(_))),
        "{result:?}"
    );
}

/// A little-endian TIFF with one IFD0 of `(tag, type, count, value)` entries,
/// whose data area starts after the IFD.
fn ifd0(entries: &[(u16, u16, u32, u32)], data: &[u8]) -> Vec<u8> {
    let mut tiff = b"II\x2a\0\x08\0\0\0".to_vec();
    tiff.extend((entries.len() as u16).to_le_bytes());
    for &(tag, kind, count, value) in entries {
        tiff.extend(tag.to_le_bytes());
        tiff.extend(kind.to_le_bytes());
        tiff.extend(count.to_le_bytes());
        tiff.extend(value.to_le_bytes());
    }
    tiff.extend(0u32.to_le_bytes());
    tiff.extend(data);
    tiff
}

#[test]
fn names_raw_files_read_as_tiff_from_their_content() {
    let file_type = |data: &[u8]| {
        let info = read_bytes(data, &ReadOptions::default()).unwrap();
        info.get(&TagSelector::named("FileType"))
            .unwrap()
            .value()
            .clone()
    };
    // SetARW: a Sony IFD0 with a JPEG reduced image and SubIFDs, as in a
    // Sony pixel-shift ARQ file (data after the 4-entry IFD0 is at 62)
    let sony = ifd0(
        &[
            (0x00fe, 4, 1, 1),
            (0x0103, 3, 1, 6),
            (0x010f, 2, 5, 62),
            (0x014a, 4, 1, 68),
        ],
        b"SONY\0\0\0\0\0\0\0\0",
    );
    assert_eq!(file_type(&sony), Value::Text("ARW".into()));
    // IdentifyRawFile: a Compression that names a RAW format
    let nikon = ifd0(&[(0x0103, 3, 1, 34713)], b"");
    assert_eq!(file_type(&nikon), Value::Text("NEF".into()));
    let plain = ifd0(&[(0x0103, 3, 1, 1)], b"");
    assert_eq!(file_type(&plain), Value::Text("TIFF".into()));
}

#[test]
fn keeps_the_gopro_type_of_a_dng_based_gpr_file() {
    // a TIFF with DNGVersion: DNG by content, GPR by its extension
    let dng = ifd0(&[(0xc612, 1, 4, 0x0001_0401)], b"");
    let folder = std::env::temp_dir().join(format!("prasasti-gambar-gpr-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let file_type = |name: &str| {
        let path = folder.join(name);
        std::fs::write(&path, &dng).unwrap();
        let info = prasasti_gambar::read_path(&path, &ReadOptions::default()).unwrap();
        let shown = info
            .get(&TagSelector::named("FileType"))
            .unwrap()
            .display_value();
        std::fs::remove_file(&path).unwrap();
        shown
    };
    assert_eq!(file_type("sample.gpr"), "GPR");
    assert_eq!(file_type("sample.tif"), "DNG");
    std::fs::remove_dir(&folder).unwrap();
}

#[test]
fn reads_past_a_truncated_hasselblad_xml_value() {
    let entry = |tag: u16, kind: u16, count: u32, value: u32| {
        [
            tag.to_le_bytes().as_slice(),
            &kind.to_le_bytes(),
            &count.to_le_bytes(),
            &value.to_le_bytes(),
        ]
        .concat()
    };
    // IFD0: ImageWidth, AFCP_IPTC (8 bytes at 62), then a HasselbladXML
    // value that runs past the end and an Artist after it
    let iptc = iptc_record(2, 0, &[0, 4]);
    let mut data = b"II\x2a\0\x08\0\0\0".to_vec();
    data.extend(4u16.to_le_bytes());
    data.extend(entry(0x0100, 3, 1, 2));
    data.extend(entry(0x8568, 7, 7, 62));
    data.extend(entry(0xc519, 7, 1000, 62));
    data.extend(entry(0x013b, 2, 2, u32::from(b'A')));
    data.extend(0u32.to_le_bytes());
    data.extend(&iptc);
    let info = read_bytes(&data, &ReadOptions::default()).unwrap();
    let get = |name: &str| {
        info.get(&TagSelector::named(name))
            .map(|tag| tag.display_value())
    };
    assert_eq!(get("Artist").as_deref(), Some("A"));
    assert_eq!(get("ApplicationRecordVersion").as_deref(), Some("4"));
    let warnings: Vec<_> = info
        .diagnostics()
        .iter()
        .map(|item| item.message.as_str())
        .collect();
    assert_eq!(
        warnings,
        ["[minor] Error reading value for IFD0 entry 2, ID 0xc519 HasselbladXML"]
    );
}
