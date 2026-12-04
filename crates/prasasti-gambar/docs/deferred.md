# deferred work

Work deferred at the milestone 2 and milestone 3 checkpoints, kept here so
it can be picked up without the conversation that produced it. Each item names where it
lives, why it waited, and how to know it is done. Code-level limits also carry
a `shortcut:` comment at the named line; `grep -rn "shortcut:" src` lists them.

The milestone plan stays in [the plan](README.md) and
[the handoff](handoff.md).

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

## 1. writes that differ from the reference

These change user-visible output or refuse a file the reference writes. Do
them first.

| Item | Where | Why it waited | Done when |
| --- | --- | --- | --- |
| IPTC times without an offset are written as UTC; the reference uses the local zone | `src/iptc/write.rs:89` | Output must stay deterministic in tests. Needs a time-zone option (default local, tests pin it) | An IPTC time edit matches the reference with `TZ` set to a non-UTC zone |
| EXIF that grows or shrinks is refused when EXIF has a maker note and a trailer follows | `src/formats/jpeg/write.rs` | The reference moves maker-note previews in trailers | Compare a rewrite that moves a trailer-backed preview. The separate `Canon.jpg` copy case now matches byte for byte. |
| Edits that would move MPF images in a trailer are refused | `src/formats/jpeg/write.rs:465` | MPF offsets are never rewritten | MPF offsets are repaired and an IPTC edit on `ExifTool.jpg` matches |
| A name that EXIF or IPTC also writes is not edited in XMP too | `src/formats/jpeg/write.rs:109` | The reference's tag-routing table for shared names is not ported | `-Title`-style edits on a file with the name in several families match |
| A name present in several XMP namespaces is edited only in the first | `src/xmp/write.rs:46` | Same routing table | A fixture with the name in two namespaces matches |
| Clearing all EXIF in a TIFF is refused | `src/exif/write.rs:90` | IFD0 is the image; the reference keeps the image tags | `-EXIF:All=` on `ExifTool.tif` matches |
| Sigma X3F writes are refused | `src/formats/x3f.rs`, `src/makernotes/mod.rs` | The DP2 rewrite moves the embedded JPEG, footer entries and the preview outside the Sigma MakerNote itself. SD9 and SD10 have no writable EXIF-bearing JPEG | Match Artist, XMP and IPTC edits on `SigmaDP2.x3f`, check that sensor sections and JPEG scan bytes are unchanged, add the carrier matrix, and exercise the unchanged SD10 |
| Canon CR3 writes are refused | `src/formats/raster.rs` | CR3 is read as a read-only format; writing rewrites the CMT boxes inside the QuickTime structure | An EXIF edit on `CanonRaw.cr3` matches the reference |
| Canon CRW writes are refused | `src/formats/raster.rs` | CRW is read as a read-only format; the reference's `WriteCRW` rewrites the CIFF heap | An edit on `CanonRaw.crw` matches the reference |
| Minolta MRW writes are refused | `src/formats/raster.rs` | MRW is read as a read-only format; the reference's `WriteMRW` rewrites the TTW TIFF and the segment list | An EXIF edit on `Minolta.mrw` matches the reference |
| FujiFilm RAF writes are refused | `src/formats/raster.rs` | RAF is read as a read-only format; the reference's `WriteRAF` rewrites the JPEG preview and the header offsets | An EXIF edit on `FujiFilm.raf` matches the reference |
| Panasonic RW2 and RWL writes are refused | `src/formats/tiff.rs` `rewrite` | The `IIU` header, the fixed raw data offset and the full EXIF in JpgFromRaw need `WriteJpgFromRaw` and `PatchRawDataOffset` | An IFD0 edit on `Panasonic.rw2` matches the reference |
| DNG private data other than Adobe maker notes is refused | `src/exif/write.rs:104` | Original RAW data and other records may point into the file | A DNG with `CRW `, `MRW ` or `SR2 ` records matches an edit |
| XMP properties with the wrong case or list type are not repaired before an edit | `src/xmp/write.rs` `apply_one` | Needs the reference's path fix-up in `WriteXMP` and a warning channel from `xmp::apply` | `-XMP:Creator=` on `DNG.dng` (written as `dc:Creator`) matches, with its minor warning |
| Multiple EXIF segments, duplicate PNG/WebP/FLIF/GIF metadata chunks, GIF XMP with NUL | `src/formats/jpeg/write.rs:280`, `png.rs:1081`, `webp.rs:337`, `flif.rs:262`, `gif.rs:316`, `gif.rs:400` | Refused for safety; the reference behaviour is unverified | A fixture per case shows what the reference does, then match or keep refusing with a matching case |

## 2. shared tag coverage

Recorded separately from the milestone 2 gate.

- **IPTC**
  - Character sets: `CodedCharacterSet` is ignored and text decodes as UTF-8
    or Latin-1 (`src/iptc/mod.rs:82`).
  - Unknown datasets are skipped, also with `unknown_tags`
    (`src/iptc/mod.rs:160`).
  - List add/remove, explicit `IPTCDigest` updates and inverse print
    conversions on write.
- **ICC**
  - Structured `chrm`, `cicp`, `clrt` and `meta` elements and unknown tags
    are not decoded (`src/icc/mod.rs:542`).
  - Writers replace whole profiles only.
- **XMP**
  - Perl-code value and print conversions without a port keep the raw value
    (`src/xmp/mod.rs:59`).
  - Unknown fields of known structures are named from the field
    (`src/xmp/mod.rs:658`).
  - `rdf:datatype` base64 values stay text (`src/xmp/mod.rs:677`).
  - `XMP-exifEX:LensSpecification` keeps its fractions; it joins the list
    before `ConvertRationalList`.
  - Namespace URIs that differ only by version are not matched
    (`src/xmp/parse.rs:209`).
  - `rdf:nodeID` blank nodes are read in place (`src/xmp/parse.rs:441`).
  - The literal-resource warning is not emitted (`src/xmp/write.rs:1255`).
  - Structure edits are not supported.
  - Comparison gaps: `XMP2.xmp`, `XMP3.xmp`, `XMP5.xmp`, `XMP9.xmp`, PLUS
    `MediaSummaryCode`.
- **EXIF text**: JIS-encoded `UserComment` and unknown text headers keep
  the raw value (`src/exif/interpret.rs` `comment`).
- **Composites**: of the maker-note composites only Nikon's AutoFocus and
  LensSpec exist; LensID, Canon's and the derived optics composites
  (FOV, CircleOfConfusion, DOF and others) are excluded by the RAW cases.
- **Canon maker notes of newer bodies**: on `CanonRaw.cr3` (EOS M50) the
  AFInfo2 sizes and positions, the creative filters, CanonCustom2
  functions, ImageUniqueID, BatteryType trimming, PictureStyle and TimeZone
  prints, and the EXIF LensInfo print differ; `CR3_DEFERRED` in
  [jpeg_suite.py](../conformance/jpeg_suite.py) lists them. Remove each
  from the list as it is fixed.
- **CR3 movie structure**: the movie header, tracks, Canon timed metadata
  (CTMD), PRVW and `mdat` are milestone 4 QuickTime work
  (`src/formats/cr3.rs`).
- **CanonVRD**: of a CRW's VRD trailer only the XMP block is read; the
  Digital Photo Professional edit data is not decoded
  (`src/formats/crw.rs` `vrd`).
- **Photoshop resources**: embedded ICC, EXIF and XMP resources are not decoded
  (`src/photoshop/resource.rs:199`).
- **TIFF and precedence**: more IPTC and XMP precedence combinations.
  IFDs after IFD1 are numbered IFD2, IFD3 and so on as the reference does.
- **TIFF trailers**: unknown data after the TIFF structure is copied, but
  trailers the reference identifies there (AFCP and others) are not rewritten
  (`src/formats/tiff.rs` `copy_trailer`).

## 3. carrier variant depth

The `matrix-*` cases cover create, replace, delete and no-op per family. These
are further layouts, each needing a fixture.

| Carrier | Open variants |
| --- | --- |
| JPEG | More Google trailer semantics, remaining vendor trailers, MIE and Canon VRD trailer contents (only their boundaries are found), trailers without a recognized boundary stop the scan (`src/formats/jpeg/trailer.rs:44`), partly valid chunk sets (`src/formats/jpeg/mod.rs:543`), images outside the file or over the budget (`src/formats/jpeg/mod.rs:460`) |
| TIFF | More IFD layouts and relocations |
| PNG and APNG | Raw Photoshop resources, more APNG frame layouts |
| GIF | More animation layouts, duplicate application extensions |
| WebP | Broader animation and ICC cases |
| JPEG 2000 | Fragmented JPX is read-only, more JP2-family variants |
| JPEG XL | More boxed layouts |
| HEIF and AVIF | Multiple primary relationships, more compressed and HDR variants; SlimHEIF is rebuilt in memory up to the rewrite budget (`src/formats/heif/mini.rs:412`) |
| Sidecars | More copy cases, ExifTool-exported XML tag mappings, SVG JUMBF subdirectories |
| FLIF, JNG/MNG, JXR | Animated and duplicate-metadata variants, more JXR bit depths and multi-image layouts |

## 4. read-only formats

| Format | Open | Where |
| --- | --- | --- |
| FPX and compound documents | FlashPix image property sets, Word tables, FLA contents, embedded-document numbering | `src/formats/fpx.rs:356` |
| FPX and compound documents | Single-byte code pages other than UTF-8/16 decode as Latin-1, right only for ASCII; port the reference's charset maps | `src/formats/fpx.rs:483` |
| PICT | The opcode walk the reference runs only with its Unknown option (QuickTime JPEG preview) | `src/formats/pict.rs:54` |
| QTIF | Child atoms after the 86-byte description (`colr`, `pasp`, `gama`, `fiel`) | `src/formats/qtif.rs:95` |
| PMP | The whole file is buffered within the metadata budget | `src/formats/pmp.rs:33` |
| OpenEXR | Multipart subdocuments, some print conversions | `src/formats/openexr.rs` |
| XISF | Structured read projection | `src/formats/raster.rs` |
| BPG | Some photographic composites | `src/formats/raster.rs` |
| WPG, PSP, BMP, ICO | Fixtures for WPG version 2, more PSP versions and aliases, more BMP profiles and multi-icon files | |

## 5. harness and tooling

- `crates/metagambar/conformance` has no Ruff configuration, so
  `ruff format` uses 88 columns there while the rest of the repository uses
  120. Add a config if the wider style is wanted.
- The Brotli cases need `PERL5LIB` pointing at
  `sandbox/metagambar-perl/lib/perl5/darwin-thread-multi-2level`.
- The XMP catalog generator was never checked in. Regenerating
  `src/xmp/catalog.rs` needs a new generator; the milestone 3 tag-table
  generator should cover XMP too.


## 6. native RAW conformance

The 34 captures in the [native RAW manifest](native-raw.tsv) are deferred.
The upstream RAW fixture checks are the current milestone 3 checkpoint.
The native set includes Olympus ORF, which has no upstream fixture, and
a `moto g8plus` sample with a `.dng` extension that the reference detects as
JPEG.

When this resumes, use the pinned files to capture grouped numeric and display
metadata and available previews against ExifTool. Keep the originals immutable
and use disposable copies and payload checks for carriers with write support.
Record parity and remaining gaps per format and variant.
