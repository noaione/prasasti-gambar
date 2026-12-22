use prasasti_gambar::{Error, Group, ReadOptions, TagSelector, read_bytes};

#[test]
fn reads_embedded_png_and_enforces_the_metadata_budget() {
    let data = include_bytes!("../../../../sandbox/exiftool-13.70/t/images/ITC.itc");
    let metadata = read_bytes(data, &ReadOptions::default()).unwrap();
    let artwork = metadata
        .get(&TagSelector::qualified(Group::Itc, "ImageData"))
        .unwrap();
    assert_eq!(
        artwork.binary_value().unwrap().unwrap(),
        &data[data.len() - 180..]
    );
    let mut options = ReadOptions::default();
    options.max_metadata_bytes = 300;
    assert!(matches!(
        read_bytes(data, &options),
        Err(Error::LimitExceeded("metadata bytes"))
    ));
}
