# metagambar

portmanteau of [`metadata`](https://www.merriam-webster.com/dictionary/metadata)
and [`gambar`](https://dictionary.cambridge.org/dictionary/indonesian-english/gambar)

A pure-rust library for reading, writing, stripping, and creating image and sidecar
metadata with ExifTool 13.64 parity.

It supports EXIF, IPTC, Photoshop IRB, XMP, ICC profiles, JUMBF/C2PA manifests, and
trailing MIE/soft-edit blocks without decoding pixel data or using external binaries.

## why another one?

there's I think two main one that I will say has the biggest support and pure rust:
- [`kamadak-exif`](https://crates.io/crates/kamadak-exif)
- [`nom-exif`](https://crates.io/crates/nom-exif)

sadly both of them:
- does not support writing
- makernote left as opaque bytes (not parsed)

one other crates that support writing:
- [`little_exif`](https://github.com/TechnikTobi/little_exif)

sadly it only support EXIF tags only

and one that advertise as "faithful" rust-port of exiftool:
- [`exiftool-rs`](https://github.com/Le-Syl21/exiftool-rs)

the author use AI (although I do too), and somehow just let it write
perl-interpreter bullshit which is just dumb as hell and why even bother.

it's not "Rust"

so with my limited AI subscription usage, I decide to let AI take a look at exiftool code
and make a similar one in Rust that has close enough parity while covering more subsets compared
to the other metadata reader.

my main exception is I'm not supporting non-Image related metadata stuff yet.

## capabilities

- **Metadata families:** EXIF (`IFD0`, `ExifIFD`, `GPS`, `InteropIFD`, `IFD1`,
  `SubIFD`), IPTC-IIM, Photoshop IRB (including `IPTCDigest`), XMP / Extended XMP
  (including structures, lists, lang-alt, and shifts), ICC profiles, JUMBF/C2PA,
  SEAL (read), vendor MakerNotes, and ExifTool-compatible composites.
- **Writable still images:** JPEG (`MPO`, `JPS`), Classic TIFF, DNG (self-contained
  private data), HD Photo / JPEG XR, PNG / APNG / MNG / JNG, GIF, WebP,
  JPEG 2000 (`JP2`, `JPH`, `JPM`), JPEG XL (container and wrapped codestreams),
  HEIF / HEIC / AVIF / SlimHEIF (`mini`), FLIF, and Netpbm (`PBM`, `PGM`, `PPM`).
- **Sidecars and trailers:** read, edit, strip, and create `XMP`, `EXIF`, `EXV`,
  and `ICC` sidecars; edit and delete JPEG/TIFF trailers (`MIE`, `AFCP`,
  `FotoStation`, `PhotoMechanic`, `Vivo`).
- **Read-only formats:** legacy rasters and HDR formats (`BMP`, `ICO`, `CUR`,
  `PCX`, `BPG`, `PGF`, `HDR`, `OpenEXR`, `XCF`, `DPX`, `MIFF`, `XISF`, `WPG`,
  `PSP`, `PCD`, `PMP`, `PICT`, `QTIF`), `MSF3` image sequences,
  BigTIFF, bare `J2C`, camera RAW
  (`CR3`, `CRW`, `RAF`, `MRW`, `X3F`, and TIFF-based RAW variants), `SVG`/`INX`/`XML`,
  and OLE2/FlashPix compound documents.

See [supported formats](docs/formats.md) for the complete format and capability table.

## usage as a library

```rust,no_run
use metagambar::{
    Edit, EditPlan, Group, SidecarFormat, TagSelector, WriteOptions, create_sidecar_as, read,
    rewrite,
};
use std::fs::File;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Read metadata from any supported image or sidecar
    let mut input = File::open("input.jpg")?;
    let artist = TagSelector::qualified(Group::Ifd0, "Artist");
    let metadata = read(&mut input, &Default::default())?;
    if let Some(tag) = metadata.get(&artist) {
        println!("{}", tag.display_value());
    }

    // Apply tag edits (EXIF, XMP, IPTC, ICC)
    let edits = EditPlan::from([
        Edit::set(artist, "Ada"),
        Edit::set(TagSelector::qualified(Group::Xmp, "Title-fr"), "Bonjour"),
        Edit::add_items(
            TagSelector::qualified(Group::Iptc, "Keywords"),
            vec!["rust".to_owned()],
        ),
    ]);
    let mut output = File::create("edited.jpg")?;
    rewrite(&mut input, &mut output, &edits, &WriteOptions::default())?;

    // Strip all metadata except the ICC profile (or pass Edit::clear_all())
    let mut stripped = File::create("stripped.jpg")?;
    rewrite(
        &mut File::open("edited.jpg")?,
        &mut stripped,
        &EditPlan::from([Edit::clear_except([TagSelector::named("ICC_Profile")])]),
        &WriteOptions::default(),
    )?;

    // Create a standalone XMP, EXIF, EXV, or ICC sidecar
    let mut sidecar = File::create("sidecar.xmp")?;
    create_sidecar_as(
        SidecarFormat::Xmp,
        &mut sidecar,
        &EditPlan::from([Edit::set(TagSelector::qualified(Group::Xmp, "Creator"), vec!["Ada".to_owned()])]),
        &WriteOptions::default(),
    )?;
    Ok(())
}
```

## writer behavior

- Always pass separate `input` (`Read + Seek`) and `output` (`Write`) handles;
  when writing to the same file path, write to a sibling temporary file and replace
  atomically.
- Rewrites are deterministic for the same input and `WriteOptions` and preserve
  encoded pixel data and unrelated carrier segments byte for byte.
- **Targeted operations:**
  - `Edit::add_items` (`-TAG+=VALUE`) and `Edit::remove_items` (`-TAG-=VALUE`)
    support IPTC datasets, EXIF values/dates, XMP lists/lang-alt/dates, and
    MIE/soft-edit fields.
  - `Edit::clear_all` (`-all=`) removes all writable metadata blocks, comments,
    and trailers across supported carriers; `Edit::clear_except` preserves the
    named blocks verbatim (such as `ICC_Profile`, `XMP:All`, `Photoshop:All`,
    `JUMBF:All`) or re-copies specific named tags.
  - `TagSelector::qualified(Group::Jumbf, "All")` removes JUMBF/C2PA containers in
    JPEG, GIF, PNG, and WebP. `ReadOptions::extract_jumbf_blocks` exposes raw
    manifest bytes.
  - `TagSelector::qualified(Group::Trailer, "All")` strips bytes after JPEG `EOI`
    or TIFF image data. Writers refuse edits that would invalidate unrelocatable
    MPF or MakerNote offsets unless cleared together.
  - Set `WriteOptions::wrap_jxl_codestream = true` to wrap bare JPEG XL codestreams
    (`FF 0A`) in an ISOBMFF container when adding metadata.

## project docs

- [supported formats](docs/formats.md)
- [implementation plan](docs/README.md)
- [Rust API and internals](docs/architecture.md)
- [conformance and fixtures](docs/conformance.md)
- [implementation handoff](docs/handoff.md)
- [deferred work](docs/deferred.md)

## quick benchmark

this benchmark use the jixelli python bridge as that is my main use case.

when using pure-rust, the speed reach microsecond range.

```
benchmark: jixelli.metadata (release) vs exiftool 13.64 subprocess (stdin=DEVNULL)

Measured on macOS arm64 using sandbox/exiftool-13.64/exiftool -config "" (n=10, 1 warmup) vs jixelli.metadata (n=200 for in-memory / reads, n=100 for rewrite_path which includes sync_data + atomic rename, 3 warmups):

ExifTool.jpg (25 KiB, 293 tags):
  Read (mem / path iterating all tags vs exiftool -j -G1:3): 0.214 ms / 0.317 ms vs 114.169 ms (532.3x / 360.5x faster)
  Write multi (IFD0:Artist, XMP:Title, IFD0:Copyright, IPTC:Keywords): 0.215 ms (mem) / 5.611 ms (path) vs 122.915 ms (571.9x / 21.9x faster)
  Write single (IFD0:Artist): 0.013 ms (mem) / 4.261 ms (path) vs 109.609 ms (8431.4x / 25.7x faster)
  Clear EXIF (Edit.clear_exif() vs exiftool -EXIF:All=): 0.012 ms (mem) / 4.317 ms (path) vs 85.020 ms (exiftool -All=: 64.832 ms; note metagambar does not implement unqualified All removal yet so Edit.clear_exif() matches -EXIF:All=)

large_1080p.jpg (135 KiB, 1920x1080, seeded EXIF + XMP + IPTC):
  Read (mem / path vs exiftool -j -G1:3): 0.056 ms / 0.113 ms vs 49.206 ms (878.7x / 434.5x faster)
  Write multi (mem / path vs exiftool): 0.111 ms / 4.719 ms vs 106.308 ms (958.5x / 22.5x faster)
  Write single (mem / path vs exiftool): 0.041 ms / 4.077 ms vs 93.706 ms (2278.6x / 23.0x faster)
  Clear EXIF (mem / path vs -EXIF:All=): 0.042 ms / 4.104 ms vs 64.524 ms (1545.5x / 15.7x faster)
  Clear all seeded tags (Edit.clear_exif() + remove XMP:Title + remove IPTC:Keywords, mem / path vs -All=): 0.105 ms / 4.156 ms vs 65.261 ms
```

## license

MPL-2.0
