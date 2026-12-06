# required closeout work

[The handoff](handoff.md#where-to-pick-up) gives the current starting point.
The remaining milestone 2 work is active, and the non-camera milestone 4
work follows it. Every in-scope item and every new in-scope variant found
while testing is required. Agents and human contributors should use the
order below and carry each stage through its full backlog without asking for
approval on individual variants.

Keep implementation and fixture gaps in the active stage until they are
resolved. If a fixture is missing, find a suitable upstream sample or build a
spec-backed one. If an external blocker remains, record the exact variant,
reproduction and dependency, and continue any unblocked work in that stage.
Milestone 3 camera work is paused by the maintainer and its checkpoint is
preserved below.

## how to verify any item

1. Add a case that shows the gap: a `scenario_read` or `scenario_edit` in
   [jpeg_suite.py](../conformance/jpeg_suite.py), or a `matrix-*` row with a
   `setup` step when the upstream fixture lacks the metadata. Use a Rust test
   with a small file in `tests/data` when no upstream fixture exists, pinned to
   values the reference printed for that file.
2. Run `cargo build -p metagambar --example jpeg_conformance` and
   `python3 crates/metagambar/conformance/jpeg_suite.py --case <id>`.
3. Fix until it matches, then run the whole suite, `cargo test -p metagambar`,
   clippy, and the harness unit tests, and update the handoff.

For each variant, compare grouped numeric and display reads, diagnostics, and
binary payloads where present. Exercise the applicable create, replace,
delete, copy, and no-op operations. Compare deterministic rewrites byte for
byte and independently check the coded image or media payload. Where ExifTool
refuses an operation, test that refusal. Record the fixture, case ID and
verified result in the handoff before closing a row.

## 1. format variants

Complete for non-camera formats and still-image aliases. Alongside the previously
verified APNG partial frames, GIF87a local palettes, JUMBF (`jumb`/`brob`),
WebP mixed animations, JPF/JPH/JPM/JPX, extended JXL, HEIF/AVIF collisions and
compressed HDR items, JNG/MNG, JXR bit depths, animated FLIF, WPG v2, PSP,
BMP V5, ICO and exported ExifTool XML, Stage 1 closeout adds and verifies:

- **WebP & BPG & Raster exclusions cleared**: `RIFF::VP8`/`VP8L` `ImageWidth`
  and `ImageHeight` use `Priority => 0` (`WEBP_EXCLUDE` removed), `exif::composites`
  matches ExifTool's diagonal square-root and `ToFloat` `%.15g` rounding (`RASTER_EXCLUDE`
  removed, and all ten `BPG.bpg` composites match with `exclude=()`).
- **Comments & J2C**: `File:Comment` uses `Priority => 0` across JPEG (`APP10`/
  `COM`), GIF, Netpbm and J2C `CME` markers (supporting binary and Latin `CME`
  registrations; `File:Comment` exclusions removed from conformance cases).
- **Aliases & remaining carrier layouts**: `.jpe`, `.mpo`, `.jpf`, `.j2k`, `.jpc`,
  `.dib`, `.cur` and `.wdp` alias reads match ExifTool; `jxlp` partial
  codestream boxes with non-zero 4-byte `Exif` offset prefixes, tiled TIFFs
  (`TileOffsets`/`TileByteCounts`) with GeoTIFF preservation, big-endian `MM\0*`
  TIFFs, multi-`fdAT` APNG, GIF89a comment priority with plain-text and local
  palette blocks, animated lossless WebP, and sidecar composites (`XMP.xml`,
  `XMP.xmp`) match ExifTool byte for byte across `tests/still_images.rs`,
  `tests/tiff.rs`, `tests/jpeg.rs` and `tests/sidecar.rs`.

| Carrier | Covered variants |
| --- | --- |
| PNG and APNG | Partial frames, split `fdAT` chunks, late text, raw profiles, native density/color/time, JUMBF. |
| GIF | Interlaced GIF87a local palettes, GIF89a loops/plain-text/MIDI extensions, `Comment` priority, XMP/ICC/JUMBF. |
| WebP | Simple, extended `VP8X`, lossless `VP8L`, animated `ANIM`/`ANMF` + `ALPH`, `ICCP`, `EXIF`, `XMP`, `C2PA`. |
| JPEG 2000 & JPEG XL | Contiguous `JPF`/`JPH`/`JPM`, fragmented `JPX` read/refusal, `J2C`/`J2K`/`JPC` `CME`, `jumb`/`brob`, split `jxlp`, non-zero `Exif` offset prefix. |
| HEIF and AVIF | Primary/secondary items, 10-bit HDR PQ/crop/aspect, grid tiles, SlimHEIF orientation/streaming, compressed-XMP & collision handling. |
| JPEG & TIFF aliases/layouts | `.jpe`/`.mpo`/`.jps`, `.hdp`/`.wdp`, `BigTIFF`, tiled & big-endian `MM\0*` TIFFs, GeoTIFF preservation. |
| Sidecars & legacy rasters | `XMP`/`XML`/`EXIF`/`EXV`/`ICC` read/write/composites, exported ExifTool XML, `SVG`/`INX` refusal, `FLIF`, `JNG`/`MNG`, `JXR`, `WPG` v2, `PSP`, `BMP`/`DIB`, `ICO`/`CUR`, `BPG`, `PGF`, `HDR`, `OpenEXR`, `XCF`, `DPX`, `MIFF`, `XISF`, `PhotoCD`, `PICT`, `QTIF`, `FPX`. |

On [heic-exif-offset-collision.heic](../tests/data/heic-exif-offset-collision.heic),
run ExifTool 13.64 with `-a -G0:1:3 -s -Artist -Title -Warning`.
It emits `IFD0 pointer references previous EXIF directory` for document 1
and omits its Artist. The EXIF items start at `0x5c2` and `0x8a1`. The
reference computes the same directory tracking address for the first EXIF
container and the second IFD0. Native matches the warning and visible tags.
Updating the primary Artist and Title moves the items, restores the
secondary Artist on readback and preserves all eight coded item payloads.

## 2. jpeg trailers

Complete for non-camera trailers. The cases in
[jpeg_trailers.rs](../tests/jpeg_trailers.rs) cover FotoStation and
PhotoMechanic soft edits and no-op padding rules, little-endian and big-endian
AFCP offset recovery, empty IPTC retention in AFCP and FotoStation, whole-group
removal (`-Trailer:All=` on JPEG and TIFF, including odd-strip padding), stacked
MIE/AFCP and OnePlus/AFCP layouts, Vivo `HDRImage` and `JSONInfo`, Samsung
`QDIO` audio offset relocation and trailer tags, TIFF reads that stop at a Vivo
or OnePlus footer, and the unknown-data scan boundary. ID3 inside MIE `Meta`
waits for Milestone 4, and camera-specific trailers (`CanonVRD`, `Insta360`,
`NikonApp`) remain paused in [paused camera work](#5-paused-camera-work).

## 3. tiff precedence

Complete. Verified against ExifTool 13.64 in
[TIFF integration tests](../tests/tiff.rs):

- The two-page [TIFF fixture](../tests/data/tiff-metadata-precedence.tif)
  verifies both XMP packets and four IPTC copies in native TIFF tags and
  Photoshop resources (with XML declaration preservation), plus seven
  byte-for-byte replace, add and delete edits preserving both image strips.
- The [multiple-resource fixture](../tests/data/tiff-multiple-iptc-resources.tif)
  verifies two Photoshop IPTC resources in one IFD with independent numbering
  and byte-for-byte rewrites, plus leaving absent deletes unchanged.
- IRB-only IPTC in `IFD0`, `IFD1`-only IPTC/XMP creation in `IFD0` and
  unqualified `Artist` routing, 3-page + nested `SubIFD`s (`IFD0` -> `SubIFD`,
  `IFD1`, `IFD2` -> `SubIFD`), multi-IFD `0x8773` `ICC_Profile` read/write/delete,
  Photoshop IRB `0x0424` XMP read/write/delete, XMP `Avoid`/`PRIORITY` rules,
  and combined multi-page TIFF + `MIE` / shifted `AFCP` + `FotoStation` trailers
  all match ExifTool 13.64 byte for byte.

## 4. finish the remaining non-camera work

- Complete the non-camera writable and creatable formats in
  [milestone 4](README.md#milestones). This includes generic QuickTime/MP4
  tracks and timed metadata, other legacy formats and applicable
  sidecars.
  ID3 blocks in an MIE `Meta` group wait for the ID3 reader that audio
  formats need; MIE trailers keep them as they are.
  Cover the reference's remaining write, copy and creation recipes and use
  its per-format completion gate.
- SEAL signatures (`XMP::SEAL`) are read in no format yet. PDF skips the
  SEAL comments after `startxref` (`src/formats/pdf/mod.rs`); add them with
  the SEAL table for every carrier at once.
- AES-encrypted PDF strings and streams are written with an IV derived from
  the key and the data, not the reference's random IV, so outputs stay
  deterministic. Their size and decrypted content match the reference; the
  ciphertext cannot.

## 5. paused camera work

Keep the milestone 3 checkpoint for RAW and MakerNotes. This pause also
covers camera-specific work listed under other milestones, including DJI
thermal APP data, Insta360 and NikonApp trailers, Canon VRD, Sony PMP
buffering and camera-derived composite gaps in fixtures such as BPG.

### writes that differ from the reference

| Item | Where | Why it waited | Done when |
| --- | --- | --- | --- |
| EXIF that grows or shrinks is refused when EXIF has a maker note and a trailer follows | `src/formats/jpeg/write.rs` | The reference moves maker-note previews in trailers | Compare a rewrite that moves a trailer-backed preview. The separate `Canon.jpg` copy case now matches byte for byte. |
| Sigma X3F writes are refused | `src/formats/x3f.rs`, `src/makernotes/mod.rs` | The DP2 rewrite moves the embedded JPEG, footer entries and the preview outside the Sigma MakerNote itself. SD9 and SD10 have no writable EXIF-bearing JPEG | Match Artist, XMP and IPTC edits on `SigmaDP2.x3f`, check that sensor sections and JPEG scan bytes are unchanged, add the carrier matrix, and exercise the unchanged SD10 |
| Canon CR3 writes are refused | `src/formats/raster.rs` | CR3 is read as a read-only format; writing rewrites the CMT boxes inside the QuickTime structure | An EXIF edit on `CanonRaw.cr3` matches the reference |
| Canon CRW writes are refused | `src/formats/raster.rs` | CRW is read as a read-only format; the reference's `WriteCRW` rewrites the CIFF heap | An edit on `CanonRaw.crw` matches the reference |
| Minolta MRW writes are refused | `src/formats/raster.rs` | MRW is read as a read-only format; the reference's `WriteMRW` rewrites the TTW TIFF and the segment list | An EXIF edit on `Minolta.mrw` matches the reference |
| FujiFilm RAF writes are refused | `src/formats/raster.rs` | RAF is read as a read-only format; the reference's `WriteRAF` rewrites the JPEG preview and the header offsets | An EXIF edit on `FujiFilm.raf` matches the reference |
| Panasonic RW2 and RWL writes are refused | `src/formats/tiff.rs` `rewrite` | The `IIU` header, the fixed raw data offset and the full EXIF in JpgFromRaw need `WriteJpgFromRaw` and `PatchRawDataOffset` | An IFD0 edit on `Panasonic.rw2` matches the reference |
| DNG private data other than Adobe maker notes is refused | `src/exif/write.rs:104` | Original RAW data and other records may point into the file | A DNG with `CRW `, `MRW ` or `SR2 ` records matches an edit |

### shared camera tag coverage

- **Composites**: of the maker-note composites only Nikon's AutoFocus and
  LensSpec exist; LensID and Canon's are camera work. The derived optics
  composites are built, but take their inputs only from EXIF and XMP, so
  values the reference reads from maker notes, APP12 or CIFF (an ISO,
  FocusDistance or ExposureTime only there) still differ.
- **Canon maker notes of newer bodies**: on `CanonRaw.cr3` (EOS M50) the
  AFInfo2 sizes and positions, the creative filters, CanonCustom2
  functions, ImageUniqueID, BatteryType trimming, PictureStyle and TimeZone
  prints, and the EXIF LensInfo print differ; `CR3_DEFERRED` in
  [jpeg_suite.py](../conformance/jpeg_suite.py) lists them. Remove each
  from the list as it is fixed.
- **CR3 movie structure.** The movie header, tracks, Canon timed metadata
  (CTMD), PRVW and `mdat` share milestone 4 QuickTime infrastructure and
  stay paused with CR3 (`src/formats/cr3.rs`).
- **CanonVRD**: of a CRW's VRD trailer only the XMP block is read; the
  Digital Photo Professional edit data is not decoded
  (`src/formats/crw.rs` `vrd`).

## 6. native RAW conformance

The 34 captures in the [native RAW manifest](native-raw.tsv) are deferred.
The upstream RAW fixture checks are the saved milestone 3 checkpoint.
The native set includes Olympus ORF, which has no upstream fixture, and
a `moto g8plus` sample with a `.dng` extension that the reference detects as
JPEG.

When this resumes, use the pinned files to capture grouped numeric and display
metadata and available previews against ExifTool. Keep the originals immutable
and use disposable copies and payload checks for carriers with write support.
Record parity and remaining gaps per format and variant.
