use prasasti_gambar::{Group, TagSelector, read_bytes};

#[test]
fn reads_on1_metadata_and_preserves_opaque_settings() {
    let onp = read_bytes(
        include_bytes!("../data/adjustments.onp"),
        &Default::default(),
    )
    .unwrap();
    let name = TagSelector::qualified(Group::Json, "ON1_SettingsMetadataName");
    assert_eq!(onp.get(&name).unwrap().display_value(), "Synthetic");
    let data = TagSelector::qualified(Group::Json, "ON1_SettingsData");
    assert!(
        onp.get(&data)
            .unwrap()
            .binary_value()
            .unwrap()
            .unwrap()
            .starts_with(b"bplist00")
    );
}
