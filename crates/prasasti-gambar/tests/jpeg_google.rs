//! Google container directories that index JPEG trailer payloads, pinned to
//! ExifTool 13.64's `-v2` listing of each file. The fixtures come from
//! `tools/mk_google_fixtures.py`.
//!
//! The reference stores every extracted payload by reference to a buffer it
//! keeps reading into, so its `-b` output repeats the last bytes it read. We
//! return the payload its verbose dump locates.

use std::io::Cursor;

use prasasti_gambar::{
    Edit, EditPlan, Group, ReadOptions, TagSelector, Value, WriteOptions, read_bytes, rewrite,
};

fn data(name: &str) -> Vec<u8> {
    std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data")
            .join(name),
    )
    .unwrap()
}

/// Reads a fixture and checks its Google payloads and warnings.
fn check(name: &str, payloads: &[(&str, &[u8])], warnings: &[&str]) {
    let metadata = read_bytes(&data(name), &ReadOptions::default()).unwrap();
    let found: Vec<_> = metadata
        .tags()
        .iter()
        .filter(|tag| tag.location() == "Google")
        .map(|tag| {
            let Value::Bytes(bytes) = tag.value() else {
                panic!("{} is not binary", tag.name());
            };
            (tag.name().to_owned(), bytes.to_vec())
        })
        .collect();
    let expected: Vec<_> = payloads
        .iter()
        .map(|(name, bytes)| ((*name).to_owned(), bytes.to_vec()))
        .collect();
    assert_eq!(found, expected);
    let messages: Vec<_> = metadata
        .diagnostics()
        .iter()
        .map(|item| item.message.as_str())
        .collect();
    assert_eq!(messages, warnings);
}

const MP4: &[u8] = b"\0\0\0\x18ftypisom\0\0\0\0\0\0\0\0\0\0\0\0MOOVDATA";

#[test]
fn names_items_and_indexes_padding_like_the_reference() {
    // padding is indexed without the primary item, so the gain map's three
    // bytes of padding are skipped as zero and the depth map is not found
    check(
        "google-names.jpg",
        &[("GainMapImage", b"\xff\xd8\xff\xe0gain-map-data\xff\xd9")],
        &["[minor] Error reading Depth image/jpeg from trailer"],
    );
}

#[test]
fn aligns_lengths_with_the_end_of_the_directory() {
    check(
        "google-shifted.jpg",
        &[("DepthMapImage", b"\xff\xd8\xff\xe0first-image\xff\xd9")],
        &[],
    );
}

#[test]
fn skips_unknown_data_only_before_the_first_payload() {
    check(
        "google-skipped.jpg",
        &[("GainMapImage", b"\xff\xd8\xff\xe0after-junk\xff\xd9")],
        &["[minor] Error reading Depth image/jpeg from trailer"],
    );
}

#[test]
fn reads_the_depth_device_container() {
    check(
        "google-device.jpg",
        &[
            (
                "ConfidenceMapImage",
                b"\xff\xd8\xff\xe0device-depth\xff\xd9",
            ),
            ("ClipVideo", MP4),
        ],
        &[],
    );
}

#[test]
fn warns_about_other_types_and_names_new_items() {
    check(
        "google-mixed.jpg",
        &[
            ("GainMapImage", b"\xff\xd8\xff\xe0gain\xff\xd9"),
            ("MotionPhotoVideo", MP4),
            ("Tag1-oddnameImage", b"\xff\xd8\xff\xe0odd-one\xff\xd9"),
        ],
        &[
            "Google trailer x-sticker image/png not handled",
            "[minor] Error reading Depth image/jpeg from trailer",
        ],
    );
}

#[test]
fn edits_and_removes_google_trailers_like_the_reference() {
    let mut options = WriteOptions::default();
    options.xmp_toolkit = Some("Image::ExifTool 13.64".into());
    for (plan, expected) in [
        (
            EditPlan::from([Edit::set(TagSelector::named("Title"), "Changed")]),
            "google-mixed-title.jpg",
        ),
        (
            EditPlan::from([Edit::remove(TagSelector::qualified(Group::Trailer, "all"))]),
            "google-mixed-stripped.jpg",
        ),
    ] {
        let mut out = Vec::new();
        rewrite(
            &mut Cursor::new(data("google-mixed.jpg")),
            &mut out,
            &plan,
            &options,
        )
        .unwrap();
        assert!(out == data(expected), "{expected}");
    }
}
