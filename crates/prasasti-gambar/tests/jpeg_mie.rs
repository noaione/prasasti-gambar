//! MIE trailers on JPEG files, pinned to ExifTool 13.64's `-a -G1 -s`
//! listing of each file. The fixtures come from `tools/mk_mie_fixtures.py`.

use metagambar::{Group, ReadOptions, Tag, TagSelector, Value, read_bytes};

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
) -> metagambar::Metadata {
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
        ("Duration", Value::Float(95.0)),
    ] {
        let tag = metadata
            .get(&TagSelector::qualified(Group::Mie, name))
            .unwrap();
        assert_eq!(tag.value(), &value, "{name}");
    }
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
