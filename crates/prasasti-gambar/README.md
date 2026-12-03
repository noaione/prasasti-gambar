# metagambar

portmanteau of [`metadata`](https://www.merriam-webster.com/dictionary/metadata)
and [`gambar`](https://dictionary.cambridge.org/dictionary/indonesian-english/gambar)

a Rust library for reading and editing metadata with behavior matched against
ExifTool. It reads JPEG metadata from JFIF, EXIF, Photoshop resources,
IPTC, ICC profiles and XMP, and edits standard EXIF fields, IPTC datasets,
the embedded ICC profile and XMP properties in JPEGs. It also reads TIFF and BigTIFF
metadata, edits EXIF and XMP tags in TIFF files, and reads, edits and creates XMP sidecar files (`.xmp`).

## usage as a library

```rust,no_run
use metagambar::{Edit, EditPlan, Group, TagSelector, read, rewrite};
use std::fs::File;

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let mut input = File::open("input.jpg")?;
let artist = TagSelector::qualified(Group::Ifd0, "Artist");
let metadata = read(&mut input, &Default::default())?;
if let Some(tag) = metadata.get(&artist) {
    println!("{}", tag.display_value());
}

let edits = EditPlan::from([Edit::set(artist, "Ada")]);
let mut output = File::create("output.jpg")?;
rewrite(&mut input, &mut output, &edits, &Default::default())?;
# Ok(())
# }
```

Use separate input and output files when editing. The writer preserves JPEG
scan bytes and unrelated segments for supported edits. IPTC edits rewrite the
Photoshop APP13 segment and keep its other resources; like ExifTool, they do
not update `IPTCDigest`. List datasets such as `Keywords` take a
`Value::List`, and a time without a zone offset is written as UTC. Set
`ICC_Profile` to `Value::Bytes` to embed a profile, or remove it to delete
the profile. XMP edits name the tag with `Group::Xmp`; a list tag takes
`Value::List`, a lang-alt tag takes a language suffix such as `Title-fr`,
and `WriteOptions::xmp_toolkit` sets the toolkit written into the packet.
`read` and `rewrite` take an XMP sidecar as well as a JPEG; in a sidecar
every edit writes XMP, so `Make` becomes `XMP-tiff:Make`, and
`create_sidecar` writes a new one. Data after the
end of the image (MPF images and other trailers) is copied unchanged, as
ExifTool does, except that an AFCP trailer is written again at its new offset.
IPTC edits are refused while an AFCP or FotoStation trailer exists, because
ExifTool edits the IPTC in those trailers too. It returns an error when an edit would require relocating
offsets: a resized segment after the MPF index, or a trailer in a file whose
EXIF has a maker note.

## project docs

- [implementation plan](docs/README.md)
- [Rust API and internals](docs/architecture.md)
- [conformance and fixtures](docs/conformance.md)
- [implementation handoff](docs/handoff.md)

## license

Same as jixelli-python, MPL-2.0
