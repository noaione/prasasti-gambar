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

Continue with the unresolved carrier variants and sidecar cases.
Metadata edits on APNG partial frames, interlaced GIF87a with a local
palette, and GIF animation with
interleaved text and MIDI extensions match ExifTool byte for byte. GIF
JUMBF reads and removal now cover GIF, PNG and WebP. SVG nested JUMBF reads
are also covered. WebP now has a mixed lossy/lossless animation fixture
with transparency and ICC edits. Contiguous JPF and JPH edits, single-page
JPM edits, and fragmented JPX reads and refusal are verified. Boxed JPEG XL
edits now match for extended-size and end-of-file codestream boxes.
Separate AVIF EXIF and XMP items now yield secondary subdocuments. The
compressed-XMP fixture compares the rewritten extent after decompression
and preserves all eight coded image items. HEIC and AVIF fixtures also
cover image extents, auxiliary alpha properties and thumbnail associations.
JNG with alpha and mixed PNG/JNG MNG frames also match. The JPEG XR suite
now covers 16-bit grayscale HDP and floating-point RGB WDP with an
odd-length codestream. Animated FLIF coverage includes interlaced RGBA and
non-interlaced 16-bit grayscale.
WPG v2 signed coordinates, PSP v3 and suffix aliases, BMP V5 linked and
embedded profiles, and ICO with multiple images now have regression cases.
Work through the full table. Use the
[ExifTool 13.64 format inventory](exiftool-13.64-formats.tsv) and the
[carrier handoff](handoff.md#still-image-carrier-coverage) to find aliases
with distinct layouts and reference policies.

| Carrier | Required coverage |
| --- | --- |
| PNG and APNG | Further frame and chunk layouts beyond the verified partial frames with split frame data and late text. |
| GIF | More animation layouts and additional metadata placement across frames and extensions. |
| WebP | Further animation and ICC layouts beyond the verified mixed, transparent frames. |
| JPEG 2000 | Additional JP2-family layouts and aliases, including further JPM page and reference layouts. Contiguous JPF/JPH edits and single-page JPM edits preserve the codestream. Fragmented JPX reads and write refusal, including edits that would otherwise be no-ops, match. |
| JPEG XL | Further boxed layouts and metadata placement beyond the verified contiguous, split, extended-size and end-of-file codestream layouts. |
| HEIF and AVIF | Further primary-item relationships and additional compressed and HDR layouts. A 10-bit PQ AVIF verifies pixel aspect ratio, signed clean aperture offsets, and preservation of the coded image and alpha. Separate primary and secondary EXIF and XMP items match, including the tracked directory collision and relocation case. SlimHEIF XMP rewrites match byte for byte above the metadata budget. Header orientation edits match ExifTool and preserve compressed EXIF and XMP. |
| JPEG aliases | Generic aliases with distinct payload or metadata layouts. Camera-specific aliases are part of the paused work. |
| TIFF | More IFD layouts and relocations. Tag precedence and TIFF trailer follow-ups are tracked in stage 3. |
| Sidecars | More copy cases and exported XML layouts and rewrites. ExifTool's detailed XML export preserves EXIF, IPTC, XMP, and XML-specific groups on read. SVG exposes the raw manifest and nested JUMBF tags. |
| FLIF, JNG/MNG, JXR | Further animation and metadata layouts and remaining JPEG XR bit depths and multi-image layouts. |
| WPG, PSP, BMP, ICO | Further record, profile and image layouts beyond the verified WPG v2, legacy PSP aliases, BMP V5 profiles and multi-size ICO fixtures. |
| BPG | Verify the remaining composites that can be built from shared EXIF or XMP tags. Camera-specific inputs remain paused. |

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

The two-page [TIFF fixture](../tests/data/tiff-metadata-precedence.tif)
verifies both XMP packets and four IPTC copies in native TIFF tags and
Photoshop resources. Default reads prefer main IPTC and the last matching
XMP value. Seven replace, add and delete edits match ExifTool byte for byte
and preserve both image strips. The XMP edit also covers an original
packet that starts with an XML declaration.
The [multiple-resource fixture](../tests/data/tiff-multiple-iptc-resources.tif)
verifies that two Photoshop IPTC resources in one IFD keep separate group
numbers and both receive edits. Add, replace, copy and delete match byte
for byte.
Deleting an absent tag leaves the file unchanged.
Stacking shifted AFCP and FotoStation trailers after the two-page TIFF
verifies that one edit reaches all six IPTC copies and both XMP packets.
The shifted offsets are repaired and the rewritten TIFF matches byte
for byte.

Match which IPTC and XMP tags ExifTool exposes and edits when the same
metadata appears in multiple TIFF directories or carriers. Check default
selection and explicit groups, duplicates, numeric and display values, and
readback after edits. IFDs after IFD1 already use the reference's numbering.

Use the completed JPEG trailer cases to cover applicable TIFF trailers and
stacked layouts. AFCP offsets and AFCP and FotoStation IPTC edits already
match in standalone and stacked cases.

## 4. finish the remaining non-camera work

- Complete the non-camera writable and creatable formats in
  [milestone 4](README.md#milestones). This includes generic QuickTime/MP4
  tracks and timed metadata, PDF, PostScript/EPS, PSD, InDesign, standalone
  MIE and Meta Image Format, other legacy formats and applicable sidecars.
  ID3 blocks in an MIE `Meta` group wait for the ID3 reader that audio
  formats need; MIE trailers keep them as they are.
  Cover the reference's remaining write, copy and creation recipes and use
  its per-format completion gate.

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
