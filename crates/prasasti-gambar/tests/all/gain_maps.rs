//! Clearing keeps the HDR gain map of a JPEG.

use std::io::Cursor;

use prasasti_gambar::{
    Edit, EditPlan, Group, Metadata, ReadOptions, TagSelector, Value, WriteOptions, WriteReport,
    read_bytes, rewrite,
};

const XMP_ID: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
const ISO_ID: &[u8] = b"urn:iso:std:iso:ts:21496:-1\0";

fn segment(marker: u8, body: &[u8]) -> Vec<u8> {
    let size = u16::try_from(body.len() + 2).unwrap().to_be_bytes();
    [&[0xff, marker], &size[..], body].concat()
}

fn xmp(properties: &str) -> Vec<u8> {
    let packet = format!(
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\
<rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\
<rdf:Description rdf:about=\"\" {properties}/></rdf:RDF></x:xmpmeta>"
    );
    segment(0xe1, &[XMP_ID, packet.as_bytes()].concat())
}

/// `image` with `segments` after its SOI.
fn with(image: &[u8], segments: &[Vec<u8>]) -> Vec<u8> {
    [&image[..2], &segments.concat(), &image[2..]].concat()
}

/// An image that says it is a gain map, with a comment of its own.
fn gain_map() -> Vec<u8> {
    let base = fixture!("../../sandbox/exiftool-13.70/t/images/Writer.jpg");
    let properties = "xmlns:hdrgm=\"http://ns.adobe.com/hdr-gain-map/1.0/\" hdrgm:GainMapMax=\"2\"";
    with(base, &[xmp(properties), segment(0xfe, b"private note")])
}

/// An Ultra HDR file: an artist, the gain map's XMP, ISO 21496-1 segment and
/// MPF index, a JPEG-HDR ratio image, and the gain map after the image.
fn ultra_hdr() -> Vec<u8> {
    let base = fixture!("../../sandbox/exiftool-13.70/t/images/Writer.jpg");
    let artist = b"Exif\0\0II\x2a\0\x08\0\0\0\x01\0\x3b\x01\x02\0\x04\0\0\0Ann\0\0\0\0\0";
    let properties = "xmlns:hdrgm=\"http://ns.adobe.com/hdr-gain-map/1.0/\" hdrgm:Version=\"1.0\" \
xmlns:dc=\"http://purl.org/dc/elements/1.1/\" dc:format=\"private\"";
    let gain = gain_map();
    // MPF: version, two images, the list at 50 of the TIFF header
    let index = |primary: u32, offset: u32| {
        let mut body = b"MPF\0II\x2a\0\x08\0\0\0\x03\0".to_vec();
        for (tag, kind, count, value) in [
            (0xb000_u16, 7_u16, 4_u32, *b"0100"),
            (0xb001, 4, 1, 2_u32.to_le_bytes()),
            (0xb002, 7, 32, 50_u32.to_le_bytes()),
        ] {
            body.extend(tag.to_le_bytes());
            body.extend(kind.to_le_bytes());
            body.extend(count.to_le_bytes());
            body.extend(value);
        }
        body.extend([0; 4]);
        for words in [
            [0x0003_0000, primary, 0, 0],
            [0, gain.len() as u32, offset, 0],
        ] {
            body.extend(words.iter().flat_map(|word| word.to_le_bytes()));
        }
        segment(0xe2, &body)
    };
    let before = [segment(0xe1, artist), xmp(properties)].concat();
    let after = [
        segment(0xe2, &[ISO_ID, &[0; 4]].concat()),
        segment(0xeb, b"HDR_RI ver=11~\0\xff\xd8ratio\xff\xd9"),
    ]
    .concat();
    let primary = base.len() + before.len() + index(0, 0).len() + after.len();
    // the offsets count from after the marker, length and `MPF\0`
    let header = 2 + before.len() + 8;
    let index = index(primary as u32, (primary - header) as u32);
    let mut out = with(base, &[before, index, after]);
    assert_eq!(out.len(), primary);
    out.extend(gain);
    out
}

fn write(data: &[u8], edits: Vec<Edit>, options: &WriteOptions) -> (Vec<u8>, WriteReport) {
    let mut out = Vec::new();
    let plan = edits.into_iter().collect::<EditPlan>();
    let report = rewrite(&mut Cursor::new(data), &mut out, &plan, options).unwrap();
    (out, report)
}

fn read(data: &[u8]) -> Metadata {
    read_bytes(data, &ReadOptions::default()).unwrap()
}

fn holds(data: &[u8], needle: &[u8]) -> bool {
    data.windows(needle.len()).any(|window| window == needle)
}

/// The gain map the MPF index points at.
fn indexed(data: &[u8]) -> &[u8] {
    let header = data.windows(4).position(|w| w == b"MPF\0").unwrap() + 4;
    let word = |at: usize| {
        u32::from_le_bytes(data[header + at..header + at + 4].try_into().unwrap()) as usize
    };
    // the second entry of the list at 50
    let (size, offset) = (word(50 + 16 + 4), word(50 + 16 + 8));
    &data[header + offset..header + offset + size]
}

#[test]
fn clearing_keeps_the_gain_map() {
    let data = ultra_hdr();
    let (out, report) = write(&data, vec![Edit::ClearAll], &WriteOptions::default());
    assert!(report.changed());
    let found = read(&out);
    assert!(found.get(&TagSelector::named("Artist")).is_none());
    assert!(!holds(&out, b"private"));
    assert!(holds(&out, ISO_ID) && holds(&out, b"HDR_RI "));
    let version = TagSelector::qualified(Group::Xmp, "Version");
    assert_eq!(found.get(&version).unwrap().display_value(), "1.0");
    // the image is its own, without the comment
    let kept = indexed(&out);
    assert!(kept.starts_with(&[0xff, 0xd8]) && kept.ends_with(&[0xff, 0xd9]));
    assert!(holds(kept, b"hdrgm:GainMapMax"));
    assert!(out.ends_with(kept));
    let length = format!("Item:Length=\"{}\"", kept.len());
    assert!(holds(&out, length.as_bytes()));
    // clearing again changes nothing
    let (again, report) = write(&out, vec![Edit::ClearAll], &WriteOptions::default());
    assert_eq!(again, out);
    assert!(!report.changed());
}

#[test]
fn clearing_removes_the_gain_map_when_told_to() {
    let data = ultra_hdr();
    let mut options = WriteOptions::default();
    options.remove_gain_maps = true;
    let (out, _) = write(&data, vec![Edit::ClearAll], &options);
    for gone in [ISO_ID, b"MPF\0", b"HDR_RI ", b"hdrgm"] {
        assert!(!holds(&out, gone), "{}", String::from_utf8_lossy(gone));
    }
    // deleting the trailers by name takes the image and what points at it
    let trailer = TagSelector::qualified(Group::Trailer, "All");
    let edits = vec![Edit::ClearAll, Edit::Remove(trailer)];
    let (out, _) = write(&data, edits, &WriteOptions::default());
    assert!(!holds(&out, b"hdrgm") && !holds(&out, b"MPF\0") && !holds(&out, ISO_ID));
}

#[test]
fn a_tag_set_while_clearing_joins_the_gain_map_xmp() {
    let creator = TagSelector::qualified(Group::Xmp, "Creator");
    let edits = vec![
        Edit::ClearAll,
        Edit::Set(creator.clone(), Value::Text("Ann".into())),
    ];
    let (out, _) = write(&ultra_hdr(), edits, &WriteOptions::default());
    // one packet in the image; the gain map has its own
    let image = &out[..out.len() - indexed(&out).len()];
    let packets = image.windows(XMP_ID.len()).filter(|w| *w == XMP_ID);
    assert_eq!(packets.count(), 1);
    let found = read(&out);
    assert_eq!(found.get(&creator).unwrap().display_value(), "Ann");
    assert!(holds(&out, b"GainMap") && indexed(&out).starts_with(&[0xff, 0xd8]));
}

#[test]
fn a_kept_trailer_is_indexed_where_it_moves() {
    let trailer = TagSelector::qualified(Group::Trailer, "All");
    let keep = vec![Edit::clear_except([trailer])];
    let (out, _) = write(&ultra_hdr(), keep, &WriteOptions::default());
    // the whole trailer stays, comment and all
    assert!(out.ends_with(&gain_map()));
    assert_eq!(indexed(&out), gain_map());
    let length = format!("Item:Length=\"{}\"", gain_map().len());
    assert!(holds(&out, length.as_bytes()));
}
