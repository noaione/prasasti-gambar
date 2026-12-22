# required closeout work

[The handoff](handoff.md#where-to-pick-up) gives the current starting point.
The image and document work in the non-camera closeout is complete. Every
in-scope item and every new in-scope variant found while testing is required.
The stages below record that work and the remaining limits.

Keep implementation and fixture gaps in the active stage until they are
resolved. If a fixture is missing, find a suitable upstream sample or build a
spec-backed one. If an external blocker remains, record the exact variant,
reproduction and dependency, and continue any unblocked work in that stage.
Milestone 3 camera work has resumed; its progress is tracked in
[native RAW conformance](#6-native-raw-conformance).

## how to verify any item

1. Add a case that shows the gap: a `scenario_read` or `scenario_edit` in
   [jpeg_suite.py](../conformance/jpeg_suite.py), or a `matrix-*` row with a
   `setup` step when the upstream fixture lacks the metadata. Use a Rust test
   with a small file in `tests/data` when no upstream fixture exists, pinned to
   values the reference printed for that file.
2. Run `cargo build -p prasasti-gambar --example jpeg_conformance` and
   `python3 crates/prasasti-gambar/conformance/jpeg_suite.py --case <id>`.
3. Fix until it matches, then run the whole suite, `cargo test -p prasasti-gambar`,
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
  `XMP.xmp`) match ExifTool byte for byte across `tests/all/still_images.rs`,
  `tests/all/tiff.rs`, `tests/all/jpeg.rs` and `tests/all/sidecar.rs`.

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
[jpeg_trailers.rs](../tests/all/jpeg_trailers.rs) cover FotoStation and
PhotoMechanic soft edits and no-op padding rules, little-endian and big-endian
AFCP offset recovery, empty IPTC retention in AFCP and FotoStation, whole-group
removal (`-Trailer:All=` on JPEG and TIFF, including odd-strip padding), stacked
MIE/AFCP and OnePlus/AFCP layouts, Vivo `HDRImage` and `JSONInfo`, Samsung
`QDIO` audio offset relocation and trailer tags, TIFF reads that stop at a Vivo
or OnePlus footer, and the unknown-data scan boundary. ID3 inside MIE `Meta`
waits for an audio metadata reader, and camera-specific trailers (`Insta360`,
`NikonApp`) remain paused in [paused camera work](#5-paused-camera-work).

## 3. tiff precedence

Complete. Verified against ExifTool 13.64 in
[TIFF integration tests](../tests/all/tiff.rs):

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

All 20 applicable extensions in the [milestone 4 inventory](milestone-4-5-formats.md#milestone-4)
have tested behavior. MSF3 reads image items and picture-track headers, and
matches ExifTool 13.64's refusal to edit. The shared SEAL reader covers the
supported image and document carriers, including comments after PDF `startxref`.

The following limits remain documented for future work:

- Generic QuickTime/MP4 video and audio tracks and timed metadata are outside
  the image and document inventory. ID3 blocks in MIE `Meta` wait for an
  audio metadata reader. MIE trailers preserve those blocks.
- SEAL group deletion remains open.
- AES-encrypted PDF strings and streams are written with an IV derived from
  the key and the data, not the reference's random IV, so outputs stay
  deterministic. Their size and decrypted content match the reference; the
  ciphertext cannot.

## 5. paused camera work

Keep the milestone 3 checkpoint for RAW and MakerNotes. This pause also
covers camera-specific work listed under other milestones, including DJI
thermal APP data, Insta360 and NikonApp trailers, Canon VRD writes, Sony PMP
buffering and camera-derived composite gaps in fixtures such as BPG.

### reads that differ from the reference

| Item | Where | Why | Upgrade when |
| --- | --- | --- | --- |
| FLIR GainDeadMapImage, CoarseMapImage and PaintImage hold the image bytes | `src/makernotes/flir/mod.rs` `image` | The reference's RawConv returns a reference to a reference, so it prints a Perl address (`REF(0x...)`) that changes on every run | ExifTool fixes the RawConv; `flir-fff-*` exclude `FLIR:PaintImage` until then |

### writes that differ from the reference

| Item | Where | Why it waited | Done when |
| --- | --- | --- | --- |
| EXIF that grows or shrinks is refused when EXIF has a maker note and a trailer follows | `src/formats/jpeg/write.rs` | The reference moves maker-note previews in trailers | Compare a rewrite that moves a trailer-backed preview. The separate `Canon.jpg` copy case now matches byte for byte. |
| Some embedded maker notes are refused: nested directories with their own offsets, previews kept outside the note, and offsets the reader cannot settle | `src/makernotes/mod.rs` `relocate_checked` | ExifTool rebuilds these notes with per-maker writers. It also compacts others, which we move whole instead | `Artist` edits on `OlympusE1`, `Pentax`, `Casio2`, `NikonD2Hs`, `Ricoh2`, `GE` and `GoPro` `.jpg` match the reference |
| Sigma X3F writes are refused | `src/formats/x3f.rs`, `src/makernotes/mod.rs` | The DP2 rewrite moves the embedded JPEG, footer entries and the preview outside the Sigma MakerNote itself. SD9 and SD10 have no writable EXIF-bearing JPEG | Match Artist, XMP and IPTC edits on `SigmaDP2.x3f`, check that sensor sections and JPEG scan bytes are unchanged, add the carrier matrix, and exercise the unchanged SD10 |
| Canon CR3 writes are refused | `src/formats/raster.rs` | CR3 is read as a read-only format; writing rewrites the CMT boxes inside the QuickTime structure | An EXIF edit on `CanonRaw.cr3` matches the reference |
| Canon CRW writes are refused | `src/formats/raster.rs` | CRW is read as a read-only format; the reference's `WriteCRW` rewrites the CIFF heap | An edit on `CanonRaw.crw` matches the reference |
| MRW camera-setting segments | `src/formats/mrw.rs` | The TTW writer preserves PRD, WBG and RIF byte for byte | Verify edits to the writable MinoltaRaw settings in these segments |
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
  creative filters (FilterInfo) and the CanonCustom2 functions are not
  read, as both need their own processors; `CR3_DEFERRED` in
  [jpeg_suite.py](../conformance/jpeg_suite.py) lists them. Remove each
  from the list as it is fixed.
- **CR3 movie structure.** The movie header, tracks, Canon timed metadata
  (CTMD), PRVW and `mdat` stay paused with CR3 (`src/formats/cr3.rs`).
- **CanonVRD**: VRD and DR4 files and the CRW trailer read in full
  (`src/makernotes/canonvrd`), as do CanonVRD trailers in JPEG, PSD and
  TIFF-based files and MIE `Canon` groups. VRD/DR4 writes and creation are
  refused, and trailer edits copy the record unchanged. The
  IHL_EXIF block is listed only with unknown tags; the reference reads it
  as a sub-document with ExtractEmbedded.

## 6. native RAW conformance

Milestone 3 is active again. `jpeg_suite.py --with-native-raw` compares
grouped numeric and display reads of the 34 captures in the
[native RAW manifest](native-raw.tsv) against ExifTool 13.64
(`native-raw-<stem>-<ext>-{numeric,display}` cases). Per-case exclusions live
in `NATIVE_RAW_DEFERRED` and should only list items blocked on other work.

The full run matched 60 of 68 grouped reads. The binary cases for CinemaDNG, Nikon NRW, Canon 1D
RAW and Kodak DCR match, along with the `native-raw-7795-mrw-artist` write.

| File | Status | Remaining gaps |
| --- | --- | --- |
| `1116.x3f`, `1230.cr2`, `1582.arw`, `1799.orf`, `2073.crw`, `2282.raw`, `2465.tif`, `2680.erf`, `2726.raf`, `2811.rwl`, `2851.3fr`, `2857.ori`, `2908.gpr`, `3221.sr2`, `3255.arq`, `3978.dng`, `5227.nef`, `7010.rw2`, `8010.iiq` | match | none |
| `7317.dng` | match | grouped reads and `native-raw-7317-dng-linearization` binary digest match |
| `7795.mrw` | match | none |
| `1958.tif` | match | grouped reads and three extracted Canon tables match |
| `2102.cr2` | match | none |
| `2239.pef` | match | none |
| `3381.nrw` | match | grouped reads and both extracted image payloads match |
| `2338.kdc`, `1347.dcr` | match | grouped reads and the DCR `ImageExpansionTable` digest match |
| `3918.raf` | match | none |
| `1351.srf` | match | SRF0 to SRF6, with SRF1 and SRF2 on decrypted; SRF6's EXIF tags keep IFD0's priority |
| `3668.srw` | match | grouped reads and the `PreviewImage`/`ThumbnailImage` digests match |
| `3196.mos` | 113 missing | Leaf tables; Composite:LightValue now matches |
| `1640.fff` | 215 missing | Hasselblad PLIST XML (`PLIST:XML`), which needs a PLIST reader; the truncated HasselbladXML value is skipped with the reference's minor warning |
| `4659.cr3`, `8964.cr3` | ~280 missing | CR3 QuickTime movie and track groups (the CTMD Track4 maker notes, and so Composite WB_RGGBLevels, RedBalance and BlueBalance), AvgBitrate, Rotation, and the CanonCustom2 functions (tag 0x0099, which needs a ProcessCanonCustom2 reader); every MakerNotes:Canon tag matches |

The maker-note generator translates plain Perl arithmetic on `$val`
(`+ - * / **`, comparisons, `and`, `? :`, exp/log/abs/int) into Rust
expressions (`arithmetic` in [gen_makernotes.py](../tools/gen_makernotes.py)),
and print conversions built from them (`print_text`: `sprintf` with one
`%d`/`%f`/`%x` field, `$val`, literals, PrintExposureTime and PrintFNumber,
inside an optional `cond ? a : b`, several fields allowed), Perl's integer
operators (`>> << & |`), and RawConv filters of the form `cond ? $val : undef`.
Conditions may test the members a note stores (`$$self{Ver9401} =~ /^(185)/`,
`($$self{FlashFired} & 1) != 1`, `defined $$self{LensModel}`; text members
are kept as text) and IFD0 Software. A table's `PRIORITY` applies to its
tags, and a binary table Hook `$varSize += N if <camera name test>` shifts
the offsets of the tags after it. Hooks on `CanonFirm` (FindFirmVer's
firmware lookup, not ported) and on Nikon `FirmwareVersion` comparisons
still skip their tag. A print conversion is dropped when the value
conversion before it is not translated (an anonymous sub, such as the A700
byte-swapped LensSpec), so the tag keeps its raw value rather than a print
of the wrong input. Sony LensSpec and LensSpecFeatures use ports of
ConvLensSpec and PrintLensSpec. A BITMASK print over a list counts bits
across its words with the tag's BitsPerWord, as DecodeBits does. Negated
data tests (`$$valPt !~ /^[\x05\xff]/`) translate, which opens Sony Tag9402
and several Canon tables. Sony Shutter, SequenceNumber, PixelShiftInfo and
WBShiftAB_GM_Precise print as the reference; an OTHER print port applies to
any value kind. Binary-table subdirectories marked Unknown (Sony
MeterInfo) are skipped as IFD ones already were; the reference reads them
only with `-u`. ARW and SR2 files read the SR2Private IFD at IFD0's
DNGPrivateData and the SR2SubIFD it locates, decrypted with a port of the
reference's Decrypt; a SubIFD list with MaxSubdirs reads each directory
under a numbered group (`SR2DataIFD`, `SR2DataIFD1`, ...). A streamed TIFF
loads outside ranges in up to four rounds, since each SR2 step learns its
range from the last. A RawConv that stores the value and then filters it
(`$$self{LensMount} = $val; $$self{Model} =~ /^DSC-/ ? undef : $val`)
stores before the test; filter tests may read stored members, camera names
and `or`. The translators have unit checks in
[tools/test_gen_makernotes.py](../tools/test_gen_makernotes.py)
(`python -m unittest test_gen_makernotes` from `tools/`). Maker-note
16-bit rationals round to 7 digits as GetRational32u does. Sony
TiffMeteringImage from FocusInfo is the reference's 16-bit TIFF (a port of
MakeTiffHeader); AFInfo's 44x30 image stays raw, which is what the
reference's placeholder counts without `-b` (its `-b` TIFF is a shortcut).
The Sony FocusDistance2 composite is built.

Files read as TIFF are retyped from their content as the reference does:
SetARW (a Sony IFD0 with SubfileType 1, JPEG compression and SubIFDs, which
names ARQ files ARW) and IdentifyRawFile (a Compression value that names
ARW, SRW, KDC, NEF, DCR or PEF).

A streamed TIFF file now loads the byte ranges its maker note points to
outside the note and reads the tags again, so out-of-note thumbnails and
data dumps are kept. The Olympus `LensType` composite (Panasonic
`LensTypeMake`/`LensTypeModel`) is still open: the Panasonic make condition
and model RawConv are not translated yet. PanasonicRaw `CameraIFD` (0x0120) is not read yet; no capture has one, but
the reference table is in scope. Writes of ORF, DCP, Panasonic `RAW` and
Canon 1D RAW are refused because the TIFF writer emits a plain TIFF header.
