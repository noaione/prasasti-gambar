use std::io::Cursor;

use md5::{Digest, Md5};
use prasasti_gambar::{
    Edit, EditOutcome, EditPlan, Group, TagSelector, Value, read_bytes, rewrite,
};

fn jpeg_file() -> &'static [u8] {
    fixture!("tests/data/trailer-soft-jpeg.jpg")
}
fn tiff_file() -> &'static [u8] {
    fixture!("tests/data/trailer-soft-tiff.tif")
}
fn boundary_file() -> &'static [u8] {
    fixture!("tests/data/trailer-boundary.jpg")
}
const AFCP_WARNING: &str = "[minor] Adjusted AFCP offsets by -106";

fn tag(group: Group, name: &str) -> TagSelector {
    TagSelector::qualified(group, name)
}

#[test]
fn reads_shifted_afcp_and_stops_at_the_reference_boundaries() {
    let jpeg = read_bytes(jpeg_file(), &Default::default()).unwrap();
    assert_eq!(jpeg.diagnostics()[0].message, AFCP_WARNING);
    let tagged = tag(Group::PhotoMechanic, "Tagged");
    let yes = jpeg.get(&tagged).unwrap();
    assert_eq!(yes.value().as_f64(), Some(1.0));
    assert_eq!(yes.display_value(), "Yes");
    assert_eq!(
        jpeg.select(&tag(Group::Iptc, "Caption-Abstract"))
            .map(|tag| (tag.location(), tag.display_value()))
            .collect::<Vec<_>>(),
        [
            (
                "IPTC2",
                "Caption *** Local Caption *** Local Caption".into()
            ),
            ("IPTC3", "ExifTool AFCP test".into()),
        ]
    );
    assert!(jpeg.get(&tag(Group::Trailer, "JSONInfo")).is_some());

    let tiff = read_bytes(tiff_file(), &Default::default()).unwrap();
    assert!(tiff.diagnostics().is_empty());
    assert!(tiff.get(&tagged).is_none());
    assert!(tiff.get(&tag(Group::Vivo, "JSONInfo")).is_none());

    let boundary = read_bytes(boundary_file(), &Default::default()).unwrap();
    assert_eq!(boundary.select(&tagged).count(), 1);
}

#[test]
fn edits_and_removes_trailers_like_exiftool() {
    use Group::{Afcp, FotoStation, Ifd0, PhotoMechanic, Vivo};

    let delete = |group| Edit::remove(tag(group, "All"));
    // Digests of complete files rewritten by ExifTool 13.64.
    for (source, edit, digest, warnings) in [
        (
            jpeg_file(),
            Edit::set(tag(PhotoMechanic, "Tagged"), "No"),
            "2fc4979811aae4017a6ee7ca2081e6ea",
            &[AFCP_WARNING][..],
        ),
        (
            jpeg_file(),
            Edit::set(tag(FotoStation, "Rotation"), "270"),
            "3bcc65359e82389d1c5888ba8691950f",
            &[AFCP_WARNING],
        ),
        (
            jpeg_file(),
            Edit::set(TagSelector::named("CropLeft"), "32"),
            "405b166100840ea9b6c03568a6df674b",
            &[AFCP_WARNING],
        ),
        (
            jpeg_file(),
            delete(Afcp),
            "c79212cd1bc3885aae26aabb55812631",
            &[],
        ),
        (
            jpeg_file(),
            delete(FotoStation),
            "9272db6b092d6077bad02e9d6816598a",
            &[AFCP_WARNING],
        ),
        (
            jpeg_file(),
            delete(PhotoMechanic),
            "b1d2611c3c56f9545eb263ead4f3ddad",
            &[AFCP_WARNING],
        ),
        (
            jpeg_file(),
            delete(Vivo),
            "67cde618c067ef91b10af889327f0c24",
            &[AFCP_WARNING],
        ),
        (
            tiff_file(),
            Edit::set(tag(PhotoMechanic, "Tagged"), "No"),
            "f8aeef2355a959930f1dca29db864d2a",
            &[],
        ),
        (
            tiff_file(),
            Edit::set(tag(Ifd0, "Artist"), "New"),
            "e7dc92735c135394fe3475c861fc499a",
            &[],
        ),
        (
            boundary_file(),
            delete(PhotoMechanic),
            "a29add6f9e9a09bf321dd688ce0edec3",
            &[],
        ),
    ] {
        let mut output = Vec::new();
        let mut options = prasasti_gambar::WriteOptions::default();
        options.xmp_toolkit = Some("Image::ExifTool 13.64".into());
        let report = rewrite(
            &mut Cursor::new(source),
            &mut output,
            &EditPlan::from([edit]),
            &options,
        )
        .unwrap();
        assert_eq!(report.outcomes(), &[EditOutcome::Applied]);
        assert_eq!(report.warnings(), warnings);
        let actual: String = Md5::digest(&output)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(actual, digest);
        if source.starts_with(b"\xff\xd8") {
            let eoi = source
                .windows(2)
                .position(|pair| pair == b"\xff\xd9")
                .unwrap();
            assert_eq!(output[..eoi + 2], source[..eoi + 2]);
        } else {
            let strips = |bytes: &[u8]| {
                let image = read_bytes(bytes, &Default::default()).unwrap();
                let number = |name| -> usize {
                    match image.get(&TagSelector::named(name)).unwrap().value() {
                        Value::List(items) => items[0].as_u64().unwrap() as usize,
                        value => value.as_u64().unwrap() as usize,
                    }
                };
                let start = number("StripOffsets");
                bytes[start..start + number("StripByteCounts")].to_vec()
            };
            assert_eq!(strips(&output), strips(source));
        }
    }
}

fn md5_hex(bytes: &[u8]) -> String {
    Md5::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn run_rewrite(
    source: &[u8],
    edits: impl IntoIterator<Item = Edit>,
) -> (Vec<u8>, prasasti_gambar::WriteReport) {
    let mut output = Vec::new();
    let mut options = prasasti_gambar::WriteOptions::default();
    options.xmp_toolkit = Some("Image::ExifTool 13.64".into());
    let plan: EditPlan = edits.into_iter().collect();
    let report = rewrite(&mut Cursor::new(source), &mut output, &plan, &options).unwrap();
    (output, report)
}

#[test]
fn handles_empty_iptc_soft_noops_and_tiff_trailer_deletion() {
    use Group::{Afcp, FotoStation, Iptc, PhotoMechanic, Trailer, Vivo};

    // Unpadded PhotoMechanic trailer stays unchanged when an absent tag is deleted or shifted.
    let (output, report) = run_rewrite(
        boundary_file(),
        vec![Edit::remove(tag(PhotoMechanic, "FrameNum"))],
    );
    assert_eq!(report.outcomes(), &[EditOutcome::Absent]);
    assert_eq!(output, boundary_file());

    let (output, report) = run_rewrite(
        jpeg_file(),
        vec![Edit::add_items(tag(PhotoMechanic, "Rating"), 1u32)],
    );
    assert_eq!(report.outcomes(), &[EditOutcome::Absent]);
    assert_eq!(md5_hex(&output), "00168bf30ba274d09a804adbab4a9769");

    // Removing a PhotoMechanic dataset with -= rewrites and pads to 2 KB.
    let (output, report) = run_rewrite(
        jpeg_file(),
        vec![Edit::remove_items(tag(PhotoMechanic, "Tagged"), "Yes")],
    );
    assert_eq!(report.outcomes(), &[EditOutcome::Applied]);
    assert_eq!(report.warnings(), [AFCP_WARNING]);
    assert_eq!(md5_hex(&output), "ed7421e7eb3bb83dfd4c97c2ffe52cde");

    // Deleting the last IPTC dataset keeps an empty record 1 in FotoStation, matching ExifTool.
    const BASE_JPG: &[u8] = &[
        0xff, 0xd8, 0xff, 0xc0, 0x00, 0x0b, 0x08, 0x00, 0x08, 0x00, 0x10, 0x01, 0x01, 0x11, 0x00,
        0xff, 0xda, 0x00, 0x08, 0x01, 0x01, 0x00, 0x00, 0x3f, 0x00, 0x21, 0x42, 0xff, 0xd9,
    ];
    let iptc_city = b"\x1c\x02\x5a\x00\x04Rome";
    let mut foto_rec = iptc_city.to_vec();
    foto_rec.extend(1u16.to_be_bytes());
    foto_rec.extend(u32::try_from(iptc_city.len() + 10).unwrap().to_be_bytes());
    foto_rec.extend_from_slice(b"\xa1\xb2\xc3\xd4");
    let jpg_foto = [BASE_JPG, &foto_rec].concat();
    let (output, report) = run_rewrite(&jpg_foto, vec![Edit::remove(tag(Iptc, "City"))]);
    assert_eq!(report.outcomes(), &[EditOutcome::Applied]);
    assert_eq!(md5_hex(&output), "2b14734f88b7dd25b7906f5d9d2eaa15");

    // Simultaneous -Trailer:All= and trailer edits delete the trailer cleanly.
    let (output, report) = run_rewrite(
        jpeg_file(),
        vec![
            Edit::set(tag(PhotoMechanic, "Tagged"), "No"),
            Edit::remove(tag(Trailer, "All")),
        ],
    );
    assert_eq!(
        report.outcomes(),
        &[EditOutcome::Absent, EditOutcome::Applied]
    );
    assert_eq!(md5_hex(&output), "51c2b74d699b80ac8c2d8f6e3570aff1");

    // TIFF supports deleting all trailers as well as individual trailer groups.
    for (source, edit, expected, digest) in [
        (
            tiff_file(),
            Edit::remove(tag(Trailer, "All")),
            EditOutcome::Applied,
            "cdada28b39a903ffb7709aa55077f648",
        ),
        (
            tiff_file(),
            Edit::remove(tag(Afcp, "All")),
            EditOutcome::Applied,
            "5023ab65b18703017bd377808d10eacf",
        ),
        (
            tiff_file(),
            Edit::remove(tag(FotoStation, "All")),
            EditOutcome::Applied,
            "04520c4278526da5f221170da9723ba0",
        ),
        (
            tiff_file(),
            Edit::remove(tag(PhotoMechanic, "All")),
            EditOutcome::Applied,
            "c20da58fdfe2f603a72ae8e3f537eac5",
        ),
        (
            tiff_file(),
            Edit::remove(tag(Vivo, "All")),
            EditOutcome::Applied,
            "b5743863c05b750e5d8d163e8d10406d",
        ),
    ] {
        let (output, report) = run_rewrite(source, vec![edit]);
        assert_eq!(report.outcomes(), &[expected]);
        assert_eq!(md5_hex(&output), digest);
    }

    let tiff_orig = fixture!("tests/data/tiff-trailers.tif");
    for (edit, digest) in [
        (
            Edit::remove(tag(Trailer, "All")),
            "cdada28b39a903ffb7709aa55077f648",
        ),
        (
            Edit::remove(tag(Afcp, "All")),
            "0c7324acc6e8d5cfb556d8c2834f2585",
        ),
    ] {
        let (output, report) = run_rewrite(tiff_orig, vec![edit]);
        assert_eq!(report.outcomes(), &[EditOutcome::Applied]);
        assert_eq!(md5_hex(&output), digest);
    }

    // Odd-length TIFF strip + padding byte is unchanged by -Trailer:All=;
    // trailing 0s or unknown bytes are removed and odd strips word-aligned.
    let pad_only = &tiff_file()[..124];
    let (output, report) = run_rewrite(pad_only, vec![Edit::remove(tag(Trailer, "All"))]);
    assert_eq!(report.outcomes(), &[EditOutcome::Absent]);
    assert_eq!(output, pad_only);

    let clean_odd = &tiff_file()[..123];
    let (output, report) = run_rewrite(clean_odd, vec![Edit::remove(tag(Trailer, "All"))]);
    assert_eq!(report.outcomes(), &[EditOutcome::Absent]);
    assert_eq!(output, clean_odd);

    let padded_zeros = [pad_only, &[0, 0, 0, 0]].concat();
    let (output, report) = run_rewrite(&padded_zeros, vec![Edit::remove(tag(Trailer, "All"))]);
    assert_eq!(report.outcomes(), &[EditOutcome::Applied]);
    assert_eq!(output, pad_only);

    let odd_with_unknown = [clean_odd, b"hello"].concat();
    let (output, report) = run_rewrite(&odd_with_unknown, vec![Edit::remove(tag(Trailer, "All"))]);
    assert_eq!(report.outcomes(), &[EditOutcome::Applied]);
    assert_eq!(output, pad_only);
}

#[test]
fn handles_le_afcp_stacked_mie_oneplus_vivo_and_samsung_trailers() {
    use Group::{Afcp, Ifd0, Iptc, Mie, Samsung, Trailer, Vivo};

    const BASE: &[u8] = &[
        0xff, 0xd8, 0xff, 0xc0, 0x00, 0x0b, 0x08, 0x00, 0x08, 0x00, 0x10, 0x01, 0x01, 0x11, 0x00,
        0xff, 0xda, 0x00, 0x08, 0x01, 0x01, 0x00, 0x00, 0x3f, 0x00, 0x21, 0x42, 0xff, 0xd9,
    ];
    let eoi = u32::try_from(BASE.len()).unwrap();

    // Little-endian AFCP (AXS*)
    let iptc_rec = b"\x1c\x02\x5a\x00\x04Rome";
    let mut axs_le = b"AXS*\x00\x01\x01\x00\0\0\0\0IPTC".to_vec();
    axs_le.extend(u32::try_from(iptc_rec.len()).unwrap().to_le_bytes());
    axs_le.extend((eoi + 24).to_le_bytes());
    axs_le.extend_from_slice(iptc_rec);
    axs_le.extend_from_slice(b"AXS*");
    axs_le.extend(eoi.to_le_bytes());
    axs_le.extend([0; 4]);
    let jpg_le = [BASE, &axs_le].concat();

    let le_read = read_bytes(&jpg_le, &Default::default()).unwrap();
    assert_eq!(
        le_read.get(&tag(Iptc, "City")).unwrap().display_value(),
        "Rome"
    );
    for (edit, digest) in [
        (
            Edit::set(tag(Iptc, "City"), "Paris"),
            "b5cab5995d4f1144d06f836b09502005",
        ),
        (
            Edit::set(tag(Ifd0, "Artist"), "Ada"),
            "118872671f078c91893c2e427d74b25d",
        ),
        (
            Edit::remove(tag(Iptc, "City")),
            "5ea075161ca86d8e18cba9c65b5daac0",
        ),
        (
            Edit::remove(tag(Afcp, "All")),
            "51c2b74d699b80ac8c2d8f6e3570aff1",
        ),
    ] {
        let (output, report) = run_rewrite(&jpg_le, vec![edit]);
        assert!(report.changed());
        assert_eq!(md5_hex(&output), digest);
    }

    // Stacked MIE + AFCP and AFCP + MIE
    let tiff_fixture = fixture!("tests/data/tiff-trailers.tif");
    let afcp_start = tiff_fixture.windows(4).position(|w| w == b"AXS!").unwrap();
    let foto_end = tiff_fixture
        .windows(4)
        .rposition(|w| w == b"\xa1\xb2\xc3\xd4")
        .unwrap()
        + 4;
    // Extract just the AFCP trailer from tiff-trailers (ends at FotoStation start).
    let afcp_end = tiff_fixture[afcp_start + 1..]
        .windows(4)
        .position(|w| w == b"AXS!")
        .map(|p| afcp_start + 1 + p + 12)
        .unwrap();
    assert!(afcp_end <= foto_end);
    let afcp_tr = &tiff_fixture[afcp_start..afcp_end];
    let mie = fixture!("tests/data/mie/no-meta.bin");

    for (blob, expected_warning, cases) in [
        (
            [BASE, mie, afcp_tr].concat(),
            "[minor] Adjusted AFCP offsets by -76",
            [
                (
                    Edit::set(tag(Mie, "Title"), "Edited"),
                    "c52e43aa6857c07ea66829ffd319a778",
                ),
                (
                    Edit::remove(tag(Mie, "All")),
                    "5dfef3c57fc21e163bff644d72fa2612",
                ),
                (
                    Edit::set(tag(Iptc, "City"), "Paris"),
                    "80330ed2e191c169fa03417517103284",
                ),
            ],
        ),
        (
            [BASE, afcp_tr, mie].concat(),
            "[minor] Adjusted AFCP offsets by -106",
            [
                (
                    Edit::set(tag(Mie, "Title"), "Edited"),
                    "4701441161d9547a45b428d15ad4fcf1",
                ),
                (
                    Edit::remove(tag(Mie, "All")),
                    "5dfef3c57fc21e163bff644d72fa2612",
                ),
                (
                    Edit::set(tag(Iptc, "City"), "Paris"),
                    "37f9069c7dd2137f5f2d9da78f05d9c5",
                ),
            ],
        ),
    ] {
        for (edit, digest) in cases {
            let (output, report) = run_rewrite(&blob, vec![edit]);
            assert!(report.changed());
            assert_eq!(report.warnings(), [expected_warning]);
            assert_eq!(md5_hex(&output), digest);
        }
    }

    // OnePlus + AFCP refuses rewrites (unless deleting Trailer:All=), while AFCP + OnePlus copies verbatim.
    let oneplus = fixture!("tests/data/oneplus-trailer.bin");
    let oneplus_afcp = [BASE, oneplus, afcp_tr].concat();
    let mut out = Vec::new();
    let err = rewrite(
        &mut Cursor::new(&oneplus_afcp),
        &mut out,
        &EditPlan::from([Edit::set(tag(Ifd0, "Artist"), "Ada")]),
        &Default::default(),
    )
    .unwrap_err();
    assert!(matches!(
        err,
        prasasti_gambar::Error::UnsafeRewrite("Error rewriting OnePlus trailer")
    ));
    let (output, _) = run_rewrite(&oneplus_afcp, vec![Edit::remove(tag(Trailer, "All"))]);
    assert_eq!(output, BASE);

    let afcp_oneplus = [BASE, afcp_tr, oneplus].concat();
    let (output, _) = run_rewrite(&afcp_oneplus, vec![Edit::set(tag(Ifd0, "Artist"), "Ada")]);
    assert_eq!(md5_hex(&output), "f6ef48b9060241c6d81fc829087f30bf");
    let (output, _) = run_rewrite(&afcp_oneplus, vec![Edit::set(tag(Iptc, "City"), "Paris")]);
    assert_eq!(md5_hex(&output), "87bfef637fbc912e98ea33408d1e11f9");
    let (output, _) = run_rewrite(&afcp_oneplus, vec![Edit::remove(tag(Trailer, "All"))]);
    assert_eq!(output, BASE);

    // Vivo with both HDRImage and JSONInfo
    let vivo_hdr = [
        BASE,
        b"streamdata",
        BASE,
        b"streaminfo",
        b"vivo{\"a\":1}\0",
        b"\xff\xff\xff\xff\x1b*9HWfu\x84\x93\xa2\xb1",
    ]
    .concat();
    let vivo_read = read_bytes(&vivo_hdr, &Default::default()).unwrap();
    assert_eq!(
        vivo_read
            .get(&tag(Vivo, "HDRImage"))
            .unwrap()
            .binary_value()
            .unwrap(),
        Some(BASE)
    );
    assert_eq!(
        vivo_read
            .get(&tag(Vivo, "JSONInfo"))
            .unwrap()
            .display_value(),
        "{\"a\":1}"
    );
    let (output, _) = run_rewrite(&vivo_hdr, vec![Edit::set(tag(Ifd0, "Artist"), "Ada")]);
    assert_eq!(md5_hex(&output), "efa86f5bf50f3af35002442498167c2c");

    // Samsung QDIOBS with audio + VideoOffsetSize + Version + QDIO relocation + unknown tags
    let seft_entry = |name: &[u8], val: &[u8]| {
        let mut out = vec![0; 4];
        out.extend(u32::try_from(name.len()).unwrap().to_le_bytes());
        out.extend_from_slice(name);
        out.extend_from_slice(val);
        out
    };
    let e1 = seft_entry(b"SoundShot_000", b"AUDIO123");
    let e2 = seft_entry(b"Image_UTC_Data", b"1700000000123");
    let e5 = seft_entry(b"MotionPhoto_Data", b"mpv2\0\0\0\x10\0\0\0\x20");
    let e4 = seft_entry(b"MotionPhoto_Version", b"mpv3");
    let e3 = seft_entry(b"MCC_Data", b"204");
    let entries: Vec<(u16, &[u8])> = vec![
        (0x0100, &e1),
        (0x0a01, &e2),
        (0x0a30, &e5),
        (0x0a31, &e4),
        (0x0aa1, &e3),
    ];
    let mut blocks = Vec::new();
    for (_, data) in &entries {
        blocks.extend_from_slice(data);
    }
    let mut sefh = b"SEFH".to_vec();
    sefh.extend(101u32.to_le_bytes());
    sefh.extend(u32::try_from(entries.len()).unwrap().to_le_bytes());
    let mut cur = 0usize;
    for (id, data) in &entries {
        let noff = blocks.len() - cur;
        sefh.extend(0u16.to_le_bytes());
        sefh.extend(id.to_le_bytes());
        sefh.extend(u32::try_from(noff).unwrap().to_le_bytes());
        sefh.extend(u32::try_from(data.len()).unwrap().to_le_bytes());
        cur += data.len();
    }
    let sefh_len = u32::try_from(sefh.len()).unwrap();
    sefh.extend(sefh_len.to_le_bytes());
    sefh.extend_from_slice(b"SEFT");
    let audio_abs = u32::try_from(BASE.len() + 8 + b"SoundShot_000".len()).unwrap();
    let mut qdio = b"QDIO".to_vec();
    qdio.extend(101u32.to_le_bytes());
    qdio.extend(1u32.to_le_bytes());
    qdio.extend(audio_abs.to_le_bytes());
    qdio.extend((audio_abs + 8).to_le_bytes());
    qdio.extend(20u32.to_le_bytes());
    qdio.extend_from_slice(b"QDIOBS");
    let jpg_sam = [BASE, &blocks, &sefh, &qdio].concat();

    let mut read_opts = prasasti_gambar::ReadOptions::default();
    read_opts.unknown_tags = true;
    let sam_read = read_bytes(&jpg_sam, &read_opts).unwrap();
    assert_eq!(
        sam_read
            .get(&tag(Samsung, "EmbeddedAudioFile"))
            .unwrap()
            .binary_value()
            .unwrap(),
        Some(b"AUDIO123".as_slice())
    );
    assert_eq!(
        sam_read
            .get(&tag(Samsung, "EmbeddedVideoOffsetSize"))
            .unwrap()
            .display_value(),
        "16 32"
    );
    assert_eq!(
        sam_read
            .get(&tag(Samsung, "SamsungMotionPhotoVersion"))
            .unwrap()
            .display_value(),
        "mpv3"
    );
    assert!(
        sam_read
            .get(&tag(Samsung, "SamsungTrailer_0x0a01"))
            .is_some()
    );

    let (output, _) = run_rewrite(&jpg_sam, vec![Edit::set(tag(Ifd0, "Artist"), "Ada")]);
    assert_eq!(md5_hex(&output), "1defc893080c52f6daf70bbc98379561");
}
