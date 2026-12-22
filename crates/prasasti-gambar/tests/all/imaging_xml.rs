use prasasti_gambar::{Group, TagSelector, read_bytes};

#[test]
fn reads_leica_timestamps_and_nikon_adjustments() {
    let lif = read_bytes(
        include_bytes!("../data/microscopy.lif"),
        &Default::default(),
    )
    .unwrap();
    let timestamp = lif
        .get(&TagSelector::qualified(Group::Xml, "TimeStampList"))
        .unwrap();
    assert!(timestamp.is_list());
    assert_eq!(timestamp.display_value(), "2020:10:21 22:09:32");
    let nka = read_bytes(
        include_bytes!("../data/adjustments.nka"),
        &Default::default(),
    )
    .unwrap();
    assert_eq!(
        nka.get(&TagSelector::qualified(Group::Xml, "AdjustmentsExposure"))
            .unwrap()
            .display_value(),
        "0.5"
    );
}
