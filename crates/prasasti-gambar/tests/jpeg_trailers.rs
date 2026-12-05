use std::io::Cursor;

use md5::{Digest, Md5};
use metagambar::{Edit, EditOutcome, EditPlan, Group, TagSelector, Value, read_bytes, rewrite};

const JPEG: &[u8] = include_bytes!("data/trailer-soft-jpeg.jpg");
const TIFF: &[u8] = include_bytes!("data/trailer-soft-tiff.tif");
const BOUNDARY: &[u8] = include_bytes!("data/trailer-boundary.jpg");
const AFCP_WARNING: &str = "[minor] Adjusted AFCP offsets by -106";

fn tag(group: Group, name: &str) -> TagSelector {
    TagSelector::qualified(group, name)
}

#[test]
fn reads_shifted_afcp_and_stops_at_the_reference_boundaries() {
    let jpeg = read_bytes(JPEG, &Default::default()).unwrap();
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

    let tiff = read_bytes(TIFF, &Default::default()).unwrap();
    assert!(tiff.diagnostics().is_empty());
    assert!(tiff.get(&tagged).is_none());
    assert!(tiff.get(&tag(Group::Vivo, "JSONInfo")).is_none());

    let boundary = read_bytes(BOUNDARY, &Default::default()).unwrap();
    assert_eq!(boundary.select(&tagged).count(), 1);
}

#[test]
fn edits_and_removes_trailers_like_exiftool() {
    use Group::{Afcp, FotoStation, Ifd0, PhotoMechanic, Vivo};

    let delete = |group| Edit::remove(tag(group, "All"));
    // Digests of complete files rewritten by ExifTool 13.64.
    for (source, edit, digest, warnings) in [
        (
            JPEG,
            Edit::set(tag(PhotoMechanic, "Tagged"), "No"),
            "2fc4979811aae4017a6ee7ca2081e6ea",
            &[AFCP_WARNING][..],
        ),
        (
            JPEG,
            Edit::set(tag(FotoStation, "Rotation"), "270"),
            "3bcc65359e82389d1c5888ba8691950f",
            &[AFCP_WARNING],
        ),
        (
            JPEG,
            Edit::set(TagSelector::named("CropLeft"), "32"),
            "405b166100840ea9b6c03568a6df674b",
            &[AFCP_WARNING],
        ),
        (JPEG, delete(Afcp), "c79212cd1bc3885aae26aabb55812631", &[]),
        (
            JPEG,
            delete(FotoStation),
            "9272db6b092d6077bad02e9d6816598a",
            &[AFCP_WARNING],
        ),
        (
            JPEG,
            delete(PhotoMechanic),
            "b1d2611c3c56f9545eb263ead4f3ddad",
            &[AFCP_WARNING],
        ),
        (
            JPEG,
            delete(Vivo),
            "67cde618c067ef91b10af889327f0c24",
            &[AFCP_WARNING],
        ),
        (
            TIFF,
            Edit::set(tag(PhotoMechanic, "Tagged"), "No"),
            "f8aeef2355a959930f1dca29db864d2a",
            &[],
        ),
        (
            TIFF,
            Edit::set(tag(Ifd0, "Artist"), "New"),
            "e7dc92735c135394fe3475c861fc499a",
            &[],
        ),
        (
            BOUNDARY,
            delete(PhotoMechanic),
            "a29add6f9e9a09bf321dd688ce0edec3",
            &[],
        ),
    ] {
        let mut output = Vec::new();
        let mut options = metagambar::WriteOptions::default();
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
