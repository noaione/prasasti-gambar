use metagambar::{Group, TagSelector, read_bytes};

#[test]
fn reads_binary_aae_and_on1_settings() {
    // The binary AAE wraps the same adjustment data as the upstream XML
    // PLIST.aae. The ONP is a synthetic JSON preset with a binary plist.
    let aae = read_bytes(include_bytes!("data/binary.aae"), &Default::default()).unwrap();
    let duration = TagSelector::qualified(Group::Plist, "SlowMotionRegionsDurationValue");
    assert_eq!(
        aae.get(&duration).unwrap().value().as_u64(),
        Some(29_382_500_000)
    );
    let onp = read_bytes(include_bytes!("data/adjustments.onp"), &Default::default()).unwrap();
    let name = TagSelector::qualified(Group::Json, "ON1_SettingsMetadataName");
    assert_eq!(onp.get(&name).unwrap().display_value(), "Synthetic");
    let exposure = TagSelector::qualified(Group::Plist, "SettingsToneExposure");
    assert_eq!(onp.get(&exposure).unwrap().value().as_f64(), Some(0.5));
}
