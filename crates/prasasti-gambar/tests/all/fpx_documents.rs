//! Compound documents beyond FlashPix images, pinned to ExifTool 13.64's
//! `-a -G1:3` listing of each file. The fixtures come from
//! `tools/mk_compound_fixtures.py`.

use prasasti_gambar::{Group, ReadOptions, Tag, TagSelector, Value, read_path};

/// Group, document, name and printed value.
type Row = (String, String, String, String);

fn label(tag: &Tag) -> String {
    match tag.document_path() {
        [] => "Main".into(),
        path => format!(
            "Doc{}",
            path.iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("-")
        ),
    }
}

fn shown(tag: &Tag) -> String {
    match tag.value() {
        Value::Bytes(bytes) => format!(
            "(Binary data {} bytes, use -b option to extract)",
            bytes.len()
        ),
        _ => tag.display_value(),
    }
}

/// Reads a fixture and checks its file type, tags and warnings.
fn check(name: &str, file_type: &str, expected: &[(&str, &str, &str, &str)], warnings: &[&str]) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(name);
    let metadata = read_path(&path, &ReadOptions::default()).unwrap();
    let kind = metadata
        .get(&TagSelector::qualified(Group::File, "FileType"))
        .unwrap();
    assert_eq!(kind.value(), &Value::from(file_type));
    let mut tags: Vec<_> = metadata
        .tags()
        .iter()
        .filter(|tag| !matches!(tag.name(), "FileType" | "FileTypeExtension" | "MIMEType"))
        .filter(|tag| tag.group() != Group::Composite)
        .map(|tag| {
            (
                tag.location().to_owned(),
                label(tag),
                tag.name().to_owned(),
                shown(tag),
            )
        })
        .collect();
    // the listing groups by document, then by family 1 group, each in the
    // order first found; the reader keeps file order
    let first = |found: &[Row], same: &dyn Fn(&Row) -> bool| found.iter().position(same).unwrap();
    let mut keys: Vec<_> = tags
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let document = first(&tags, &|other| other.1 == item.1);
            let group = first(&tags, &|other| other.1 == item.1 && other.0 == item.0);
            (document, group, index)
        })
        .collect();
    keys.sort();
    tags = keys.iter().map(|key| tags[key.2].clone()).collect();
    let expected: Vec<_> = expected
        .iter()
        .map(|(g, d, n, v)| {
            (
                (*g).to_owned(),
                (*d).to_owned(),
                (*n).to_owned(),
                (*v).to_owned(),
            )
        })
        .collect();
    assert_eq!(tags, expected);
    let messages: Vec<_> = metadata
        .diagnostics()
        .iter()
        .map(|item| item.message.as_str())
        .collect();
    assert_eq!(messages, warnings);
}

#[test]
fn reads_a_word_document_and_its_embedded_documents() {
    check(
        "word-embedded.doc",
        "DOC",
        &[
            ("FlashPix", "Main", "CompObjUserTypeLen", "24"),
            (
                "FlashPix",
                "Main",
                "CompObjUserType",
                "Microsoft Word-Dokument",
            ),
            ("FlashPix", "Main", "Identification", "Word 8.0"),
            ("FlashPix", "Main", "LanguageCode", "English (US)"),
            ("FlashPix", "Main", "DocFlags", "Has picture, 1Table"),
            ("FlashPix", "Main", "System", "Windows"),
            ("FlashPix", "Main", "Word97", "No"),
            (
                "FlashPix",
                "Main",
                "CodePage",
                "Windows Latin 1 (Western European)",
            ),
            ("FlashPix", "Main", "Title", "Main"),
            ("MS-DOC", "Main", "ModifyDate", "2023:11:14 22:13:20"),
            ("MS-DOC", "Main", "CreateDate", "2021:03:04 05:06:00"),
            ("MS-DOC", "Main", "ModifyDate", "2022:07:08 09:10:00"),
            ("MS-DOC", "Main", "LastPrinted", "0000:00:00 00:00:00"),
            ("MS-DOC", "Main", "RevisionNumber", "12"),
            ("MS-DOC", "Main", "TotalEditTime", "3.1 hours"),
            ("MS-DOC", "Main", "Words", "345"),
            ("MS-DOC", "Main", "Characters", "2000"),
            ("MS-DOC", "Main", "Pages", "3"),
            ("MS-DOC", "Main", "Paragraphs", "17"),
            ("MS-DOC", "Main", "Lines", "40"),
            ("MS-DOC", "Main", "CommentBy", "Ann"),
            ("MS-DOC", "Main", "CommentBy", "Bob"),
            ("MS-DOC", "Main", "LastSavedBy", "Ann (C:\\a.doc)"),
            ("MS-DOC", "Main", "LastSavedBy", "Bob (D:\\b.doc)"),
            ("FlashPix", "Doc2", "CompObjUserTypeLen", "32"),
            (
                "FlashPix",
                "Doc2",
                "CompObjUserType",
                "Microsoft Word 97-2003 Document",
            ),
            ("FlashPix", "Doc2", "Identification", "Word 8.0"),
            ("FlashPix", "Doc2", "LanguageCode", "English (US)"),
            ("FlashPix", "Doc2", "DocFlags", "Has picture"),
            ("FlashPix", "Doc2", "System", "Windows"),
            ("FlashPix", "Doc2", "Word97", "No"),
            (
                "FlashPix",
                "Doc2",
                "CodePage",
                "Windows Latin 1 (Western European)",
            ),
            ("FlashPix", "Doc2", "Title", "First"),
            ("MS-DOC", "Doc2", "ModifyDate", "2020:09:13 12:26:40"),
            ("MS-DOC", "Doc2", "CreateDate", "2021:03:04 05:06:00"),
            ("MS-DOC", "Doc2", "ModifyDate", "2022:07:08 09:10:00"),
            ("MS-DOC", "Doc2", "LastPrinted", "0000:00:00 00:00:00"),
            ("MS-DOC", "Doc2", "RevisionNumber", "12"),
            ("MS-DOC", "Doc2", "TotalEditTime", "3.1 hours"),
            ("MS-DOC", "Doc2", "Words", "345"),
            ("MS-DOC", "Doc2", "Characters", "2000"),
            ("MS-DOC", "Doc2", "Pages", "3"),
            ("MS-DOC", "Doc2", "Paragraphs", "17"),
            ("MS-DOC", "Doc2", "Lines", "40"),
            ("MS-DOC", "Doc2", "CommentBy", "Ann"),
            ("MS-DOC", "Doc2", "CommentBy", "Bob"),
            ("MS-DOC", "Doc2", "LastSavedBy", "Ann (C:\\a.doc)"),
            ("MS-DOC", "Doc2", "LastSavedBy", "Bob (D:\\b.doc)"),
            (
                "FlashPix",
                "Doc1",
                "CodePage",
                "Windows Latin 1 (Western European)",
            ),
            ("FlashPix", "Doc1", "Title", "Second"),
            (
                "FlashPix",
                "Doc1-1",
                "CodePage",
                "Windows Latin 1 (Western European)",
            ),
            ("FlashPix", "Doc1-1", "Title", "Nested"),
        ],
        &[],
    );
}

#[test]
fn reads_an_fla_contents_stream_with_utf16_xmp() {
    check(
        "flash.fla",
        "FLA",
        &[("XMP-dc", "Main", "Format", "application/vnd.adobe.fla")],
        &[],
    );
}

#[test]
fn reads_an_fla_named_only_by_its_xmp_format() {
    check(
        "flash-xmp.fpx",
        "FLA",
        &[("XMP-dc", "Main", "Format", "application/vnd.adobe.fla")],
        &[],
    );
}

#[test]
fn reads_a_scene7_vignette_with_embedded_images() {
    check(
        "vignette.vnt",
        "VNT",
        &[
            ("File", "Main", "ImageWidth", "640"),
            ("File", "Main", "ImageHeight", "480"),
            (
                "ICC_Profile",
                "Main",
                "ICC_Profile",
                "(Binary data 32 bytes, use -b option to extract)",
            ),
            (
                "FlashPix",
                "Doc1",
                "EmbeddedImage",
                "(Binary data 14 bytes, use -b option to extract)",
            ),
            ("FlashPix", "Doc1", "EmbeddedImageRectangle", "10 20 30 40"),
            (
                "FlashPix",
                "Doc2",
                "EmbeddedImage",
                "(Binary data 15 bytes, use -b option to extract)",
            ),
            ("FlashPix", "Doc2", "EmbeddedImageRectangle", "1 2 3 4"),
            ("FlashPix", "Doc2", "EmbeddedImageClass", "Mask"),
        ],
        &["Image positions exist without corresponding images"],
    );
}

#[test]
fn reads_a_revit_file_named_by_its_basic_file_info() {
    check(
        "revit.rvt",
        "RVT",
        &[(
            "FlashPix",
            "Main",
            "BasicFileInfo",
            "(Binary data 51 bytes, use -b option to extract)",
        )],
        &[],
    );
}
