//! MIE trailers on JPEG files, pinned to ExifTool 13.64's `-a -G1 -s`
//! listing of each file, and MIE writes pinned to its output. The fixtures
//! come from `tools/mk_mie_fixtures.py`; the `-edited` ones are ExifTool's
//! `-n -o` output for the edits each test names.

use std::io::Cursor;

use prasasti_gambar::{
    Edit, EditOutcome, EditPlan, Error, Group, Rational, ReadOptions, Tag, TagSelector, Value,
    WriteOptions, WriteReport, read_bytes, rewrite,
};

fn data(name: &str) -> Vec<u8> {
    std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data")
            .join(name),
    )
    .unwrap()
}

/// Reads a fixture and checks its MIE, EXIF, IPTC and XMP rows, listed by
/// family 1 group in the order each group was first found, and its warnings.
fn check(
    name: &str,
    expected: &[(&str, &str, &str)],
    warnings: &[(&str, &str)],
) -> prasasti_gambar::Metadata {
    let metadata = read_bytes(&data(name), &ReadOptions::default()).unwrap();
    let tags: Vec<&Tag> = metadata
        .tags()
        .iter()
        .filter(|tag| !matches!(tag.group(), Group::File | Group::Jfif | Group::Composite))
        .collect();
    let mut order: Vec<&str> = Vec::new();
    for tag in &tags {
        if !order.contains(&tag.location()) {
            order.push(tag.location());
        }
    }
    let mut rows: Vec<_> = tags
        .iter()
        .map(|tag| {
            (
                order.iter().position(|group| *group == tag.location()),
                tag.location().to_owned(),
                tag.name().to_owned(),
                // the listing joins list items with commas
                match tag.value() {
                    Value::List(items) if tag.is_list() => items
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join(", "),
                    _ => tag.display_value(),
                },
            )
        })
        .collect();
    rows.sort_by_key(|row| row.0);
    let rows: Vec<_> = rows.into_iter().map(|row| (row.1, row.2, row.3)).collect();
    let expected: Vec<_> = expected
        .iter()
        .map(|(group, name, value)| ((*group).to_owned(), (*name).to_owned(), (*value).to_owned()))
        .collect();
    assert_eq!(rows, expected);
    let found: Vec<_> = metadata
        .diagnostics()
        .iter()
        .map(|item| {
            (
                item.location.as_deref().unwrap_or(""),
                item.message.as_str(),
            )
        })
        .collect();
    assert_eq!(found, warnings);
    metadata
}

#[test]
fn reads_every_mie_group_with_units_locales_and_formats() {
    let metadata = check(
        "mie-groups.jpg",
        &[
            ("MIE-Main", "SubfileMIMEType", "image/jpeg"),
            ("MIE-Main", "TrailerSignature", ""),
            ("MIE-Audio", "Channels", "2"),
            ("MIE-Audio", "AudioCompression", "MP3"),
            ("MIE-Audio", "Duration", "0:01:35"),
            ("MIE-Audio", "SampleRate", "44100"),
            ("MIE-Camera", "Brightness", "-1"),
            ("MIE-Camera", "ColorBalance", "1 1.5 1.25"),
            ("MIE-Camera", "ExposureTime", "1/250"),
            ("MIE-Camera", "ISO", "400"),
            ("MIE-Camera", "ImageStabilization", "3"),
            ("MIE-Camera", "Make", "Maker"),
            ("MIE-Flash", "FlashExposureComp", "-0.3333333333"),
            ("MIE-Flash", "FlashFired", "Yes"),
            ("MIE-Flash", "FlashType", "Internal"),
            ("MIE-Extender", "ExtenderMagnification", "1.4"),
            ("MIE-Lens", "FNumber", "2.8"),
            ("MIE-Lens", "FocalLength", "50"),
            ("MIE-Lens", "FocusDistance", "15(ft)"),
            ("MIE-Lens", "LensMake", "Lensmaker"),
            ("MIE-Orient", "Azimuth", "90(deg{mag})"),
            ("MIE-Orient", "Rotation", "-90"),
            ("MIE-Doc", "Author", "Ann"),
            ("MIE-Doc", "Comment", "plain"),
            ("MIE-Doc", "Comment-de_DE", "Grüße"),
            ("MIE-Doc", "Comment-ja_JP", "日本"),
            ("MIE-Doc", "Contributors", "Bob, Cy"),
            ("MIE-Doc", "CreateDate", "2020:01:02 03:04:05"),
            ("MIE-Doc", "Keywords", "one, two, three"),
            ("MIE-Doc", "DateTimeOriginal", "2019:01:01 00:00:00"),
            ("MIE-Doc", "PhoneNumber", "555"),
            ("MIE-Doc", "Title", "Wide"),
            ("MIE-Geo", "City", "Kingston"),
            ("MIE-GPS", "GPSAltitude", "1200(ft)"),
            ("MIE-GPS", "GPSDateTime", "2020:01:02 03:04:05Z"),
            ("MIE-GPS", "GPSDifferential", "Differential Corrected"),
            ("MIE-GPS", "GPSLatitude", "40 deg 30' 0.00\" S"),
            ("MIE-GPS", "GPSLongitude", "70 deg 15' 30.00\" E"),
            ("MIE-GPS", "GPSMeasureMode", "Unknown (4)"),
            ("MIE-GPS", "GPSSpeed", "55(mi/h)"),
            ("MIE-UTM", "UTMEasting", "500000"),
            ("MIE-UTM", "UTMZone", "-5"),
            ("MIE-Image", "BitDepth", "8"),
            ("MIE-Image", "BitDepth-en_US", "9"),
            ("MIE-Image", "CompressionRatio", "10"),
            ("MIE-Image", "ImageSize", "640x480"),
            ("MIE-Image", "Resolution", "118x118(/cm)"),
            (
                "MIE-Image",
                "FullSizeImage",
                "(Binary data 13 bytes, use -b option to extract)",
            ),
            ("MIE-Unknown", "Foo", "bar"),
            ("MIE-Preview", "PreviewImageSize", "160x120"),
            (
                "MIE-Preview",
                "PreviewImage",
                "(Binary data 11 bytes, use -b option to extract)",
            ),
            ("MIE-Thumbnail", "ThumbnailImageType", "JPEG"),
            (
                "MIE-Thumbnail",
                "ThumbnailImage",
                "(Binary data 13 bytes, use -b option to extract)",
            ),
            ("MIE-Video", "Codec", "avc1"),
            ("MIE-Video", "Duration", "1 days 3:46:40"),
            ("MIE-Unknown2", "Double", "0.1"),
            ("MIE-Unknown2", "Fixed", "-1.5"),
            ("MIE-Unknown2", "Fixed32", "1.5"),
            ("MIE-Unknown2", "Float", "0.100000001490116"),
            ("MIE-Unknown2", "Long", "-5"),
            (
                "MIE-Unknown2",
                "Longer",
                "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx[...]",
            ),
            ("MIE-Unknown2", "Nums", "1 2 3"),
            ("MIE-Unknown2", "Ratio", "undef"),
            ("MIE-Unknown2", "Short", ""),
        ],
        &[],
    );
    // the main group's MIME type is folded into the file's
    let mime = metadata
        .get(&TagSelector::qualified(Group::File, "MIMEType"))
        .unwrap();
    assert_eq!(mime.value(), &Value::from("image/jpeg-jpeg"));
    // numeric values, as the reference's -n gives them
    for (name, value) in [
        ("GPSLatitude", Value::Float(-40.5)),
        ("FlashExposureComp", Value::Float(-0.3333333333)),
        ("ISO", Value::Unsigned(400)),
        ("Brightness", Value::Signed(-1)),
        ("Duration", Value::Float(100000.0)),
    ] {
        let tag = metadata
            .get(&TagSelector::qualified(Group::Mie, name))
            .unwrap();
        assert_eq!(tag.value(), &value, "{name}");
    }
    assert_eq!(
        metadata
            .get(&TagSelector::qualified(Group::Mie, "Duration").in_location("MIE-Audio"))
            .unwrap()
            .value(),
        &Value::Float(95.0)
    );
    let keywords = metadata
        .get(&TagSelector::qualified(Group::Mie, "Keywords"))
        .unwrap();
    assert!(keywords.is_list());
    // the reference repairs a preview's first byte
    let preview = metadata
        .get(&TagSelector::qualified(Group::Mie, "PreviewImage"))
        .unwrap();
    assert!(
        preview
            .binary_value()
            .unwrap()
            .unwrap()
            .starts_with(b"\xff\xd8\xff\xdb")
    );
    // MIE wins the name lookups the composites use
    for (name, value) in [
        ("Aperture", "2.8"),
        ("ShutterSpeed", "1/250"),
        ("LightValue", "8.9"),
        ("GPSPosition", "40 deg 30' 0.00\" S, 70 deg 15' 30.00\" E"),
    ] {
        let tag = metadata
            .get(&TagSelector::qualified(Group::Composite, name))
            .unwrap();
        assert_eq!(tag.display_value(), value, "{name}");
    }
}

#[test]
fn numbers_stacked_documents_and_reads_their_blocks() {
    check(
        "mie-stacked.jpg",
        &[
            ("MIE-Doc", "Title", "first"),
            ("MIE-Doc2", "Title", "again"),
            ("IFD0", "Artist", "Ann"),
            ("IPTC2", "ApplicationRecordVersion", "4"),
            ("IPTC2", "Keywords", "mine"),
            ("XMP-dc", "Format", "image/jpeg"),
            ("MIE2-Doc", "Title", "second"),
            ("MIE2-Main", "TrailerSignature", ""),
        ],
        &[],
    );
}

#[test]
fn files_warnings_under_their_mie_group() {
    check(
        "mie-damaged.jpg",
        &[
            ("MIE-Doc", "Title", "x"),
            ("MIE-Doc", "Author", "late"),
            ("MIE-Video", "Codec", "c"),
        ],
        &[
            ("MIE-Doc", "MIE tag 'Author' out of sequence"),
            ("MIE-Doc", "Invalid MIE tag name"),
            ("MIE-Meta", "Error inflating Image"),
            ("MIE-Main", "Invalid sync byte"),
        ],
    );
}

fn mie(name: &str) -> TagSelector {
    TagSelector::qualified(Group::Mie, name)
}

fn write(name: &str, plan: &EditPlan) -> Result<(Vec<u8>, WriteReport), Error> {
    let mut options = WriteOptions::default();
    options.xmp_toolkit = Some("Image::ExifTool 13.64".into());
    let mut out = Vec::new();
    let report = rewrite(&mut Cursor::new(data(name)), &mut out, plan, &options)?;
    Ok((out, report))
}

/// `-MIE:Title=New -MIE:Keywords+=k -MIE:Contributors-=Bob -MIE:FlashMake=X
/// -MIE:GPSLongitude=-0.5 -MIE:Comment-fr_FR=Bonjour -MIE:ISO=0x10
/// -MIE:CreateDate+=1:00 -MIE:ExtenderMagnification= -MIE:FocusDistance=3(m)
/// -Copyright=C -IPTC:Keywords=kw`
fn combined() -> EditPlan {
    EditPlan::from([
        Edit::set(mie("Title"), "New"),
        Edit::add_items(mie("Keywords"), "k"),
        Edit::RemoveItems(mie("Contributors"), "Bob".into()),
        Edit::set(mie("FlashMake"), "X"),
        Edit::set(mie("GPSLongitude"), -0.5),
        Edit::set(mie("Comment-fr_FR"), "Bonjour"),
        Edit::set(mie("ISO"), "0x10"),
        Edit::add_items(mie("CreateDate"), "1:00"),
        Edit::remove(mie("ExtenderMagnification")),
        Edit::set(mie("FocusDistance"), "3(m)"),
        Edit::set(TagSelector::named("Copyright"), "C"),
        Edit::set(TagSelector::qualified(Group::Iptc, "Keywords"), "kw"),
    ])
}

fn outcomes(applied: &str) -> Vec<EditOutcome> {
    applied
        .chars()
        .map(|c| {
            if c == '1' {
                EditOutcome::Applied
            } else {
                EditOutcome::Absent
            }
        })
        .collect()
}

#[test]
fn writes_mie_tags_in_stacked_documents_like_the_reference() {
    // new tags in sorted order and new groups in both documents, units,
    // languages, hex and list items; the unqualified Copyright creates no
    // EXIF block in Meta because it creates the MIE tag
    let (out, report) = write("mie-stacked.jpg", &combined()).unwrap();
    assert_eq!(out, data("mie-stacked-edited.jpg"));
    assert_eq!(report.outcomes(), outcomes("110111100111"));
    // the XMP of the trailer is not at its standard place, so it is left alone
    assert_eq!(
        report.warnings(),
        ["Not editing non-standard XMP at JPEG-Trailer-MIE-XMP"]
    );
}

#[test]
fn leaves_xmp_in_a_trailer_alone() {
    let plan = EditPlan::from([Edit::set(
        TagSelector::qualified(Group::Xmp, "Format"),
        "image/png",
    )]);
    let (out, report) = write("mie-stacked.jpg", &plan).unwrap();
    // the file gets its own XMP, the trailer keeps the old value
    let count = |needle: &[u8]| out.windows(needle.len()).filter(|w| *w == needle).count();
    assert_eq!(count(b"<dc:format>image/png</dc:format>"), 1);
    assert_eq!(count(b"<dc:format>image/jpeg</dc:format>"), 1);
    assert_eq!(
        report.warnings(),
        ["Not editing non-standard XMP at JPEG-Trailer-MIE-XMP"]
    );
}

#[test]
fn writes_compressed_groups_like_the_reference() {
    // the compressed Doc group is inflated, edited and deflated again;
    // only the deflate bytes may differ from the reference
    let (out, report) = write("mie-groups.jpg", &combined()).unwrap();
    assert_eq!(report.outcomes(), outcomes("111111111111"));
    let rows = |bytes: &[u8]| -> Vec<(String, String, String)> {
        let metadata = read_bytes(bytes, &ReadOptions::default()).unwrap();
        metadata
            .tags()
            .iter()
            .filter(|tag| !matches!(tag.group(), Group::File | Group::Composite))
            .map(|tag| {
                (
                    tag.location().to_owned(),
                    tag.name().to_owned(),
                    tag.value().to_string(),
                )
            })
            .collect()
    };
    let expected = data("mie-groups-edited.jpg");
    assert_eq!(rows(&out), rows(&expected));
    assert!(out.len() <= expected.len());
    let found = rows(&out);
    for row in [
        ("MIE-Doc", "Comment-fr_FR", "Bonjour"),
        ("MIE-Doc", "Contributors", "Cy"),
        ("MIE-Doc", "CreateDate", "2020:01:02 04:04:05"),
        ("MIE-Lens", "FocusDistance", "3(m)"),
        ("MIE-Camera", "ISO", "16"),
    ] {
        let row = (row.0.to_owned(), row.1.to_owned(), row.2.to_owned());
        assert!(found.contains(&row), "{row:?}");
    }
    assert!(!found.iter().any(|row| row.1 == "ExtenderMagnification"));
}

#[test]
fn writes_mie_in_a_tiff_trailer_like_the_reference() {
    // -MIE:Title=New -ISO=100 -MIE:Keywords+=k
    let plan = EditPlan::from([
        Edit::set(mie("Title"), "New"),
        Edit::Set(TagSelector::named("ISO"), Value::Unsigned(100)),
        Edit::add_items(mie("Keywords"), "k"),
    ]);
    let (out, report) = write("mie-stacked.tif", &plan).unwrap();
    assert_eq!(out, data("mie-stacked-edited.tif"));
    assert_eq!(report.outcomes(), outcomes("111"));
}

#[test]
fn removes_the_trailer_and_rejects_values_mie_cannot_store() {
    let all = EditPlan::from([Edit::remove(mie("All"))]);
    let (out, report) = write("mie-stacked.jpg", &all).unwrap();
    // the image without its trailer
    assert_eq!(out, data("mie-stacked.jpg")[..29]);
    assert_eq!(report.outcomes(), outcomes("1"));

    // a file without MIE keeps its bytes
    let title = EditPlan::from([Edit::set(mie("Title"), "x")]);
    let (out, report) = write("tiff-irb.tif", &title).unwrap();
    assert_eq!(out, data("tiff-irb.tif"));
    assert_eq!(report.outcomes(), outcomes("0"));

    for (edit, reason) in [
        (
            Edit::Set(mie("ISO"), Value::Unsigned(99_999_999)),
            "Value above the format maximum",
        ),
        (
            Edit::set(mie("SensorSize"), "1"),
            "Not enough values specified",
        ),
        (
            Edit::set(mie("FocusDistance"), "3(yd)"),
            "units the tag does not allow",
        ),
        (Edit::set(mie("ISO"), "1(m)"), "Units not supported"),
        (
            Edit::set(mie("ExposureTime"), Value::Rational(Rational::new(-1, 2))),
            "Must be an unsigned rational",
        ),
        (
            Edit::set(mie("ExposureTime"), -1.0),
            "Must be a positive number",
        ),
    ] {
        match write("mie-stacked.jpg", &EditPlan::from([edit])) {
            Err(Error::InvalidValue { reason: found, .. }) => assert_eq!(found, reason),
            other => panic!("{reason}: {other:?}"),
        }
    }
    // a language on a number
    assert!(matches!(
        write(
            "mie-stacked.jpg",
            &EditPlan::from([Edit::set(mie("BitDepth-fr_FR"), "3")])
        ),
        Err(Error::UnsupportedTag(_))
    ));
}
