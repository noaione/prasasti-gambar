use prasasti_gambar::{Group, Metadata, ReadOptions, TagSelector, read_bytes};

fn display(metadata: &Metadata, group: Group, name: &str) -> String {
    metadata
        .get(&TagSelector::qualified(group, name))
        .unwrap_or_else(|| panic!("{name}"))
        .display_value()
}

#[test]
fn reads_every_record_of_an_fff_file() {
    let data = include_bytes!("../data/thermal.fff");
    let metadata = read_bytes(data, &ReadOptions::default()).unwrap();
    assert_eq!(display(&metadata, Group::File, "FileType"), "FLIR");
    assert_eq!(
        display(&metadata, Group::Flir, "CreatorSoftware"),
        "metagambar"
    );
    // little-endian raw samples get a TIFF header
    assert_eq!(
        display(&metadata, Group::Flir, "RawThermalImageType"),
        "TIFF"
    );
    let image = metadata
        .get(&TagSelector::qualified(Group::Flir, "RawThermalImage"))
        .unwrap();
    assert!(image.binary_value().unwrap().unwrap().starts_with(b"II*\0"));
    assert_eq!(display(&metadata, Group::Flir, "Meas2Type"), "Area");
    assert_eq!(display(&metadata, Group::Flir, "Meas1Label"), "Sp1");
    assert_eq!(
        display(&metadata, Group::Flir, "Value0"),
        "Caf\u{e9} \"hot\""
    );
    assert_eq!(display(&metadata, Group::Flir, "Reading1Value"), "27");
    assert_eq!(
        display(&metadata, Group::Flir, "Reading3Units"),
        "Unknown (0x0)"
    );
    assert_eq!(
        display(&metadata, Group::Flir, "DateTimeOriginal"),
        "2013:04:03 12:00:00.250+02:00"
    );
    assert_eq!(
        display(&metadata, Group::Composite, "GPSPosition"),
        "12 deg 30' 0.00\" S, 45 deg 15' 0.00\" W"
    );
    // a palette name under three characters is dropped
    assert!(
        metadata
            .get(&TagSelector::qualified(Group::Flir, "PaletteName"))
            .is_none()
    );
    let warnings: Vec<_> = metadata
        .diagnostics()
        .iter()
        .map(|item| item.message.as_str())
        .collect();
    assert_eq!(warnings, ["Unrecognized FLIR PaintImage data format"]);
}

#[test]
fn reads_the_first_frame_of_a_sequence() {
    let data = include_bytes!("../data/thermal.seq");
    let metadata = read_bytes(data, &ReadOptions::default()).unwrap();
    assert_eq!(display(&metadata, Group::File, "FileType"), "SEQ");
    assert_eq!(display(&metadata, Group::Flir, "SensorWidth"), "320");
    let widths = metadata
        .tags()
        .iter()
        .filter(|tag| tag.name() == "SensorWidth")
        .count();
    // AFF1 and AFF5 of the first frame only
    assert_eq!(widths, 2);
}

#[test]
fn joins_flir_app1_segments_in_a_jpeg() {
    let data = include_bytes!("../../../../sandbox/exiftool-13.70/t/images/FLIR.jpg");
    let metadata = read_bytes(data, &ReadOptions::default()).unwrap();
    let model = metadata
        .get(&TagSelector::qualified(Group::Flir, "CameraModel"))
        .unwrap();
    assert_eq!((model.family(), model.location()), ("APP1", "FLIR"));
    assert_eq!(
        display(&metadata, Group::Composite, "PeakSpectralSensitivity"),
        "10.5 um"
    );
}
