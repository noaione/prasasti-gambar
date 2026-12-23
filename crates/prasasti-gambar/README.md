# prasasti-gambar

portmanteau of [`metadata`](https://www.merriam-webster.com/dictionary/metadata)
and [`gambar`](https://dictionary.cambridge.org/dictionary/indonesian-english/gambar)

A pure-rust library for reading, writing, stripping, and creating image and sidecar
metadata with ExifTool 13.70 parity.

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
use prasasti_gambar::{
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
  - Clearing a JPEG keeps its HDR gain map (Ultra HDR, ISO 21496-1, Apple or
    JPEG-HDR). Set `WriteOptions::remove_gain_maps` to remove it too.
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

compares pure-rust `prasasti-gambar` (release) and the `prasasti_gambar.metadata` python bridge (release) against `exiftool 13.64` (`sandbox/exiftool-13.64/exiftool -config ""`, `stdin=DEVNULL`).

measured on macOS arm64 (`Darwin arm64`, Python `3.15.2`, `jixelli 0.0.5`):

- **exiftool 13.64:** `n=10`, 1 warmup (`-j -G1:3` JSON read; `-o` write)
- **python bridge (`prasasti_gambar.metadata` release):** `n=200` for in-memory / `read_path` (iterating all tags), `n=100` for in-place `rewrite_path` (includes `sync_data` + atomic rename), 3 warmups
- **pure rust (`prasasti-gambar` release):** `n=1000` in-memory, `n=500` `read_path` (iterating all tags), `n=100` in-place `rewrite_path_options`

all path rewrites reset the working file before each timed iteration. times below are **mean** latency.

### `ExifTool.jpg` (25.5 KiB, 293 tags)

| Operation | Pure Rust (mem / path) | Python Bridge (mem / path) | ExifTool 13.64 | Python Speedup (mem / path) |
| --- | --- | --- | --- | --- |
| Read (all tags) | 0.226 ms (226.3 us) / 0.317 ms | 0.281 ms / 0.388 ms | 123.725 ms | 440x / 319x |
| Write multi (`IFD0:Artist`, `XMP:Title`, `IFD0:Copyright`, `IPTC:Keywords`) | 0.213 ms (212.7 us) / 5.110 ms | 0.227 ms / 4.351 ms | 131.120 ms | 578x / 30.1x |
| Write single (`IFD0:Artist`) | 0.023 ms (22.6 us) / 4.378 ms | 0.014 ms / 3.085 ms | 119.920 ms | 8,293x / 38.9x |
| Clear EXIF (`clear_exif` / `-EXIF:All=`) | 0.020 ms (19.9 us) / 4.529 ms | 0.013 ms / 4.265 ms | 92.242 ms | 6,929x / 21.6x |
| Clear all (`clear_all` / `-All=`) | 0.007 ms (7.0 us) / 4.497 ms | 0.0045 ms / 3.435 ms | 72.772 ms | 16,134x / 21.2x |

### `large_1080p.jpg` (88.1 KiB, 1920x1080, seeded EXIF + XMP + IPTC, 27 tags)

| Operation | Pure Rust (mem / path) | Python Bridge (mem / path) | ExifTool 13.64 | Python Speedup (mem / path) |
| --- | --- | --- | --- | --- |
| Read (all tags) | 0.070 ms (70.1 us) / 0.098 ms | 0.054 ms / 0.107 ms | 59.599 ms | 1,111x / 556x |
| Write multi (`IFD0:Artist`, `XMP:Title`, `IFD0:Copyright`, `IPTC:Keywords`) | 0.100 ms (99.5 us) / 4.552 ms | 0.109 ms / 4.282 ms | 120.263 ms | 1,105x / 28.1x |
| Write single (`IFD0:Artist`) | 0.044 ms (44.2 us) / 4.326 ms | 0.031 ms / 2.867 ms | 100.293 ms | 3,256x / 35.0x |
| Clear EXIF (`clear_exif` / `-EXIF:All=`) | 0.050 ms (50.2 us) / 4.572 ms | 0.030 ms / 3.888 ms | 70.002 ms | 2,346x / 18.0x |
| Clear all (`clear_all` / `-All=`) | 0.048 ms (48.1 us) / 4.488 ms | 0.029 ms / 3.762 ms | 69.697 ms | 2,443x / 18.5x |

on-disk rewrites include `sync_data` and atomic sibling rename on APFS (~2.9–5.1 ms).

## license

MPL-2.0
