//! The XML property list of Hasselblad files, IFD0 tag 0xc519.

use prasasti_gambar::{ReadOptions, TagSelector, Value, read_bytes};

/// A TIFF whose HasselbladXML says it is `extra` bytes longer than it is.
fn fff(extra: u32) -> Vec<u8> {
    let xml = b"\0\0\x9a\x9d<plist><dict><key>Version</key><integer>31</integer></dict></plist>";
    let mut out = b"II*\0\x08\0\0\0\x01\0\x19\xc5\x07\0".to_vec();
    out.extend((xml.len() as u32 + extra).to_le_bytes());
    out.extend(26u32.to_le_bytes());
    out.extend([0; 4]);
    out.extend(xml);
    out
}

#[test]
fn reads_the_list_whole_or_cut_short() {
    for (extra, warned) in [(0, false), (5000, true)] {
        let found = read_bytes(&fff(extra), &ReadOptions::default()).unwrap();
        let version = found.get(&TagSelector::named("Version")).unwrap();
        assert_eq!(version.value(), &Value::from("31"), "{extra}");
        assert_eq!(version.family(), "PLIST");
        assert_eq!(!found.diagnostics().is_empty(), warned, "{extra}");
    }
}
