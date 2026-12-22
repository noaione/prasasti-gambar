use prasasti_gambar::{Group, TagSelector, read_bytes};

#[test]
fn fits_joins_continued_strings_and_retains_repeated_cards() {
    let mut data = Vec::new();
    for card in [
        "SIMPLE  =                    T",
        "OBJECT  = 'Barnard''s &'",
        "CONTINUE  'Star' / continuation",
        "COMMENT   one",
        "COMMENT   two",
        "EXPOSURE=          1.25D+03 / seconds",
        "END",
    ] {
        data.extend(format!("{card:80}").bytes());
    }
    data.extend(b"pixel data");
    let metadata = read_bytes(&data, &Default::default()).unwrap();
    assert!(metadata.diagnostics().is_empty());
    let tags: Vec<_> = metadata
        .tags()
        .iter()
        .filter(|tag| tag.group() == Group::Fits)
        .map(|tag| (tag.name(), tag.display_value()))
        .collect();
    assert_eq!(
        tags,
        [
            ("Object", "Barnard's Star".into()),
            ("Comment", "one".into()),
            ("Comment", "two".into()),
            ("Exposure", "1.25e+03".into()),
        ]
    );
}

#[test]
fn pfm_reads_monochrome_and_positive_scale() {
    let metadata = read_bytes(b"Pf\n16 32\n+0.5\n", &Default::default()).unwrap();
    for (name, display) in [
        ("ColorSpace", "Monochrome"),
        ("ByteOrder", "Big-endian"),
        ("ImageSize", "16x32"),
    ] {
        assert_eq!(
            metadata
                .get(&TagSelector::named(name))
                .unwrap()
                .display_value(),
            display
        );
    }
}
