use prasasti_gambar::{Group, ReadOptions, TagSelector, Value, read_bytes};

fn profile_file() -> &'static [u8] {
    fixture!("tests/data/structured.icc")
}

#[test]
fn reads_structured_icc_elements_as_exiftool_does() {
    let metadata = read_bytes(profile_file(), &ReadOptions::default()).unwrap();
    assert!(metadata.diagnostics().is_empty());
    for (group, name, raw, displayed) in [
        (Group::IccChrm, "ChromaticityChannels", "3", "3"),
        (Group::IccChrm, "ChromaticityColorant", "1", "ITU-R BT.709"),
        (
            Group::IccChrm,
            "ChromaticityChannel1",
            "0.64 0.33",
            "0.64 0.33",
        ),
        (
            Group::IccChrm,
            "ChromaticityChannel2",
            "0.3 0.60001",
            "0.3 0.60001",
        ),
        (
            Group::IccChrm,
            "ChromaticityChannel3",
            "0.14999 0.06",
            "0.14999 0.06",
        ),
        (Group::IccCicp, "ColorPrimaries", "9", "BT.2020, BT.2100"),
        (
            Group::IccCicp,
            "TransferCharacteristics",
            "16",
            "SMPTE ST 2084, ITU BT.2100 PQ",
        ),
        (
            Group::IccCicp,
            "MatrixCoefficients",
            "9",
            "BT.2020 non-constant luminance, BT.2100 YCbCr",
        ),
        (Group::IccCicp, "VideoFullRangeFlag", "1", "Full"),
        (Group::IccClrt, "ColorantCount", "2", "2"),
        (Group::IccClrt, "Colorant1Name", "Red", "Red"),
        (
            Group::IccClrt,
            "Colorant1Coordinates",
            "100 200 300",
            "100 200 300",
        ),
        (Group::IccClrt, "Colorant2Name", "Green", "Green"),
        (
            Group::IccClrt,
            "Colorant2Coordinates",
            "400 500 600",
            "400 500 600",
        ),
        (Group::IccMeta, "MediaColor", "paper white", "paper white"),
        (Group::IccMeta, "CustomStock", "Café", "Café"),
    ] {
        let tag = metadata.get(&TagSelector::qualified(group, name)).unwrap();
        assert_eq!(tag.value().to_string(), raw, "{name}");
        assert_eq!(tag.display_value(), displayed, "{name}");
        assert_eq!(tag.group().family(), "ICC_Profile");
    }
    assert!(
        metadata
            .get(&TagSelector::named("ICC_Profile_Xtra"))
            .is_none()
    );

    let mut options = ReadOptions::default();
    options.unknown_tags = true;
    let metadata = read_bytes(profile_file(), &options).unwrap();
    let get = |name| {
        metadata
            .get(&TagSelector::qualified(Group::IccProfile, name))
            .unwrap()
    };
    assert_eq!(get("ICC_Profile_Xtra").value(), &Value::from("Extra data"));
    assert_eq!(
        get("ICC_Profile_0foo").binary_value().unwrap(),
        Some(b"data\0\0\0\0\0\0\0\x01\x01\x02".as_slice()),
    );
}

#[test]
fn reports_invalid_icc_dictionary_offsets() {
    let mut malformed = profile_file().to_vec();
    let position = malformed
        .windows(4)
        .position(|bytes| bytes == b"dict")
        .unwrap();
    malformed[position + 16..position + 20].copy_from_slice(&1u32.to_be_bytes());
    let metadata = read_bytes(&malformed, &ReadOptions::default()).unwrap();
    assert_eq!(
        metadata.diagnostics()[0].message,
        "Corrupted ICC meta dictionary"
    );
    assert!(metadata.get(&TagSelector::named("MediaColor")).is_none());
}

#[test]
fn prints_unlisted_header_signatures_as_unknown() {
    // printed by the reference for this profile
    let metadata = read_bytes(
        fixture!("tests/data/icc-unknown.icc"),
        &ReadOptions::default(),
    )
    .unwrap();
    for (name, displayed) in [
        ("ProfileCMMType", "Unknown (mtk )"),
        ("ProfileClass", "Display Device Profile"),
        ("PrimaryPlatform", "Unknown ()"),
        ("DeviceManufacturer", "Unknown (MTK )"),
        ("ProfileCreator", "Unknown (Zz9 )"),
    ] {
        let tag = metadata
            .get(&TagSelector::qualified(Group::IccHeader, name))
            .unwrap();
        assert_eq!(tag.display_value(), displayed, "{name}");
    }
}
