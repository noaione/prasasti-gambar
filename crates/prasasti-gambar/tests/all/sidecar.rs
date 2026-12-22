use std::io::Cursor;

use prasasti_gambar::{
    Edit, EditOutcome, EditPlan, Error, Group, ReadOptions, SidecarFormat, TagSelector, Value,
    WriteOptions, create_sidecar, create_sidecar_as, read_bytes, rewrite,
};

// written by the reference: `-XMP:Title=x -Subject=a -Make=Canon new.xmp`
fn created_file() -> &'static [u8] {
    fixture!("tests/data/created.xmp")
}

fn options() -> WriteOptions {
    let mut options = WriteOptions::default();
    options.xmp_toolkit = Some("Image::ExifTool 13.64".into());
    options
}

#[test]
fn creates_the_same_sidecar_as_the_reference() {
    let plan = EditPlan::from([
        Edit::set(TagSelector::qualified(Group::Xmp, "Title"), "x"),
        Edit::set(TagSelector::named("Subject"), "a"),
        Edit::set(TagSelector::named("Make"), "Canon"),
    ]);
    let mut created = Vec::new();
    let report = create_sidecar(&mut created, &plan, &options()).unwrap();
    assert_eq!(report.outcomes(), &[EditOutcome::Applied; 3]);
    assert_eq!(
        String::from_utf8_lossy(&created),
        String::from_utf8_lossy(created_file())
    );
}

#[test]
fn reads_and_rewrites_a_sidecar() {
    let info = read_bytes(created_file(), &ReadOptions::default()).unwrap();
    let file_type = info.get(&TagSelector::named("FileType")).unwrap();
    assert_eq!(file_type.value(), &Value::from("XMP"));
    assert_eq!(
        info.get(&TagSelector::named("Make")).unwrap().location(),
        "XMP-tiff"
    );

    // removing a tag that is not there copies the file
    let plan = EditPlan::from([Edit::remove(TagSelector::named("Headline"))]);
    let mut copy = Vec::new();
    let report = rewrite(
        &mut Cursor::new(created_file()),
        &mut copy,
        &plan,
        &options(),
    )
    .unwrap();
    assert_eq!(report.outcomes(), &[EditOutcome::Absent]);
    assert_eq!(copy, created_file());

    // the last tag gone still leaves a packet
    let plan = EditPlan::from([
        Edit::remove(TagSelector::named("Title")),
        Edit::remove(TagSelector::named("Subject")),
        Edit::remove(TagSelector::named("Make")),
    ]);
    let mut empty = Vec::new();
    rewrite(
        &mut Cursor::new(created_file()),
        &mut empty,
        &plan,
        &options(),
    )
    .unwrap();
    let text = String::from_utf8(empty).unwrap();
    assert!(text.contains("<rdf:RDF") && text.ends_with("<?xpacket end='w'?>"));
}

#[test]
fn restores_group_names_and_printed_values_from_exiftool_xml() {
    // ExifTool 13.64 -X -l -t on a JPEG with EXIF, IPTC and XMP.
    let info = read_bytes(
        fixture!("tests/data/exiftool-export.xml"),
        &ReadOptions::default(),
    )
    .unwrap();
    assert!(info.diagnostics().is_empty());
    for (family, location, name, value) in [
        ("File", "File", "FileType", "XMP"),
        ("XML", "XML-File", "FileType", "JPEG"),
        ("XML", "XML-ExifTool", "ExifToolVersion", "13.64"),
        ("XML", "XML-System", "FileName", "metadata.jpg"),
        ("EXIF", "IFD0", "Artist", "Tess & Pat"),
        ("EXIF", "IFD0", "Orientation", "Rotate 90 CW"),
        ("IPTC", "IPTC", "Keywords", "example"),
    ] {
        let tags: Vec<_> = info
            .tags()
            .iter()
            .filter(|tag| (tag.family(), tag.location(), tag.name()) == (family, location, name))
            .collect();
        assert_eq!(tags.len(), 1, "{family}:{location}:{name}");
        assert_eq!(tags[0].value(), &Value::from(value));
        assert_eq!(tags[0].display_value(), value);
    }
    let artist = info
        .get(&TagSelector::qualified(Group::Ifd0, "Artist"))
        .unwrap();
    assert_eq!(artist.value(), &Value::from("Tess & Pat"));
    let subject = info
        .get(&TagSelector::qualified(Group::Xmp, "Subject"))
        .unwrap();
    assert_eq!(subject.location(), "XMP-dc");
    assert_eq!(
        subject.value(),
        &Value::List(vec![Value::from("alpha"), Value::from("beta")])
    );
}

#[test]
fn rejects_other_files() {
    let result = read_bytes(b"plain text", &ReadOptions::default());
    assert!(matches!(result, Err(Error::UnsupportedFormat)));
}

#[test]
fn creates_and_edits_exif_and_exv_sidecars() {
    let artist = TagSelector::qualified(Group::Ifd0, "Artist");
    let plan = EditPlan::from([Edit::set(artist.clone(), "A")]);
    for (format, file_type, fixture) in [
        (
            SidecarFormat::Exif,
            "EXIF",
            fixture!("tests/data/created.exif"),
        ),
        (
            SidecarFormat::Exv,
            "EXV",
            fixture!("tests/data/created.exv"),
        ),
    ] {
        let mut created = Vec::new();
        let report = create_sidecar_as(format, &mut created, &plan, &options()).unwrap();
        assert_eq!(report.outcomes(), &[EditOutcome::Applied]);
        assert_eq!(created, fixture);
        let info = read_bytes(&created, &ReadOptions::default()).unwrap();
        assert_eq!(
            info.get(&TagSelector::named("FileType")).unwrap().value(),
            &Value::from(file_type)
        );
        let mut updated = Vec::new();
        let plan = EditPlan::from([Edit::set(artist.clone(), "Alison")]);
        rewrite(&mut Cursor::new(created), &mut updated, &plan, &options()).unwrap();
        let image = read_bytes(&updated, &ReadOptions::default()).unwrap();
        assert_eq!(image.get(&artist).unwrap().value(), &Value::from("Alison"));
    }
}

#[test]
fn creates_and_reads_an_icc_sidecar() {
    let mut profile = vec![0; 132];
    profile[..4].copy_from_slice(&132u32.to_be_bytes());
    profile[12..24].copy_from_slice(b"mntrRGB XYZ ");
    profile[36..40].copy_from_slice(b"acsp");
    let plan = EditPlan::from([Edit::set(
        TagSelector::named("ICC_Profile"),
        Value::Bytes(profile.clone()),
    )]);
    let mut created = Vec::new();
    let report = create_sidecar_as(SidecarFormat::Icc, &mut created, &plan, &options()).unwrap();
    assert!(report.changed());
    assert_eq!(created, profile);
    let image = read_bytes(&created, &ReadOptions::default()).unwrap();
    assert_eq!(
        image.get(&TagSelector::named("FileType")).unwrap().value(),
        &Value::from("ICC")
    );
    let deletion = EditPlan::from([Edit::remove(TagSelector::named("ICC_Profile"))]);
    let mut output = Vec::new();
    let result = rewrite(
        &mut Cursor::new(created),
        &mut output,
        &deletion,
        &options(),
    );
    assert!(matches!(result, Err(Error::UnsafeRewrite(_))));
    assert!(output.is_empty());
}

#[test]
fn rewrites_wide_xmp_sidecars_as_utf8() {
    let packet = String::from_utf8_lossy(created_file()).replace(">x<", ">🦊<");
    let title = TagSelector::qualified(Group::Xmp, "Title");
    let edit = EditPlan::from([Edit::set(title.clone(), "New title")]);
    let mut expected = Vec::new();
    rewrite(
        &mut Cursor::new(packet.as_bytes()),
        &mut expected,
        &edit,
        &options(),
    )
    .unwrap();
    let utf16: Vec<_> = packet.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let utf32: Vec<_> = packet
        .chars()
        .flat_map(|ch| u32::from(ch).to_be_bytes())
        .collect();
    for wide in [utf16, utf32] {
        let info = read_bytes(&wide, &ReadOptions::default()).unwrap();
        assert_eq!(info.get(&title).unwrap().value(), &Value::from("🦊"));
        let mut updated = Vec::new();
        rewrite(&mut Cursor::new(wide), &mut updated, &edit, &options()).unwrap();
        assert_eq!(updated, expected);
    }
}

#[test]
fn retains_the_bom_in_wrapperless_xmp() {
    let text = std::str::from_utf8(created_file()).unwrap();
    let start = text.find("<x:xmpmeta").unwrap();
    let end = text.rfind("<?xpacket").unwrap();
    let bare = format!("\u{feff}<!-- leading comment -->\n{}", &text[start..end]);
    let edit = EditPlan::from([Edit::set(TagSelector::named("Title"), "Edited")]);
    let mut updated = Vec::new();
    rewrite(&mut Cursor::new(bare), &mut updated, &edit, &options()).unwrap();
    assert!(updated.starts_with(b"\xef\xbb\xbf<x:xmpmeta"));
    assert!(updated.ends_with(b"</x:xmpmeta>\n"));
}

#[test]
fn rewrites_rdf_xml_without_adding_an_xmp_wrapper() {
    let original = br#"<?xml version="1.0"?>
<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
 <rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/">
  <dc:title><rdf:Alt><rdf:li xml:lang="x-default">Old</rdf:li></rdf:Alt></dc:title>
 </rdf:Description>
</rdf:RDF>"#;
    let title = TagSelector::qualified(Group::Xmp, "Title");
    let info = read_bytes(original, &ReadOptions::default()).unwrap();
    assert_eq!(info.get(&title).unwrap().value(), &Value::from("Old"));
    let edit = EditPlan::from([Edit::set(title, "New")]);
    let mut out = Vec::new();
    rewrite(&mut Cursor::new(original), &mut out, &edit, &options()).unwrap();
    // ExifTool 13.64 -XMP:Title=New.
    assert_eq!(out, fixture!("tests/data/updated.rdf.xml"));
}

#[test]
fn svg_and_inx_refuse_metadata_writes_before_producing_output() {
    let edit = EditPlan::from([Edit::set(TagSelector::named("Title"), "Changed")]);
    for (bytes, file_type) in [
        (
            b"<svg width='6in'><desc>Illustration</desc></svg>".as_slice(),
            "SVG",
        ),
        (
            br#"<?xml version="1.0"?>
<?aid type="document" ?>
<docu/>"#
                .as_slice(),
            "INX",
        ),
    ] {
        let info = read_bytes(bytes, &ReadOptions::default()).unwrap();
        assert_eq!(
            info.get(&TagSelector::named("FileType")).unwrap().value(),
            &Value::from(file_type)
        );
        let mut out = Vec::new();
        let result = rewrite(&mut Cursor::new(bytes), &mut out, &edit, &options());
        assert!(matches!(result, Err(Error::UnsafeRewrite(_))));
        assert!(out.is_empty());
    }
}

#[test]
fn inx_reports_an_incomplete_xmp_packet() {
    let bytes = br#"<?xml version="1.0"?>
<?aid type="document" ?>
<docu><![CDATA[<?xpacket begin=""?><rdf:RDF>"#;
    let info = read_bytes(bytes, &ReadOptions::default()).unwrap();
    assert_eq!(info.diagnostics()[0].message, "Missing xpacket end");
}

#[test]
fn repairs_simple_xmp_property_paths_when_editing() {
    let creator = TagSelector::qualified(Group::Xmp, "Creator");
    for (element, problem) in [
        (
            "<dc:Creator><rdf:Seq><rdf:li>Old</rdf:li></rdf:Seq></dc:Creator>",
            "tag ID case",
        ),
        (
            "<dc:creator><rdf:Bag><rdf:li>Old</rdf:li></rdf:Bag></dc:creator>",
            "list type",
        ),
        ("<dc:creator>Old</dc:creator>", "list type"),
    ] {
        let packet = format!(
            "<?xml version='1.0'?>\n\
             <rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'>\n\
             <rdf:Description rdf:about='' xmlns:dc='http://purl.org/dc/elements/1.1/'>\n\
             {element}<dc:source>Keep</dc:source>\n\
             </rdf:Description></rdf:RDF>"
        );
        for value in [None, Some("New")] {
            let edit = match value {
                None => Edit::remove(creator.clone()),
                Some(value) => Edit::set(creator.clone(), value),
            };
            let mut result = Vec::new();
            let report = rewrite(
                &mut Cursor::new(packet.as_bytes()),
                &mut result,
                &EditPlan::from([edit]),
                &options(),
            )
            .unwrap();
            assert_eq!(report.outcomes(), &[EditOutcome::Applied]);
            assert_eq!(
                report.warnings(),
                &[format!(
                    "[minor] Fixed incorrect {problem} for XMP-dc:Creator"
                )]
            );
            let text = std::str::from_utf8(&result).unwrap();
            assert!(text.contains("<dc:source>Keep</dc:source>"));
            assert!(!text.contains("Old"));
            if value.is_some() {
                assert!(text.contains("<dc:creator>\n   <rdf:Seq>\n    <rdf:li>New</rdf:li>"));
            } else {
                assert!(!text.contains("<dc:creator"));
            }
        }
    }
}

#[test]
fn decodes_xmp_properties_declared_as_base64() {
    let packet = fixture!("tests/data/typed-base64.xmp");
    let metadata = read_bytes(packet, &ReadOptions::default()).unwrap();
    let get = |name| {
        metadata
            .get(&TagSelector::qualified(Group::Xmp, name))
            .unwrap()
    };
    assert_eq!(get("Plain").value(), &Value::from("hello"));
    assert_eq!(get("Rational").value().as_f64(), Some(2.4));
    assert_eq!(get("Fallback").value(), &Value::from("A?B"));
    assert_eq!(
        get("Binary").binary_value().unwrap(),
        Some(b"A\0B".as_slice())
    );
    assert_eq!(
        get("CompatText").binary_value().unwrap(),
        Some(b"cable".as_slice())
    );
    assert_eq!(
        get("Long").binary_value().unwrap(),
        Some([b'a'; 101].as_slice())
    );
}

#[test]
fn names_foreign_fields_of_variable_namespace_structures() {
    // printed by the reference with `-struct`
    let packet = fixture!("tests/data/variable-namespace.xmp");
    let metadata = read_bytes(packet, &ReadOptions::default()).unwrap();
    let printed = |name| {
        metadata
            .get(&TagSelector::qualified(Group::Xmp, name))
            .unwrap()
            .printed_value()
    };
    let item = |fields: Vec<(&str, Value)>| {
        Value::List(vec![Value::Struct(
            fields
                .into_iter()
                .map(|(name, value)| (name.to_owned(), value))
                .collect(),
        )])
    };
    assert_eq!(
        printed("Pantry"),
        item(vec![
            ("DocumentID", Value::from("d")),
            (
                "XMP-exif:Flash",
                Value::Struct(vec![("Mode".into(), Value::from("Off"))])
            ),
            ("XMP-foo:Thing", Value::from("t")),
            ("XMP-tiff:Orientation", Value::from("Rotate 90 CW")),
        ])
    );
    assert_eq!(
        printed("ImageRegion"),
        item(vec![(
            "XMP-exif:ExposureProgram",
            Value::from("Program AE")
        )])
    );
}

#[test]
fn joins_xmp_lists_the_reference_converts_as_one_string() {
    // printed by the reference, with and without `-n`
    let packet = fixture!("tests/data/raw-join.xmp");
    let metadata = read_bytes(packet, &ReadOptions::default()).unwrap();
    let get = |name| {
        metadata
            .get(&TagSelector::qualified(Group::Xmp, name))
            .unwrap()
    };
    let lens = get("LensInfo");
    assert!(!lens.is_list());
    assert_eq!(lens.value(), &Value::from("24 70 2.8 undef"));
    assert_eq!(lens.display_value(), "24-70mm f/2.8-?");
    // only a print conversion, so the numeric value stays a list
    let subsampling = get("YCbCrSubSampling");
    assert!(subsampling.is_list());
    assert_eq!(
        subsampling.value(),
        &Value::List(vec![Value::from("2"), Value::from("1")])
    );
    assert_eq!(subsampling.display_value(), "YCbCr4:2:2 (2 1)");
}

#[test]
fn matches_namespace_uris_with_another_version_or_slash() {
    let packet = fixture!("tests/data/versioned-ns.xmp");
    let metadata = read_bytes(packet, &ReadOptions::default()).unwrap();
    let rating = metadata.get(&TagSelector::named("Rating")).unwrap();
    assert_eq!(rating.location(), "XMP-xmp");
    assert_eq!(
        metadata
            .get(&TagSelector::named("Urgency"))
            .unwrap()
            .location(),
        "XMP-photoshop"
    );
    assert!(
        metadata
            .diagnostics()
            .iter()
            .any(|d| d.message == "[minor] Fixed incorrect URI for xmlns:pp")
    );
    // written by the reference: `-XMP:Label=new`, toolkit version swapped in
    let plan = EditPlan::from([Edit::set(
        TagSelector::qualified(Group::Xmp, "Label"),
        "new",
    )]);
    let mut updated = Vec::new();
    rewrite(&mut Cursor::new(packet), &mut updated, &plan, &options()).unwrap();
    assert_eq!(
        String::from_utf8(updated).unwrap(),
        std::str::from_utf8(fixture!("tests/data/versioned-ns-label.xmp")).unwrap()
    );
}

#[test]
fn resolves_rdf_node_id_blank_nodes() {
    // printed by the reference with `-struct`
    let packet = fixture!("tests/data/blank-nodes.xmp");
    let metadata = read_bytes(packet, &ReadOptions::default()).unwrap();
    let names: Vec<_> = metadata.tags().iter().map(|tag| tag.name()).collect();
    assert_eq!(
        names[names.len() - 4..],
        ["Format", "Lost", "DerivedFrom", "Thing"]
    );
    let fields = |pairs: &[(&str, &str)]| {
        Value::Struct(
            pairs
                .iter()
                .map(|(name, value)| ((*name).to_owned(), Value::from(*value)))
                .collect(),
        )
    };
    let printed = |name| {
        metadata
            .get(&TagSelector::qualified(Group::Xmp, name))
            .unwrap()
            .printed_value()
    };
    assert_eq!(
        printed("DerivedFrom"),
        fields(&[("DocumentID", "doc1"), ("InstanceID", "inst1")])
    );
    assert_eq!(printed("Thing"), fields(&[("Attr", "a"), ("Inner", "i")]));
    // written by the reference: `-XMP:Label=new`, toolkit version swapped in
    let plan = EditPlan::from([Edit::set(
        TagSelector::qualified(Group::Xmp, "Label"),
        "new",
    )]);
    let mut updated = Vec::new();
    rewrite(&mut Cursor::new(packet), &mut updated, &plan, &options()).unwrap();
    assert_eq!(
        String::from_utf8(updated).unwrap(),
        std::str::from_utf8(fixture!("tests/data/blank-nodes-label.xmp")).unwrap()
    );
}

#[test]
fn warns_when_a_resource_is_written_as_a_literal() {
    let plan = EditPlan::from([
        Edit::set(TagSelector::qualified(Group::Xmp, "License"), "not a uri"),
        Edit::set(TagSelector::qualified(Group::Xmp, "Title"), "x"),
    ]);
    let mut updated = Vec::new();
    let report = rewrite(
        &mut Cursor::new(created_file()),
        &mut updated,
        &plan,
        &options(),
    )
    .unwrap();
    // the reference's warning for `-XMP-cc:License='not a uri'`
    assert_eq!(
        report.warnings(),
        ["[minor] XMP-cc:License written as a literal because value is not a valid URI"]
    );
    assert!(
        String::from_utf8(updated)
            .unwrap()
            .contains("<cc:license>not a uri</cc:license>")
    );
}

#[test]
fn cleans_unknown_xmp_names_and_pads_lang_alt_lists() {
    // printed by the reference with `-struct`
    let packet = "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description rdf:about=\"\" xmlns:foo=\"urn:foo\">
<foo:Odd\u{2182}Name>1</foo:Odd\u{2182}Name>
<foo:_x>2</foo:_x>
<foo:L><rdf:Bag>
<rdf:li><rdf:Alt><rdf:li xml:lang=\"x-default\">a</rdf:li></rdf:Alt></rdf:li>
<rdf:li><rdf:Alt><rdf:li xml:lang=\"x-default\">b</rdf:li><rdf:li xml:lang=\"de\">B</rdf:li></rdf:Alt></rdf:li>
</rdf:Bag></foo:L>
</rdf:Description></rdf:RDF></x:xmpmeta>";
    let metadata = read_bytes(packet.as_bytes(), &ReadOptions::default()).unwrap();
    let names: Vec<_> = metadata.tags().iter().map(|tag| tag.name()).collect();
    assert!(names.contains(&"OddName") && names.contains(&"Tag_x"));
    let german = metadata
        .get(&TagSelector::qualified(Group::Xmp, "TagL-de"))
        .unwrap();
    assert_eq!(
        german.value(),
        &Value::List(vec![Value::from(""), Value::from("B")])
    );
}

#[test]
fn names_repaired_iptc_core_tags_by_their_group() {
    let packet = b"<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description rdf:about=\"\" xmlns:Iptc4xmpCore=\"http://iptc.org/std/Iptc4xmpCore/1.0/xmlns/\">
<Iptc4xmpCore:Scene>011100</Iptc4xmpCore:Scene>
</rdf:Description></rdf:RDF></x:xmpmeta>";
    let scene = TagSelector::qualified(Group::Xmp, "Scene");
    let plan = EditPlan::from([Edit::set(
        scene,
        Value::List(vec![Value::from("011100"), Value::from("011200")]),
    )]);
    let mut updated = Vec::new();
    let report = rewrite(&mut Cursor::new(packet), &mut updated, &plan, &options()).unwrap();
    // the reference's warning for `-XMP-iptcCore:Scene+=011200`
    assert_eq!(
        report.warnings(),
        ["[minor] Fixed incorrect list type for XMP-iptcCore:Scene"]
    );
}

#[test]
fn converts_xmp_values_like_the_reference() {
    // one tag per Perl conversion, printed by the reference with TZ=UTC
    let packet = fixture!("tests/data/xmp-conversions.xmp");
    let metadata = read_bytes(packet, &ReadOptions::default()).unwrap();
    let printed: Vec<(&str, String)> = metadata
        .tags()
        .iter()
        .map(|tag| (tag.name(), tag.printed_value().to_string()))
        .collect();
    for expected in [
        ("ColorSpace", "Uncalibrated"),
        ("ExposureCompensation", "-2/3"),
        ("FNumber", "2.8"),
        ("SourceModified", "2021:03:04 05:06:07+05:30"),
        ("TimeStamp", "2020:09:13 12:26:40"),
        ("GPSAltitude", "123.25 m"),
        ("GPSAltitudeRef", "Below Sea Level"),
        ("GPSLatitude", "51 deg 30' 26.50\""),
        ("GPSLatitudeRef", "South"),
        ("GPSVersionID", "2.3.0.0"),
        ("NativeFormat", "L008"),
        ("StoredFormat", "12"),
        ("HDRGainMapVersion", "0.1.0.0"),
        ("GPSLatitude", "33 deg 51' 24.48\" S"),
        ("GPSLongitude", "151 deg 12' 55.08\" E"),
    ] {
        assert!(
            printed.contains(&(expected.0, expected.1.to_owned())),
            "{expected:?} in {printed:?}"
        );
    }
    let fields = |name| match metadata
        .get(&TagSelector::qualified(Group::Xmp, name))
        .unwrap()
        .printed_value()
    {
        Value::Struct(fields) => fields.clone(),
        Value::List(items) => match &items[0] {
            Value::Struct(fields) => fields.clone(),
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    };
    assert_eq!(
        fields("LocationCreated"),
        [
            (
                "GPSLatitude".to_owned(),
                Value::from("40 deg 26' 46.02\" S")
            ),
            (
                "GPSLongitude".to_owned(),
                Value::from("79 deg 58' 56.00\" E")
            ),
        ]
    );
    assert_eq!(
        fields("Pose"),
        [(
            "Timestamp".to_owned(),
            Value::from("2020:09:13 12:26:40.123+00:00")
        )]
    );
}

#[test]
fn drops_base64_numbers_too_short_for_their_type() {
    // the reference keeps only the two whose data is long enough
    let xmp = br#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
<rdf:Description rdf:about="" xmlns:ast="http://ns.nikon.com/asteroid/1.0/">
<ast:GPSAltitude>AAAA</ast:GPSAltitude>
<ast:GPSLatitudeRef>AA==</ast:GPSLatitudeRef>
<ast:GPSLongitudeRef>AQAAAA==</ast:GPSLongitudeRef>
<ast:GPSMapDatum>AAAAAAAAWUA=</ast:GPSMapDatum>
</rdf:Description></rdf:RDF></x:xmpmeta>"#;
    let metadata = read_bytes(xmp, &ReadOptions::default()).unwrap();
    let tags: Vec<_> = metadata
        .tags()
        .iter()
        .filter(|tag| tag.group() == Group::Xmp)
        .map(|tag| format!("{}: {}", tag.name(), tag.display_value()))
        .collect();
    assert_eq!(
        tags,
        ["GPSLongitudeRef: Unknown (1)", "GPSMapDatum: AAAAAAAAWUA="]
    );
}

#[test]
fn writes_empty_and_variable_namespace_structures_like_the_reference() {
    // written by the reference from the same values
    let s = |fields: Vec<(&str, Value)>| {
        Value::Struct(
            fields
                .into_iter()
                .map(|(name, value)| (name.to_owned(), value))
                .collect(),
        )
    };
    let v = |text: &str| Value::from(text);
    let set = |name, value| Edit::set(TagSelector::qualified(Group::Xmp, name), value);
    let plan = EditPlan::from([
        set("LocationCreated", s(vec![])),
        set("DerivedFrom", s(vec![])),
        set(
            "RegionInfo",
            s(vec![(
                "RegionList",
                Value::List(vec![
                    s(vec![
                        ("Name", v("a")),
                        (
                            "Extensions",
                            s(vec![
                                ("XMP-xmp:Rating", v("3")),
                                ("Title-fr", v("y")),
                                ("City", v("Paris")),
                                ("xmp:Rating", v("3")),
                            ]),
                        ),
                    ]),
                    s(vec![
                        ("Name", v("c")),
                        ("Extensions", s(vec![("Rating", v("3"))])),
                    ]),
                ]),
            )]),
        ),
        set(
            "ImageRegion",
            Value::List(vec![
                s(vec![]),
                s(vec![("Name", v("b")), ("XMP-dc:Creator", v("z"))]),
            ]),
        ),
        set(
            "Pantry",
            Value::List(vec![s(vec![("InstanceID", v("i")), ("Label", v("l"))])]),
        ),
    ]);
    let mut created = Vec::new();
    let report = create_sidecar(&mut created, &plan, &options()).unwrap();
    assert_eq!(report.outcomes(), &[EditOutcome::Applied; 5]);
    assert_eq!(
        report.warnings(),
        ["Improperly formed structure in MWG Extensions Rating"]
    );
    assert_eq!(
        String::from_utf8_lossy(&created),
        String::from_utf8_lossy(fixture!("tests/data/structs.xmp"))
    );
}

#[test]
fn prints_unlisted_values_of_pass_through_lookups_as_themselves() {
    // printed by the reference: OTHER returns the value, except GPSAltitudeRef's
    let metadata = read_bytes(
        fixture!("tests/data/xmp-other.xmp"),
        &ReadOptions::default(),
    )
    .unwrap();
    let shown = |name| {
        metadata
            .get(&TagSelector::qualified(Group::Xmp, name))
            .unwrap()
            .display_value()
    };
    assert_eq!(shown("ApproximateFocusDistance"), "0.098");
    let flash = metadata
        .get(&TagSelector::qualified(Group::Xmp, "Flash"))
        .unwrap()
        .printed_value();
    assert_eq!(
        flash,
        Value::Struct(vec![
            ("Fired".into(), Value::from("maybe")),
            ("Function".into(), Value::from("False")),
        ])
    );
    assert_eq!(shown("GPSAltitudeRef"), "Unknown (7)");
}

#[test]
fn rewrites_an_exiftool_xml_export_like_the_reference() {
    // the reference's `-XMP-dc:Description="New caption"` on its own
    // numeric `-X -n` export
    let export = fixture!("tests/data/exiftool-numeric.xml");
    let expected = fixture!("tests/data/exiftool-numeric-updated.xml");
    let plan = EditPlan::from([Edit::set(
        TagSelector::qualified(Group::Xmp, "Description"),
        "New caption",
    )]);
    let mut out = Vec::new();
    let report = rewrite(&mut Cursor::new(export), &mut out, &plan, &options()).unwrap();
    assert_eq!(report.outcomes(), &[EditOutcome::Applied]);
    assert_eq!(
        String::from_utf8_lossy(&out),
        String::from_utf8_lossy(expected)
    );
    let info = read_bytes(&out, &ReadOptions::default()).unwrap();
    let orientation = info
        .get(&TagSelector::qualified(Group::Ifd0, "Orientation"))
        .unwrap();
    assert_eq!(orientation.family(), "EXIF");

    let xml_info = read_bytes(
        fixture!("../../sandbox/exiftool-13.70/t/images/XMP.xml"),
        &ReadOptions::default(),
    )
    .unwrap();
    assert_eq!(
        xml_info
            .get(&TagSelector::qualified(
                Group::Composite,
                "FocalLength35efl"
            ))
            .unwrap()
            .display_value(),
        "8.6 mm"
    );
    assert_eq!(
        xml_info
            .get(&TagSelector::qualified(Group::Composite, "ImageSize"))
            .unwrap()
            .display_value(),
        "8x8"
    );
    assert_eq!(
        xml_info
            .get(&TagSelector::qualified(Group::Composite, "ShutterSpeed"))
            .unwrap()
            .display_value(),
        "1/213"
    );
    assert!(
        xml_info
            .get(&TagSelector::qualified(Group::Composite, "LightValue"))
            .is_none()
    );

    let xmp_info = read_bytes(
        fixture!("../../sandbox/exiftool-13.70/t/images/XMP.xmp"),
        &ReadOptions::default(),
    )
    .unwrap();
    assert_eq!(
        xmp_info
            .get(&TagSelector::qualified(
                Group::Composite,
                "FocalLength35efl"
            ))
            .unwrap()
            .display_value(),
        "5.8 mm (35 mm equivalent: 35.3 mm)"
    );
    assert_eq!(
        xmp_info
            .get(&TagSelector::qualified(Group::Composite, "Aperture"))
            .unwrap()
            .display_value(),
        "2.8"
    );
    assert_eq!(
        xmp_info
            .get(&TagSelector::qualified(Group::Composite, "ShutterSpeed"))
            .unwrap()
            .display_value(),
        "0.4"
    );
    assert_eq!(
        xmp_info
            .get(&TagSelector::qualified(Group::Composite, "ImageSize"))
            .unwrap()
            .display_value(),
        "1136x852"
    );

    let xmp2_info = read_bytes(
        fixture!("../../sandbox/exiftool-13.70/t/images/XMP2.xmp"),
        &ReadOptions::default(),
    )
    .unwrap();
    assert_eq!(
        xmp2_info
            .get(&TagSelector::qualified(Group::Composite, "LensID"))
            .unwrap()
            .display_value(),
        "18.0-55.0mm"
    );
}

#[test]
fn selection_helpers_filter_location_document_id_and_priority() {
    use prasasti_gambar::{
        Edit, EditPlan, Group, Metadata, ReadOptions, TagSelector, WriteOptions, read_bytes,
        rewrite,
    };

    // Location & unique_tags / group selection / ID lookup on XMP + EXIF JPEG.
    let mut out = Vec::new();
    let plan = EditPlan::from([
        Edit::set(TagSelector::qualified(Group::Iptc, "City"), "Old Town"),
        Edit::set(TagSelector::qualified(Group::Xmp, "City"), "New Town"),
        Edit::set(TagSelector::qualified(Group::Ifd0, "Artist"), "Ada"),
    ]);
    let jpeg = fixture!("../../sandbox/exiftool-13.70/t/images/GPS.jpg");
    rewrite(
        &mut std::io::Cursor::new(jpeg),
        &mut out,
        &plan,
        &WriteOptions::default(),
    )
    .unwrap();
    let meta: Metadata = read_bytes(&out, &ReadOptions::default()).unwrap();

    // IPTC appears before XMP and both have equal priority: ExifTool picks later XMP tag.
    assert_eq!(
        meta.get(&TagSelector::named("City"))
            .unwrap()
            .display_value(),
        "New Town"
    );
    assert_eq!(
        meta.get(&TagSelector::named("City").in_location("IPTC"))
            .unwrap()
            .display_value(),
        "Old Town"
    );
    assert_eq!(
        meta.get(&TagSelector::named("City").in_location("XMP-photoshop"))
            .unwrap()
            .display_value(),
        "New Town"
    );
    assert!(meta.select_group(Group::Ifd0).any(|t| t.name() == "Artist"));

    let artist = meta
        .get(&TagSelector::qualified(Group::Ifd0, "Artist"))
        .unwrap();
    assert_eq!(meta.select_by_id(artist.id()).count(), 1);
    assert_eq!(meta.get_by_id(artist.id()).unwrap().display_value(), "Ada");

    // unique_tags yields one entry per case-insensitive tag name matching get().
    let unique = meta.unique_tags();
    let cities: Vec<_> = unique.iter().filter(|t| t.name() == "City").collect();
    assert_eq!(cities.len(), 1);
    assert_eq!(cities[0].display_value(), "New Town");

    // Document filtering against main document and HEIC subdocuments.
    assert_eq!(
        meta.get(&TagSelector::named("Artist").main_document())
            .unwrap()
            .display_value(),
        "Ada"
    );
    let heic = read_bytes(
        fixture!("tests/data/heic-multiple-images.heic"),
        &ReadOptions::default(),
    )
    .unwrap();
    let aux_sel = TagSelector::qualified(Group::QuickTime, "AuxiliaryImageType");
    assert!(heic.get(&aux_sel.clone().main_document()).is_none());
    assert!(heic.get(&aux_sel.clone().document_number(1)).is_none());
    assert_eq!(
        heic.get(&aux_sel.clone().document_number(2))
            .unwrap()
            .display_value(),
        "urn:mpeg:hevc:2015:auxid:1"
    );
    assert_eq!(
        heic.get(&aux_sel.in_document([2])).unwrap().display_value(),
        "urn:mpeg:hevc:2015:auxid:1"
    );
}

#[test]
fn a_list_iso_gives_no_light_value() {
    // the structured reference sees XMP's ISO Seq as an array, which its
    // CalculateLV reads as 0
    let xmp = "<x:xmpmeta xmlns:x='adobe:ns:meta/'><rdf:RDF \
        xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><rdf:Description \
        rdf:about='' xmlns:exif='http://ns.adobe.com/exif/1.0/'>\
        <exif:FNumber>8/1</exif:FNumber><exif:ExposureTime>1/100</exif:ExposureTime>\
        <exif:ISOSpeedRatings><rdf:Seq><rdf:li>200</rdf:li></rdf:Seq></exif:ISOSpeedRatings>\
        </rdf:Description></rdf:RDF></x:xmpmeta>";
    let info =
        prasasti_gambar::read_bytes(xmp.as_bytes(), &prasasti_gambar::ReadOptions::default())
            .unwrap();
    assert!(
        info.get(&prasasti_gambar::TagSelector::named("ShutterSpeed"))
            .is_some()
    );
    assert!(
        info.get(&prasasti_gambar::TagSelector::named("LightValue"))
            .is_none()
    );
}
