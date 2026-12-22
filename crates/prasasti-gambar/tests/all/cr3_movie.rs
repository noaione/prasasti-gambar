//! The movie tracks, preview and timed metadata of Canon CR3 files.

use prasasti_gambar::{Metadata, ReadOptions, TagSelector, read_bytes};

fn atom(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = (body.len() as u32 + 8).to_be_bytes().to_vec();
    out.extend(kind);
    out.extend(body);
    out
}

fn words(values: &[u32]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_be_bytes())
        .collect()
}

/// A track of one sample, `size` bytes at `offset`, lasting a second.
fn track(handler: &[u8; 4], description: Vec<u8>, offset: u32, size: usize) -> Vec<u8> {
    let mut header = words(&[0; 21]);
    header[40..44].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    let mut handled = words(&[0, 0]);
    handled.extend(handler);
    handled.extend([0; 13]);
    let mut described = words(&[0, 1]);
    described.extend(description);
    let table = [
        atom(b"stsd", &described),
        atom(b"stts", &words(&[0, 1, 1, 1000])),
        atom(b"stsz", &words(&[0, size as u32, 1])),
        atom(b"co64", &words(&[0, 1, 0, offset])),
    ]
    .concat();
    let media = [
        atom(b"mdhd", &words(&[0, 0, 0, 1000, 1000, 0])),
        atom(b"hdlr", &handled),
        atom(b"minf", &atom(b"stbl", &table)),
    ]
    .concat();
    atom(
        b"trak",
        &[atom(b"tkhd", &header), atom(b"mdia", &media)].concat(),
    )
}

/// A `CTMD` record of a type, after its six unused header bytes.
fn record(kind: u16, body: &[u8]) -> Vec<u8> {
    let mut out = (body.len() as u32 + 12).to_le_bytes().to_vec();
    out.extend(kind.to_le_bytes());
    out.extend([0; 6]);
    out.extend(body);
    out
}

fn cr3() -> Vec<u8> {
    let jpeg = b"\xff\xd8\xff\xd9".to_vec();
    // 50 mm, f/4 for 1/100 s at ISO 200
    let pair = |over: u16, under: u16| [over.to_le_bytes(), under.to_le_bytes()].concat();
    let exposure = [pair(4, 1), pair(1, 100), 200u32.to_le_bytes().to_vec()].concat();
    let timed = [record(4, &pair(50, 1)), record(5, &exposure)].concat();

    let ftyp = atom(b"ftyp", b"crx \0\0\0\x01crx isom");
    let media = atom(b"mdat", &[jpeg.clone(), timed.clone()].concat());
    let first = (ftyp.len() + 8) as u32;

    // a sample entry: 90 fixed bytes, then boxes
    let mut entry = vec![0; 90];
    entry[32..36].copy_from_slice(&[0x17, 0x70, 0x0f, 0xa0]); // 6000 x 4000
    entry[82..86].copy_from_slice(&[0, 24, 0xff, 0xff]);
    let mut compression = vec![0; 28];
    compression[4..6].copy_from_slice(&[2, 0]);
    compression[8..12].copy_from_slice(&6000u32.to_be_bytes());
    compression[25] = 0x40;
    entry.extend(atom(b"CMP1", &compression));
    entry.extend(atom(b"JPEG", &[0; 4]));
    let size = entry.len() as u32;
    entry[..4].copy_from_slice(&size.to_be_bytes());
    entry[4..8].copy_from_slice(b"CRAW");

    let meta = atom(b"CTMD", &[0; 8]);
    let mut movie = words(&[0, 0, 0, 1000, 2000]);
    movie.resize(100, 0);
    let moov = atom(
        b"moov",
        &[
            atom(b"mvhd", &movie),
            track(b"vide", entry, first, jpeg.len()),
            track(b"meta", meta, first + jpeg.len() as u32, timed.len()),
        ]
        .concat(),
    );

    let mut preview = vec![
        0xea, 0xf4, 0x2b, 0x5e, 0x1c, 0x98, 0x4b, 0x88, 0xb9, 0xfb, 0xb7, 0xdc, 0x40, 0x6e, 0x4d,
        0x16,
    ];
    preview.resize(0x30, 0);
    preview.extend(&jpeg);
    [ftyp, media, moov, atom(b"uuid", &preview)].concat()
}

fn shown(found: &Metadata, name: &str) -> String {
    found
        .get(&TagSelector::named(name))
        .unwrap_or_else(|| panic!("no {name}"))
        .display_value()
}

#[test]
fn reads_the_tracks_the_preview_and_the_timed_metadata() {
    let data = cr3();
    let found = read_bytes(&data, &ReadOptions::default()).unwrap();
    for (name, value) in [
        ("SourceImageWidth", "6000"),
        ("NumPlanes", "4"),
        ("CMP1Version", "0200"),
        ("VideoFrameRate", "1"),
        ("MetaFormat", "CTMD"),
        ("FocalLength", "50.0 mm"),
        ("FNumber", "4.0"),
        ("ExposureTime", "1/100"),
        ("ISO", "200"),
        ("MediaDataSize", "44"),
        ("Rotation", "0"),
        ("AvgBitrate", "176 bps"),
    ] {
        assert_eq!(shown(&found, name), value, "{name}");
    }
    for name in ["JpgFromRaw", "PreviewImage"] {
        assert!(found.get(&TagSelector::named(name)).is_some(), "{name}");
    }
}

#[test]
fn a_cut_off_file_reads_without_panicking() {
    let data = cr3();
    for length in 0..data.len() {
        let _ = read_bytes(&data[..length], &ReadOptions::default());
    }
}
