use std::io::Cursor;

use prasasti_gambar::{
    Edit, EditOutcome, EditPlan, Error, Group, ReadOptions, TagSelector, Value, WriteOptions,
    read_bytes, rewrite,
};

fn rewrite_vec(data: &[u8], edits: EditPlan) -> (Vec<u8>, prasasti_gambar::WriteReport) {
    let mut out = Vec::new();
    let report = rewrite(
        &mut Cursor::new(data),
        &mut out,
        &edits,
        &WriteOptions::default(),
    )
    .expect("rewrite");
    (out, report)
}

#[test]
fn clears_all_jpeg_metadata_segments_and_trailers() {
    let artist = TagSelector::named("Artist");
    let title = TagSelector::named("Title");
    let comment = TagSelector::named("Comment");
    let icc = TagSelector::named("ICC_Profile");

    // Seed a JPEG with EXIF, IPTC, XMP, and ICC (plus JFIF APP0 if present).
    let base = include_bytes!("../data/exif-optics.jpg");
    let icc_bytes = include_bytes!("../data/icc-profile.icc").to_vec();
    let (seeded, _) = rewrite_vec(
        base,
        EditPlan::from([
            Edit::set(artist.clone(), "Ada Lovelace"),
            Edit::set(title.clone(), "Engine"),
            Edit::set(TagSelector::qualified(Group::Iptc, "City"), "London"),
            Edit::set(icc.clone(), Value::Bytes(icc_bytes)),
        ]),
    );
    let read_before = read_bytes(&seeded, &ReadOptions::default()).unwrap();
    assert!(read_before.get(&artist).is_some());
    assert!(read_before.get(&title).is_some());
    assert!(
        read_before
            .get(&TagSelector::named("ProfileDescription"))
            .is_some()
    );

    // ClearAll strips everything.
    let (stripped, report) = rewrite_vec(&seeded, EditPlan::from([Edit::clear_all()]));
    assert!(report.changed());
    assert_eq!(report.outcomes(), &[EditOutcome::Applied]);
    let after = read_bytes(&stripped, &ReadOptions::default()).unwrap();
    assert!(after.get(&artist).is_none());
    assert!(after.get(&title).is_none());
    assert!(after.get(&TagSelector::named("City")).is_none());
    assert!(
        after
            .get(&TagSelector::named("ProfileDescription"))
            .is_none()
    );
    assert!(after.get(&TagSelector::named("JFIFVersion")).is_none());

    // Second ClearAll on clean JPEG is a verbatim no-op.
    let (again, second_report) = rewrite_vec(&stripped, EditPlan::from([Edit::clear_all()]));
    assert!(!second_report.changed());
    assert_eq!(second_report.outcomes(), &[EditOutcome::Absent]);
    assert_eq!(again, stripped);

    // ClearExcept([ICC_Profile]) keeps ICC intact while dropping EXIF/XMP/IPTC.
    let (kept_icc, report_icc) = rewrite_vec(
        &seeded,
        EditPlan::from([Edit::clear_except([TagSelector::named("ICC_Profile")])]),
    );
    assert!(report_icc.changed());
    let after_icc = read_bytes(&kept_icc, &ReadOptions::default()).unwrap();
    assert!(after_icc.get(&artist).is_none());
    assert!(after_icc.get(&title).is_none());
    assert!(after_icc.get(&TagSelector::named("City")).is_none());
    assert!(
        after_icc
            .get(&TagSelector::named("ProfileDescription"))
            .is_some()
    );

    // JPEG COM, MPF, JUMBF, and stacked MIE trailers are all stripped on ClearAll.
    for fixture in [
        include_bytes!("../data/com-bytes.jpg").as_slice(),
        include_bytes!("../data/app11-jumbf.jpg").as_slice(),
        include_bytes!("../data/mpf.jpg").as_slice(),
        include_bytes!("../data/mie-stacked.jpg").as_slice(),
    ] {
        let (clean, report) = rewrite_vec(fixture, EditPlan::from([Edit::clear_all()]));
        assert!(report.changed());
        let meta = read_bytes(&clean, &ReadOptions::default()).unwrap();
        assert!(meta.get(&comment).is_none());
        assert!(meta.get(&TagSelector::named("MPImageType")).is_none());
        assert!(meta.get(&TagSelector::named("JUMDType")).is_none());
    }
}

#[test]
fn clear_all_allows_trailing_edits_and_supports_tag_exceptions() {
    let base = include_bytes!("../data/exif-optics.jpg");
    let icc_bytes = include_bytes!("../data/icc-profile.icc").to_vec();
    let (seeded, _) = rewrite_vec(
        base,
        EditPlan::from([
            Edit::set(TagSelector::named("Artist"), "Ada"),
            Edit::set(TagSelector::named("Copyright"), "1843"),
            Edit::set(TagSelector::named("ICC_Profile"), Value::Bytes(icc_bytes)),
        ]),
    );

    // ClearAll followed by Set builds fresh metadata with only the new tag.
    let (rebuilt, report) = rewrite_vec(
        &seeded,
        EditPlan::from([
            Edit::clear_all(),
            Edit::set(TagSelector::named("Title"), "Notes"),
        ]),
    );
    assert!(report.changed());
    assert_eq!(
        report.outcomes(),
        &[EditOutcome::Applied, EditOutcome::Applied]
    );
    let rebuilt_meta = read_bytes(&rebuilt, &ReadOptions::default()).unwrap();
    assert!(rebuilt_meta.get(&TagSelector::named("Artist")).is_none());
    assert!(rebuilt_meta.get(&TagSelector::named("Copyright")).is_none());
    assert!(
        rebuilt_meta
            .get(&TagSelector::named("ProfileDescription"))
            .is_none()
    );
    assert_eq!(
        rebuilt_meta
            .get(&TagSelector::named("Title"))
            .unwrap()
            .value(),
        &Value::from("Notes")
    );

    // ClearExcept with specific tag selector + ICC_Profile preserves only those.
    let (kept, report_kept) = rewrite_vec(
        &seeded,
        EditPlan::from([Edit::clear_except([
            TagSelector::named("Artist"),
            TagSelector::named("ICC_Profile"),
        ])]),
    );
    assert!(report_kept.changed());
    let kept_meta = read_bytes(&kept, &ReadOptions::default()).unwrap();
    assert_eq!(
        kept_meta
            .get(&TagSelector::named("Artist"))
            .unwrap()
            .value(),
        &Value::from("Ada")
    );
    assert!(kept_meta.get(&TagSelector::named("Copyright")).is_none());
    assert!(kept_meta.get(&TagSelector::named("Make")).is_none());
    assert!(
        kept_meta
            .get(&TagSelector::named("ProfileDescription"))
            .is_some()
    );
}

#[test]
fn clear_all_and_keep_icc_across_still_image_carriers() {
    let mut read_all = ReadOptions::default();
    read_all.extract_xml_blocks = true;
    read_all.extract_jumbf_blocks = true;

    let carriers: &[(&str, &[u8])] = &[
        ("PNG-dup-icc", include_bytes!("../data/dup-icc.png")),
        (
            "PNG-raw-8bim",
            include_bytes!("../data/raw-photoshop-and-iptc.png"),
        ),
        ("PNG-jumbf", include_bytes!("../data/png-jumbf.png")),
        ("GIF", include_bytes!("../data/dup-metadata.gif")),
        ("WebP", include_bytes!("../data/dup-metadata.webp")),
        ("JP2", include_bytes!("../data/dup-metadata.jp2")),
        ("JXL", include_bytes!("../data/dup-metadata.jxl")),
        ("FLIF", include_bytes!("../data/dup-metadata.flif")),
        ("AVIF", include_bytes!("../data/classic.avif")),
    ];

    for &(name, data) in carriers {
        let (stripped, report) = rewrite_vec(data, EditPlan::from([Edit::clear_all()]));
        if name != "AVIF" {
            assert!(report.changed(), "{name} should report changes on ClearAll");
        }
        let after = read_bytes(&stripped, &read_all).unwrap();
        assert!(after.get(&TagSelector::named("Artist")).is_none(), "{name}");
        assert!(after.get(&TagSelector::named("Title")).is_none(), "{name}");
        assert!(after.get(&TagSelector::named("City")).is_none(), "{name}");
        assert!(
            after.get(&TagSelector::named("Comment")).is_none(),
            "{name}"
        );
        assert!(
            after.get(&TagSelector::named("JUMDType")).is_none(),
            "{name} should not retain JUMBF"
        );
        if name != "JP2" {
            assert!(
                after
                    .get(&TagSelector::named("ProfileDescription"))
                    .is_none(),
                "{name} should strip ICC on ClearAll"
            );
        }

        // Now verify ClearExcept([ICC_Profile]) keeps ICC when present.
        let before = read_bytes(data, &read_all).unwrap();
        let had_icc = before
            .tags()
            .iter()
            .any(|tag| tag.group() == Group::IccProfile);
        if had_icc {
            let (kept, _) = rewrite_vec(
                data,
                EditPlan::from([Edit::clear_except([TagSelector::named("ICC_Profile")])]),
            );
            let after_kept = read_bytes(&kept, &read_all).unwrap();
            assert!(
                after_kept
                    .tags()
                    .iter()
                    .any(|tag| tag.group() == Group::IccProfile),
                "{name} should preserve ICC on ClearExcept([ICC_Profile])"
            );
            assert!(
                after_kept.get(&TagSelector::named("Artist")).is_none(),
                "{name}"
            );
            assert!(
                after_kept.get(&TagSelector::named("Title")).is_none(),
                "{name}"
            );
        }
    }

    // PNG with explicit tIME and tEXt + ICC keeps ICC and drops tIME/tEXt.
    let icc_bytes = include_bytes!("../data/icc-profile.icc").to_vec();
    let (png_seeded, _) = rewrite_vec(
        include_bytes!("../data/animated.png"),
        EditPlan::from([
            Edit::set(TagSelector::named("Comment"), "note"),
            Edit::set(
                TagSelector::qualified(Group::Png, "ModifyDate"),
                "2026:12:05 12:00:00",
            ),
            Edit::set(TagSelector::named("ICC_Profile"), Value::Bytes(icc_bytes)),
        ]),
    );
    let (png_kept_icc, _) = rewrite_vec(
        &png_seeded,
        EditPlan::from([Edit::clear_except([TagSelector::named("ICC_Profile")])]),
    );
    let png_meta = read_bytes(&png_kept_icc, &ReadOptions::default()).unwrap();
    assert!(png_meta.get(&TagSelector::named("Comment")).is_none());
    assert!(png_meta.get(&TagSelector::named("ModifyDate")).is_none());
    assert!(
        png_meta
            .get(&TagSelector::named("ProfileDescription"))
            .is_some()
    );
}

#[test]
fn clear_all_and_keep_icc_on_tiff_netpbm_and_sidecars() {
    // TIFF with MIE trailer & IFD metadata + ICC.
    let icc_bytes = include_bytes!("../data/icc-profile.icc").to_vec();
    let (seeded_tif, _) = rewrite_vec(
        include_bytes!("../data/pages.tif"),
        EditPlan::from([
            Edit::set(
                TagSelector::qualified(Group::ExifIfd, "DateTimeOriginal"),
                "2026:12:05 12:00:00",
            ),
            Edit::set(TagSelector::named("Title"), "TifTitle"),
            Edit::set(TagSelector::named("ICC_Profile"), Value::Bytes(icc_bytes)),
        ]),
    );
    let (stripped_tif, report_tif) = rewrite_vec(&seeded_tif, EditPlan::from([Edit::clear_all()]));
    assert!(report_tif.changed());
    let tif_after = read_bytes(&stripped_tif, &ReadOptions::default()).unwrap();
    assert!(
        tif_after
            .get(&TagSelector::named("DateTimeOriginal"))
            .is_none()
    );
    assert!(tif_after.get(&TagSelector::named("Title")).is_none());
    assert!(
        tif_after
            .get(&TagSelector::named("ProfileDescription"))
            .is_none()
    );
    assert!(tif_after.get(&TagSelector::named("ImageWidth")).is_some());

    let (tif_kept_icc, _) = rewrite_vec(
        &seeded_tif,
        EditPlan::from([Edit::clear_except([TagSelector::named("ICC_Profile")])]),
    );
    let tif_kept_meta = read_bytes(&tif_kept_icc, &ReadOptions::default()).unwrap();
    assert!(
        tif_kept_meta
            .get(&TagSelector::named("DateTimeOriginal"))
            .is_none()
    );
    assert!(
        tif_kept_meta
            .get(&TagSelector::named("ProfileDescription"))
            .is_some()
    );

    // Netpbm comment stripped by ClearAll / Remove("All").
    let ppm = b"P6\n# generated\n2 1\n255\n\x01\x02\x03\x04\x05\x06";
    let (ppm_clean, ppm_report) = rewrite_vec(
        ppm,
        EditPlan::from([Edit::remove(TagSelector::named("All"))]),
    );
    assert!(ppm_report.changed());
    let ppm_meta = read_bytes(&ppm_clean, &ReadOptions::default()).unwrap();
    assert!(ppm_meta.get(&TagSelector::named("Comment")).is_none());

    // XMP sidecar cleared -> empty output; post-clear Set -> single tag packet.
    let xmp_sidecar = include_bytes!("../data/created.xmp");
    let (xmp_empty, xmp_report) = rewrite_vec(xmp_sidecar, EditPlan::from([Edit::clear_all()]));
    assert!(xmp_report.changed());
    assert!(xmp_empty.is_empty());

    let (xmp_rebuilt, _) = rewrite_vec(
        xmp_sidecar,
        EditPlan::from([
            Edit::clear_all(),
            Edit::set(TagSelector::qualified(Group::Xmp, "Title"), "Fresh"),
        ]),
    );
    let xmp_meta = read_bytes(&xmp_rebuilt, &ReadOptions::default()).unwrap();
    assert_eq!(
        xmp_meta.get(&TagSelector::named("Title")).unwrap().value(),
        &Value::from("Fresh")
    );

    // ICC sidecar: ClearAll refuses deleting the whole profile; ClearExcept([ICC_Profile]) keeps it.
    let icc_sidecar = include_bytes!("../data/icc-profile.icc");
    let mut err_out = Vec::new();
    let err = rewrite(
        &mut Cursor::new(icc_sidecar),
        &mut err_out,
        &EditPlan::from([Edit::clear_all()]),
        &WriteOptions::default(),
    )
    .unwrap_err();
    assert!(matches!(err, Error::UnsafeRewrite(_)));

    let (icc_kept, icc_report) = rewrite_vec(
        icc_sidecar,
        EditPlan::from([Edit::clear_except([TagSelector::named("ICC_Profile")])]),
    );
    assert!(!icc_report.changed());
    assert_eq!(icc_kept, icc_sidecar);
}
