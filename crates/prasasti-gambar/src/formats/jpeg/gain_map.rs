//! The HDR gain maps that clearing keeps: an Ultra HDR, ISO 21496-1 or Apple
//! one is a second JPEG after the image, found through segments that clearing
//! otherwise removes.

use std::io::{Cursor, Read, Seek, SeekFrom};

use super::{EXIF_ID, PHOTOSHOP_ID, Segment, XMP_ID, header, mpf, verify_scan};
use crate::{Error, ReadOptions};

pub(super) const ISO_ID: &[u8] = b"urn:iso:std:iso:ts:21496:-1\0";
const HDRGM: &[u8] = b"http://ns.adobe.com/hdr-gain-map/1.0/";
const APPLE: &[u8] = b"urn:com:apple:photo:2020:aux:hdrgainmap";
/// The MPF type of a gain map image.
const GAIN_MAP_TYPE: u32 = 0x05_0000;
/// The attribute of the primary image: baseline MP primary, representative.
const PRIMARY: u32 = 0x2003_0000;

pub(super) struct Image {
    /// Where it starts in the input, and its size there.
    pub start: u64,
    pub length: u64,
    /// Its MPF attribute word.
    pub attribute: u32,
    /// The image without the metadata that is not about the gain map.
    pub bytes: Vec<u8>,
}

fn holds(data: &[u8], needle: &[u8]) -> bool {
    data.windows(needle.len()).any(|window| window == needle)
}

/// The `hdrgm:Version` of an XMP segment of an Ultra HDR image.
pub(super) fn version(segment: &[u8]) -> Option<String> {
    if !segment.starts_with(XMP_ID) || !holds(segment, HDRGM) {
        return None;
    }
    let text = String::from_utf8_lossy(segment);
    let value = ["hdrgm:Version=\"", "hdrgm:Version='", "<hdrgm:Version>"]
        .iter()
        .find_map(|start| text.split_once(start))
        .and_then(|(_, rest)| rest.split(['"', '\'', '<']).next())
        .filter(|value| value.bytes().all(|b| b.is_ascii_digit() || b == b'.'));
    Some(value.unwrap_or("1.0").to_owned())
}

/// The gain map images after the image that ends at `image_end`: those the
/// MPF index lists, or the one that follows at once.
pub(super) fn find(
    input: &mut (impl Read + Seek),
    index: Option<&Segment>,
    image_end: u64,
    file_len: u64,
) -> Result<Vec<Image>, Error> {
    let mut budget = ReadOptions::default().max_metadata_bytes;
    let mut load = |input: &mut _, at: u64, len: u64| -> Result<Option<Vec<u8>>, Error> {
        if at < image_end || len > budget || at.checked_add(len).is_none_or(|end| end > file_len) {
            return Ok(None);
        }
        budget -= len;
        read(input, at, len).map(Some)
    };
    let mut found = Vec::new();
    if let Some(part) = index {
        let data = part.bytes(input)?;
        let (order, starts) = data
            .get(4..)
            .and_then(mpf::image_starts)
            .unwrap_or((crate::ByteOrder::Little, Vec::new()));
        for (field, start, length) in starts {
            // the offsets count from the TIFF header after `MPF\0`
            let at = part.data.start + 4 + u64::from(start);
            let Some(bytes) = load(input, at, length.into())? else {
                continue;
            };
            let attribute = order.u32(&data[4 + field - 8..4 + field - 4]);
            if let Some((length, bytes)) = gain_map(&bytes, attribute) {
                found.push(Image {
                    start: at,
                    length,
                    attribute,
                    bytes,
                });
            }
        }
    }
    if found.is_empty()
        && let Some(bytes) = load(input, image_end, file_len - image_end)?
        && let Some((length, bytes)) = gain_map(&bytes, 0)
    {
        found.push(Image {
            start: image_end,
            length,
            attribute: 0,
            bytes,
        });
    }
    Ok(found)
}

fn read(input: &mut (impl Read + Seek), at: u64, len: u64) -> Result<Vec<u8>, Error> {
    let len = usize::try_from(len).map_err(|_| Error::LimitExceeded("gain map image"))?;
    let mut bytes = vec![0; len];
    input.seek(SeekFrom::Start(at))?;
    input.read_exact(&mut bytes)?;
    Ok(bytes)
}

/// The size of the JPEG at the start of `data`, and that JPEG without its
/// EXIF, IPTC and comments, when it is a gain map.
fn gain_map(data: &[u8], attribute: u32) -> Option<(u64, Vec<u8>)> {
    let mut input = Cursor::new(data);
    let (segments, len, _) = header(&mut input).ok()?;
    let end = verify_scan(&mut input, segments.last()?, len).ok()?;
    let mut named = attribute & 0xff_ffff == GAIN_MAP_TYPE;
    let mut out = data.get(..usize::try_from(end).ok()?)?.to_vec();
    for part in segments.iter().rev() {
        let body = data.get(part.data.start as usize..part.data.end as usize)?;
        named |= match part.marker {
            0xe1 => body.starts_with(XMP_ID) && (holds(body, HDRGM) || holds(body, APPLE)),
            0xe2 => body.starts_with(ISO_ID),
            _ => false,
        };
        let private = match part.marker {
            0xe1 => body.starts_with(EXIF_ID),
            0xed => body.starts_with(PHOTOSHOP_ID),
            0xfe => true,
            _ => false,
        };
        if private {
            out.drain(part.start as usize..part.data.end as usize);
        }
    }
    named.then_some((end, out))
}

/// The size of the MPF segment `index_segment` writes for `gain_maps` images.
pub(super) fn index_len(gain_maps: usize) -> usize {
    // marker, length, `MPF\0`, TIFF header, three entries and the image list
    58 + 16 * (gain_maps + 1)
}

/// An MPF segment listing the primary image of `primary` bytes and the gain
/// maps, each `(attribute, size, offset from the TIFF header)`.
pub(super) fn index_segment(primary: u32, gain_maps: &[(u32, u32, u32)]) -> Vec<u8> {
    let count = gain_maps.len() as u32 + 1;
    let mut out = vec![0xff, 0xe2];
    out.extend((index_len(gain_maps.len()) as u16 - 2).to_be_bytes());
    out.extend(b"MPF\0II\x2a\0\x08\0\0\0\x03\0");
    let mut entry = |tag: u16, kind: u16, len: u32, value: [u8; 4]| {
        out.extend(tag.to_le_bytes());
        out.extend(kind.to_le_bytes());
        out.extend(len.to_le_bytes());
        out.extend(value);
    };
    entry(0xb000, 7, 4, *b"0100");
    entry(0xb001, 4, 1, count.to_le_bytes());
    // the list follows the IFD and its next-IFD pointer
    entry(0xb002, 7, 16 * count, 50u32.to_le_bytes());
    out.extend(0u32.to_le_bytes());
    for &(attribute, size, offset) in [(PRIMARY, primary, 0)].iter().chain(gain_maps) {
        for word in [attribute, size, offset, 0] {
            out.extend(word.to_le_bytes());
        }
    }
    out
}

/// The XMP segment that names the gain map of an Ultra HDR image.
pub(super) fn xmp_segment(version: &str, length: u64) -> Vec<u8> {
    let mut data = XMP_ID.to_vec();
    data.extend(
        format!(
            "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n\
<rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n\
 <rdf:Description rdf:about=\"\"\n\
  xmlns:hdrgm=\"http://ns.adobe.com/hdr-gain-map/1.0/\"\n\
  xmlns:Container=\"http://ns.google.com/photos/1.0/container/\"\n\
  xmlns:Item=\"http://ns.google.com/photos/1.0/container/item/\"\n\
  hdrgm:Version=\"{version}\">\n\
  <Container:Directory>\n\
   <rdf:Seq>\n\
    <rdf:li rdf:parseType=\"Resource\">\n\
     <Container:Item Item:Semantic=\"Primary\" Item:Mime=\"image/jpeg\"/>\n\
    </rdf:li>\n\
    <rdf:li rdf:parseType=\"Resource\">\n\
     <Container:Item Item:Semantic=\"GainMap\" Item:Mime=\"image/jpeg\" Item:Length=\"{length}\"/>\n\
    </rdf:li>\n\
   </rdf:Seq>\n\
  </Container:Directory>\n\
 </rdf:Description>\n\
</rdf:RDF>\n\
</x:xmpmeta>\n\
<?xpacket end=\"w\"?>"
        )
        .into_bytes(),
    );
    let mut out = vec![0xff, 0xe1];
    out.extend((data.len() as u16 + 2).to_be_bytes());
    out.extend(data);
    out
}
