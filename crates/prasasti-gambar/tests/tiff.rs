use metagambar::{ReadOptions, TagSelector, Value, read_bytes};

#[test]
fn reads_bigtiff_directories() {
    // header, offset size 8, root IFD at 16 with ImageWidth = 8 and
    // ImageHeight = 4 as LONG8
    let mut data = b"II\x2b\0\x08\0\0\0".to_vec();
    data.extend(16u64.to_le_bytes());
    data.extend(2u64.to_le_bytes());
    data.extend([0x00, 0x01, 3, 0]);
    data.extend(1u64.to_le_bytes());
    data.extend(8u64.to_le_bytes());
    data.extend([0x01, 0x01, 16, 0]);
    data.extend(1u64.to_le_bytes());
    data.extend(4u64.to_le_bytes());
    data.extend(0u64.to_le_bytes());
    let info = read_bytes(&data, &ReadOptions::default()).unwrap();
    let get = |name: &str| info.get(&TagSelector::named(name)).unwrap().value().clone();
    assert_eq!(get("FileType"), Value::from("BTF"));
    assert_eq!(get("ImageWidth"), Value::Unsigned(8));
    assert_eq!(get("ImageHeight"), Value::Unsigned(4));
    assert_eq!(get("ImageSize"), Value::from("8 4"));
    assert!(info.get(&TagSelector::named("ExifByteOrder")).is_none());
}
