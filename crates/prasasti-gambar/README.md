# metagambar

portmanteau of [`metadata`](https://www.merriam-webster.com/dictionary/metadata)
and [`gambar`](https://dictionary.cambridge.org/dictionary/indonesian-english/gambar)

A Rust library for reading and editing still-image metadata. It reads EXIF,
IPTC, XMP, ICC profiles and Photoshop resources where supported by the image
format. JPEG, TIFF, PNG/APNG, GIF, WebP, JPEG 2000, JPEG XL, HEIF and AVIF
have native readers and metadata writers for the operations listed in the
[coverage handoff](docs/handoff.md). BigTIFF and bare JPEG 2000 codestreams
are read-only.

## usage as a library

```rust,no_run
use metagambar::{Edit, EditPlan, Group, TagSelector, read, rewrite};
use std::fs::File;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut input = File::open("input.jpg")?;
    let artist = TagSelector::qualified(Group::Ifd0, "Artist");
    let metadata = read(&mut input, &Default::default())?;
    if let Some(tag) = metadata.get(&artist) {
        println!("{}", tag.display_value());
    }

    let edits = EditPlan::from([Edit::set(artist, "Ada")]);
    let mut output = File::create("output.jpg")?;
    rewrite(&mut input, &mut output, &edits, &Default::default())?;
    Ok(())
}
```

Use separate input and output files when editing. The writer preserves JPEG
scan bytes and unrelated segments for supported edits. IPTC edits rewrite the
Photoshop APP13 segment and keep its other resources; like ExifTool, they do
not update `IPTCDigest`. List datasets such as `Keywords` take a
`Value::List`, and a time without a zone offset is written as UTC.
`Edit::add_items` appends items and keeps the existing ones (ExifTool's
`-TAG+=VALUE`); `Edit::remove_items` removes the items equal to a value, or
a single-value dataset holding it (`-TAG-=VALUE`). Both are IPTC only. Set
`ICC_Profile` to `Value::Bytes` to embed a profile, or remove it to delete
the profile. XMP edits name the tag with `Group::Xmp`; a list tag takes
`Value::List`, a lang-alt tag takes a language suffix such as `Title-fr`,
and `WriteOptions::xmp_toolkit` sets the toolkit written into the packet.
`create_sidecar` writes a new XMP packet. Use `create_sidecar_as` for EXIF,
EXV or ICC sidecars. Set `WriteOptions::wrap_jxl_codestream` to allow JPEG XL
metadata edits to wrap a bare codestream in a container.

JPEG, GIF, PNG, WebP and SVG expose C2PA fields in `Group::Jumbf`.
Use `Tag::document_path()` to identify the containing box and
`ReadOptions::extract_jumbf_blocks` to include its raw bytes as the
`JUMBF` tag. SVG includes the raw manifest by default. Remove
`TagSelector::qualified(Group::Jumbf, "All")` to delete JUMBF from GIF,
PNG or WebP.

In JPEG files, AFCP and FotoStation IPTC are edited along with APP13. Remove
`TagSelector::qualified(Group::Trailer, "All")` to delete data after the
end-of-image marker. The writer refuses resizing when it cannot repair the
affected MPF or MakerNote offsets.

## project docs

- [implementation plan](docs/README.md)
- [Rust API and internals](docs/architecture.md)
- [conformance and fixtures](docs/conformance.md)
- [implementation handoff](docs/handoff.md)

## license

Same as jixelli-python, MPL-2.0
