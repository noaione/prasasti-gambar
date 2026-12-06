# metagambar

portmanteau of [`metadata`](https://www.merriam-webster.com/dictionary/metadata)
and [`gambar`](https://dictionary.cambridge.org/dictionary/indonesian-english/gambar)

A pure-Rust library for reading, editing, stripping, and creating image and
sidecar metadata with ExifTool 13.64 parity. It reads and writes EXIF, IPTC,
Photoshop IRB, XMP, ICC profiles, JUMBF/C2PA manifests, and trailing MIE/soft-edit
blocks without decoding pixel data or shelling out to external binaries.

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

## license

MPL-2.0
