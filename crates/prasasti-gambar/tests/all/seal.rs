use std::io::Cursor;

use prasasti_gambar::{
    Edit, EditOutcome, EditPlan, Group, Metadata, TagSelector, WriteOptions, WriteReport,
    read_bytes, rewrite,
};

const SEAL: &[u8] = br#"<seal seal="1" ka="rsa" uid="0007" s="mock" info="Image &amp; text"/>"#;

fn check(data: &[u8]) -> Metadata {
    let image = read_bytes(data, &Default::default()).unwrap();
    let tags: Vec<_> = image
        .tags()
        .iter()
        .filter(|tag| tag.location() == "SEAL")
        .map(|tag| (tag.family(), tag.name(), tag.display_value()))
        .collect();
    assert_eq!(
        tags,
        [
            ("XML", "SEALVersion", "1".into()),
            ("XML", "KeyAlgorithm", "rsa".into()),
            ("XML", "UniqueIdentifier", "0007".into()),
            ("XML", "Signature", "mock".into()),
            ("XML", "SEALComment", "Image & text".into()),
        ]
    );
    image
}

#[test]
fn reads_seal_from_image_carriers() {
    let jpeg = include_bytes!("../data/adobe-no-jfif.jpg");
    for marker in [0xe8, 0xe9] {
        let mut data = jpeg[..2].to_vec();
        data.extend([0xff, marker]);
        data.extend(((SEAL.len() + 7) as u16).to_be_bytes());
        data.extend(b"SEAL\0");
        data.extend(SEAL);
        data.extend(&jpeg[2..]);
        check(&data);
    }

    let png = include_bytes!("../data/animated.png");
    let mut chunk = b"seAl".to_vec();
    chunk.extend(SEAL);
    let end = png.len() - 12;
    let mut data = png[..end].to_vec();
    data.extend((SEAL.len() as u32).to_be_bytes());
    data.extend(&chunk);
    data.extend(crc32fast::hash(&chunk).to_be_bytes());
    data.extend(&png[end..]);
    check(&data);

    let webp = include_bytes!("../data/simple.webp");
    let mut data = webp.to_vec();
    data.extend(b"SEAL");
    data.extend((SEAL.len() as u32).to_le_bytes());
    data.extend(SEAL);
    if !data.len().is_multiple_of(2) {
        data.push(0);
    }
    let size = (data.len() - 8) as u32;
    data[4..8].copy_from_slice(&size.to_le_bytes());
    check(&data);

    let mut data = include_bytes!("../data/classic.avif").to_vec();
    data.extend(((SEAL.len() + 8) as u32).to_be_bytes());
    data.extend(b"SEAL");
    data.extend(SEAL);
    check(&data);

    // One little-endian TIFF IFD0 ASCII entry, at offset 26.
    let mut data = b"II*\0\x08\0\0\0\x01\0\xa1\xce\x02\0".to_vec();
    data.extend(((SEAL.len() + 1) as u32).to_le_bytes());
    data.extend(b"\x1a\0\0\0\0\0\0\0");
    data.extend(SEAL);
    data.push(0);
    check(&data);

    let mut data = b"P6\n# ".to_vec();
    data.extend(SEAL);
    data.extend(b"\n1 1\n255\n\0\0\0");
    let ppm = check(&data);
    assert!(ppm.tags().iter().all(|tag| tag.name() != "Comment"));
}

#[test]
fn reads_seal_from_xmp_and_pdf() {
    let escaped = std::str::from_utf8(SEAL)
        .unwrap()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let packet = format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:seal="http://ns.seal/2024/1.0/"><seal:seal>{escaped}</seal:seal></rdf:Description></rdf:RDF></x:xmpmeta>"#
    );
    let xmp = check(packet.as_bytes());
    let tag = xmp
        .tags()
        .iter()
        .find(|tag| tag.location() == "XMP-seal")
        .unwrap();
    assert_eq!(tag.binary_value().unwrap().unwrap(), SEAL);

    let pdf = include_bytes!("../data/pdf-objstm.pdf");
    let end = pdf
        .windows(5)
        .rposition(|window| window == b"%%EOF")
        .unwrap();
    let mut data = pdf[..end].to_vec();
    data.extend(b"% ");
    data.extend(SEAL);
    data.push(b'\n');
    data.extend(&pdf[end..]);
    check(&data);
}

fn sample(name: &str) -> Vec<u8> {
    let data = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data");
    std::fs::read(format!("{data}/{name}")).unwrap()
}

fn carriers() -> Vec<(&'static str, Vec<u8>)> {
    let jpeg = sample("adobe-no-jfif.jpg");
    let mut segment = b"SEAL\0".to_vec();
    segment.extend(SEAL);
    let mut app8 = jpeg[..2].to_vec();
    app8.extend([0xff, 0xe8]);
    app8.extend((segment.len() as u16 + 2).to_be_bytes());
    app8.extend(&segment);
    app8.extend(&jpeg[2..]);

    let png = sample("animated.png");
    let mut chunk = b"seAl".to_vec();
    chunk.extend(SEAL);
    let end = png.len() - 12;
    let mut sealed = png[..end].to_vec();
    sealed.extend((SEAL.len() as u32).to_be_bytes());
    sealed.extend(&chunk);
    sealed.extend(crc32fast::hash(&chunk).to_be_bytes());
    sealed.extend(&png[end..]);

    let mut webp = sample("simple.webp");
    webp.extend(b"SEAL");
    webp.extend((SEAL.len() as u32).to_le_bytes());
    webp.extend(SEAL);
    webp.resize(webp.len().next_multiple_of(2), 0);
    let size = webp.len() as u32 - 8;
    webp[4..8].copy_from_slice(&size.to_le_bytes());

    // IFD0 with a one-pixel image and the SEAL entry, the data after it
    let data_at = 8 + 2 + 12 * 5 + 4;
    let mut tiff = b"II*\0\x08\0\0\0\x05\0".to_vec();
    for (tag, kind, count, value) in [
        (0x0100u16, 3u16, 1u32, 1u32),
        (0x0101, 3, 1, 1),
        (0x0111, 4, 1, data_at),
        (0x0117, 4, 1, 1),
        (0xcea1, 2, SEAL.len() as u32 + 1, data_at + 2),
    ] {
        tiff.extend(tag.to_le_bytes());
        tiff.extend(kind.to_le_bytes());
        tiff.extend(count.to_le_bytes());
        tiff.extend(value.to_le_bytes());
    }
    tiff.extend([0, 0, 0, 0, 0x7f, 0]);
    tiff.extend(SEAL);
    tiff.push(0);

    vec![
        ("jpeg", app8),
        ("png", sealed),
        ("webp", webp),
        ("tiff", tiff),
    ]
}

fn write(data: &[u8], edits: Vec<Edit>) -> (Vec<u8>, WriteReport) {
    let mut output = Vec::new();
    let report = rewrite(
        &mut Cursor::new(data),
        &mut output,
        &edits.into_iter().collect::<EditPlan>(),
        &WriteOptions::default(),
    )
    .unwrap();
    (output, report)
}

fn has_seal(data: &[u8]) -> bool {
    data.windows(5).any(|window| window == b"<seal") || data.windows(8).any(|w| w == b"&lt;seal")
}

#[test]
fn clears_seals() {
    let group = || Edit::remove(TagSelector::qualified(Group::Seal, "All"));
    for (name, data) in carriers() {
        for edit in [Edit::ClearAll, group()] {
            let (output, report) = write(&data, vec![edit.clone()]);
            assert!(!has_seal(&output), "{name} {edit:?}");
            assert_eq!(report.outcomes(), [EditOutcome::Applied], "{name} {edit:?}");
        }
    }
}

#[test]
fn seal_group_reaches_xmp() {
    let group = || Edit::remove(TagSelector::qualified(Group::Seal, "All"));
    let packet = br#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:seal="http://ns.seal/2024/1.0/" xmlns:dc="http://purl.org/dc/elements/1.1/" dc:format="x"><seal:seal>&lt;seal seal="1"/&gt;</seal:seal></rdf:Description></rdf:RDF></x:xmpmeta>"#;
    let (output, report) = write(packet, vec![group()]);
    assert!(!has_seal(&output));
    assert_eq!(report.outcomes(), [EditOutcome::Applied]);
    // nothing to delete, and nothing added
    let jpeg = sample("adobe-no-jfif.jpg");
    let (output, report) = write(&jpeg, vec![group()]);
    assert_eq!(output, jpeg);
    assert_eq!(report.outcomes(), [EditOutcome::Absent]);
}
