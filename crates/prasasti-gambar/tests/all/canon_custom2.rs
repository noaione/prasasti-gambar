//! Canon's later custom functions, maker note tag 0x0099.

use prasasti_gambar::{Metadata, ReadOptions, TagSelector, read_bytes};

/// A little-endian TIFF from a Canon camera whose maker note holds `functions`,
/// each an ID and its values.
fn tiff(functions: &[(u32, &[i32])]) -> Vec<u8> {
    let records: Vec<u8> = functions
        .iter()
        .flat_map(|(id, values)| {
            let head = [*id as i32, values.len() as i32];
            head.into_iter()
                .chain(values.iter().copied())
                .flat_map(i32::to_le_bytes)
        })
        .collect();
    let size = 8 + 12 + records.len();
    let mut block = (size as u16).to_le_bytes().to_vec();
    block.extend([0, 0, 1, 0, 0, 0]);
    for word in [1, records.len() as u32 + 8, functions.len() as u32] {
        block.extend(word.to_le_bytes());
    }
    block.extend(records);

    let entry = |tag: u16, kind: u16, count: u32, value: u32| {
        let mut out = tag.to_le_bytes().to_vec();
        out.extend(kind.to_le_bytes());
        out.extend(count.to_le_bytes());
        out.extend(value.to_le_bytes());
        out
    };
    // IFD0 at 8, Make at 38, ExifIFD at 44, the note at 62 and its block at 80
    let mut out = b"II*\0\x08\0\0\0\x02\0".to_vec();
    out.extend(entry(0x010f, 2, 6, 38));
    out.extend(entry(0x8769, 4, 1, 44));
    out.extend([0; 4]);
    out.extend(b"Canon\0");
    out.extend([1, 0]);
    out.extend(entry(0x927c, 7, 18 + block.len() as u32, 62));
    out.extend([0; 4]);
    out.extend([1, 0]);
    out.extend(entry(0x0099, 7, block.len() as u32, 80));
    out.extend([0; 4]);
    out.extend(block);
    out
}

fn shown(found: &Metadata, name: &str) -> String {
    found
        .get(&TagSelector::named(name))
        .unwrap()
        .display_value()
}

#[test]
fn reads_functions_with_one_value_and_several() {
    let data = tiff(&[(0x101, &[1]), (0x10c, &[1, -3840, 9984])]);
    let found = read_bytes(&data, &ReadOptions::default()).unwrap();
    assert_eq!(shown(&found, "ExposureLevelIncrements"), "1/2 Stop");
    assert!(
        shown(&found, "ShutterSpeedRange").starts_with("Enable; Hi "),
        "{}",
        shown(&found, "ShutterSpeedRange")
    );
}
