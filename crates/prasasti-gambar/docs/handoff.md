# implementation handoff

## where to pick up

The non-camera stages are complete for the image and document formats in the
[milestone 4 inventory](milestone-4-5-formats.md#milestone-4). Milestone 3
camera work has resumed: start from
[native RAW conformance](deferred.md#6-native-raw-conformance), which lists
the per-file state, and the milestone 3 status below. The
[required closeout list](deferred.md#1-format-variants) records the checks
for each stage.

The CinemaDNG sample `7317.dng` matches ExifTool 13.64 in both grouped
reads and in `native-raw-7317-dng-linearization`. The latter checks the
SHA-256 of the 20,799-byte decimal linearization table.
The `native-raw-7795-mrw-{numeric,display}` cases match the
Minolta MakerNote's PrintIM version and the PRD-derived image size.
Both `native-raw-2102-cr2-{numeric,display}` cases match the Canon EOS 40D
MakerNote timestamp, white-balance words and picture-style settings.
Both `native-raw-3918-raf-{numeric,display}` cases match the FujiFilm X-T4
FujiIFD and RAFData tags, plus their shared white-balance composites.
Both `native-raw-2239-pef-{numeric,display}` cases match the Pentax K10D's
sensor size, raw dimensions and white-balance presets.
`reads_and_rewrites_jpeg_camera_aliases` checks THM and INSP file typing on
the pinned `Writer.jpg` fixture, matches ExifTool 13.64's Artist rewrite,
and verifies the unchanged JPEG scan and repeated assignment.
The upstream `FLIR.fpf` fixture matches grouped reads and the reference's
write refusal in `fpf-numeric`, `fpf-display` and `fpf-write-refused`.
FLIR FFF data reads through `makernotes/flir` (`fff`, a port of
ProcessFLIR): the binary records are generated as extra roots of the
`flir` vendor, and the image, text, measurement and audio records are
ported by hand. Standalone files go through `formats/flir.rs`, JPEG APP1
chunks are joined by `flir::Chunks`. `flir-{fff,seq}-{numeric,display}`
pin the synthetic files of `tools/mk_flir_fixtures.py`, and
`flir-app1-{numeric,display}` with the binary cases pin `FLIR.jpg`.
The MRW carrier matrix matches EXIF, XMP, IPTC and ICC creation, replacement
and deletion, an absent delete, and `mrw-copy-artist` on `Minolta.mrw`.
`native-raw-7795-mrw-artist` also matches the full rewrite after moving the
DiMAGE 5 preview into its MakerNote. The harness checks the sensor data and
every segment outside the edited TTW independently of the rewrite digest.
The COOLPIX P1000 capture matches both grouped reads and both extracted
payloads in `native-raw-3381-nrw-{numeric,display,thumbnailimage,otherimage}`.
The upstream `Lytro.lfp` fixture matches in `lfp-numeric`, `lfp-display`,
`lfp-json` and `lfp-write-refused`. The
`reads_lfr_alias_and_embedded_lytro_preview` test covers the LFR alias with
an added JPEG preview that ExifTool extracts byte for byte.
Both `native-raw-1958-tif-{numeric,display}` cases match the EOS-1D
capture, including its full-resolution dimensions and IPTC composite order.
The three corresponding binary cases check the tone curve table, white
balance table and tone curve matching data by SHA-256.
`native-raw-2338-kdc-{numeric,display}` and
`native-raw-1347-dcr-{numeric,display}` match KodakIFD and its textual camera
settings. `native-raw-1347-dcr-image-expansion-table` verifies the binary
digest and the empty IPTC warning.

Agents and human contributors must finish every in-scope item and new
in-scope variant they uncover. Never defer required work or ask whether to
skip a variant. Add newly found gaps to the active stage and work through
them. Record any external blocker and keep the affected item open while
continuing other work in that stage. An item closes when its reference
comparisons and applicable payload checks pass.

1. **Format variants.** Complete. In addition to the previously verified
   APNG/GIF/JUMBF/WebP/JP2/JXL/HEIF/AVIF/JNG/MNG/FLIF/JXR/WPG/PSP/BMP/ICO
   and exported XML coverage, Stage 1 closeout removed `WEBP_EXCLUDE`,
   `RASTER_EXCLUDE`, and `File:Comment` exclusions from `jpeg_suite.py`:
   `RIFF::VP8`/`VP8L` dimensions yield priority to `VP8X`, `File:Comment`
   takes `Priority => 0` across JPEG, GIF, Netpbm and J2C `CME` (with Latin and
   binary registration decoding), `jxlp` partial codestreams preserve
   non-zero 4-byte `Exif` offset prefixes on write, `.mpo` and still-image
   extension aliases match ExifTool, sidecars build EXIF/IPTC composites, and
   all ten `BPG.bpg` composites match without exclusions. Tiled and
   big-endian `MM\0*` TIFF relocations, multi-`fdAT` APNG, animated lossless
   WebP, and multi-comment GIF/J2C/JPEG cases are verified in the integration
   suite.
2. **JPEG trailers.** Complete for non-camera trailers: Google item indexing,
   MIE trailer reads and writes, soft edits, whole-group removal (`-Trailer:All=`
   on JPEG and TIFF), little-endian and shifted AFCP offsets, empty IPTC
   preservation in AFCP and FotoStation, unpadded PhotoMechanic no-op behavior,
   stacked MIE/AFCP and OnePlus/AFCP rewrites and refusals, Vivo `HDRImage`
   and `JSONInfo`, Samsung `QDIO` relocation and trailer tags, and unknown-data
   scan boundaries are verified against ExifTool 13.64. ID3 in MIE `Meta` waits
   for an audio metadata reader, and camera-specific trailers stay paused in
   Milestone 3.
3. **TIFF precedence.** Complete. All classic TIFF directory and carrier
   precedence rules match ExifTool 13.64 in `tests/all/tiff.rs`: two-page and
   3-page + nested `SubIFD` IPTC/XMP numbering and writes, `IFD0` IRB-only IPTC
   and digest creation, `IFD1`-only promotion to `IFD0` and unqualified
   `Artist` routing, multi-IFD `0x8773` `ICC_Profile` read/replace/delete and
   numbered Photoshop `0x040f` extraction, Photoshop IRB `0x0424` XMP rewriting,
   XMP `Avoid`/`PRIORITY` rules, and multi-page TIFFs stacked with MIE and
   shifted AFCP/FotoStation trailers.

4. **Remaining non-camera formats.** PDF and Illustrator, PostScript/EPS,
   Photoshop, InDesign, standalone MIE and Nikon sidecars are covered by the
   carrier tests. The two-frame MSF3 fixture matches grouped numeric and
   display reads and the reference's write refusal. An empty edit preserves
   the sequence byte for byte. SEAL metadata reads match the reference across
   JPEG APP8 and APP9, TIFF, XMP, PNG, WebP, AVIF, Netpbm and PDF.

At Stage 4 closeout, the full differential suite matched 620 cases, including
Brotli and the MSF3 read and refusal cases. All 286 crate tests, five harness
unit tests, Clippy, Ruff and Pyrefly passed.

## milestone 5 complete

All 15 applicable extensions have readers and differential cases. The
extension inventory records the revised scope, including the exclusions for
DjVu and property-list sidecars. The differential suite checks the upstream
DICOM image and synthetic fixtures for preamble-free
ACR-NEMA, implicit little endian, explicit big endian and deflated DICOM.
The fixtures also cover an undefined-length sequence, binary extraction and
write refusal. Regenerate the pinned tag and UID tables with
`tools/gen_dicom.pl` and the synthetic fixtures with `tools/mk_dicom_fixtures.py`.

Workflow gate completion covers:

- **Composites & geolocation enrichment.** Removed the last `DEFERRED` list
  from `jpeg_suite.py`, preserved unreduced XMP `Rational` raw fractions
  alongside float conversions, aligned XMP/XML composite fallbacks
  (`Aperture`, `ShutterSpeed`, `ImageSize`, case-exact `ISO` for `LightValue`),
  and added ExifTool `LensID-2` fallback and pure-Rust `Geolocation.dat`
  (v1.02/v1.03) city enrichment (`ReadOptions::geolocation_database`).
- **Selection & precedence.** Aligned `Metadata::get` tie-breaking with
  ExifTool's `FoundTag` `supersedes` rule, added location and document-path
  filters on `TagSelector`, and added `select_group`, `select_by_id`,
  `get_by_id`, and `unique_tags` on `Metadata`.
- **Writable filesystem pseudo-tags & policies.** Added writable
  `System:FileModifyDate` (set, shift, `"now"`, rejecting deletion) and Unix
  `System:FilePermissions` in `rewrite_path*`, along with `PathOptions`
  (`BackupPolicy::Original`, `DestinationPolicy::CreateOnly`,
  `SymlinkPolicy::{Follow, Refuse}`), `read_batch`, `rewrite_batch`, and
  `prasasti_gambar.metadata` parity (`read_batch`, `rewrite_batch`, `strip_batch`,
  `BatchResult`, `MetadataGroup.{POST_SCRIPT,PDF,PDF_UPDATE}`, selection
  methods, and `geolocation_database`).

At Milestone 5 closeout, the full differential suite matched all 665 cases
with Brotli enabled, `DEFERRED` empty, and zero mismatches; all five harness
unit tests, `prasasti-gambar` Rust tests, Python pytest tests, Clippy, Ruff, and
Pyrefly checks passed.

At Stage 1 closeout, ExifTool 13.64 matched all 510 conformance cases,
including the Brotli cases, with `WEBP_EXCLUDE`, `RASTER_EXCLUDE` and
`File:Comment` exclusions removed. All 246 crate tests, 5 harness unit tests,
Clippy and Ruff passed.

## milestone 0 complete

- [The plan](README.md) pins ExifTool 13.64 across 334 readable, 111 writable,
  and 12 creatable extensions. [The architecture](architecture.md) describes
  the proposed native API and how the format handlers share metadata codecs.
- [The harness](../conformance/run.py) uses Python's standard library and calls
  the sandbox ExifTool with Perl. It supports inventory, reference capture,
  and snapshot comparison. Perl and the reference data are test dependencies.
- [The conformance guide](conformance.md) documents the record format,
  fixture locations, commands, and missing-capability reporting. The reference
  harness verifies fixture digests before use and writes only scratch copies.
- The fixture manifests are checked in. The reference distribution, 109
  MakerNote archives and extracted JPEGs, and 34 RAW-catalog samples live
  under the ignored workspace `sandbox/`. Use the guide's restore command
  for the external corpora on another checkout.

## verified in this workspace

| Check | Result |
| --- | --- |
| Reference inventory | 1,416 tag tables, 87 documented CLI option entries, 100 API options, 115 upstream test scripts, 452 expected outputs, and 195 upstream fixture files. Nine of 18 documented optional Perl modules are available here. The bundled geolocation database is present. |
| Upstream reference capture | All nine curated cases captured. Two independent captures matched in all nine. They include JPEG metadata and a 1,558-byte thumbnail, CR3 metadata, a changed artist, an unchanged deletion, a copy with a backup, a rejected BMP write, and XMP creation. The unchanged and rejected inputs and the copy's backup retained their original hashes. |
| Native RAW reference capture | All 34 manifest cases captured, including the JPEG with a `.dng` filename. |
| Failure paths | A missing fixture is recorded as `missing_fixture` and makes capture fail. A changed binary digest makes comparison fail. Four harness unit tests pass. Ruff lint, Ruff format, and Pyrefly checks pass. |

Keep the scope of these results tied to reference capture. The current parser
for reference values consumes ExifTool's CLI JSON projection. It keeps
ordered pairs and any repeated keys emitted by the CLI. Storage-level typing,
raw values and occurrences dropped before CLI serialization will need the
Perl API adapter described in the conformance guide. The full upstream Perl
suite and the extended MakerNote JPEG extracts remain available for later
coverage work. Native RAW currently has grouped display reads. Dedicated
payload-preservation, filesystem time and permission profiles, and per-format
write coverage are later gates.

## milestone 1 complete

- The JPEG handler in [formats/jpeg/](../src/formats/jpeg/mod.rs) reads marker headers and
  rewrites EXIF APP1 segments while streaming the original JPEG through to
  the destination. It checks scan boundaries and rejects edits that would
  move known offsets in unhandled APP segments or trailers.
- The EXIF code in [exif/](../src/exif/mod.rs) parses both TIFF byte orders,
  IFD0, IFD1, Exif, GPS and Interop directories. It preserves raw fractions
  and typed values alongside selected reference display conversions.
  Qualified selectors preserve duplicate names across groups. Thumbnail
  listing, valid binary extraction, and malformed thumbnail extraction have
  separate cases.
- EXIF edits can create metadata, set or remove a tag, copy a raw tag value,
  or remove the EXIF block. The writer carries existing thumbnail data and
  copies JFIF density into new EXIF when applicable. Edit planning and
  validation run before output starts.
- The [JPEG suite](../conformance/jpeg_suite.py) and
  [test adapter](../examples/jpeg_conformance.rs) produce snapshots in the
  milestone 0 schema. All 20 cases matched ExifTool 13.64. The 12 edit cases
  matched complete output bytes and scoped numeric readback, including a
  no-op and a repeated assignment. They also passed the independent check
  for preservation of non-EXIF segments and scan bytes.
- Four Rust integration tests and four harness unit tests pass. The crate
  README example compiled and ran on `GPS.jpg` with an output matching
  ExifTool byte for byte. Formatting, Ruff, Pyrefly, and Clippy checks pass.

### remaining gaps

The combined fixture `ExifTool.jpg` also contains XMP, IPTC,
FlashPix, MPF, and trailers. The JPEG suite uses it for selected default reads
and JFXX extraction. The milestone 0 full-tag and edit snapshots of that
fixture remain reference-only. Milestone 3 adds the original copy case
from `ExifTool.jpg` to `Canon.jpg`. The native suite also copies an EXIF
tag from `GPS.jpg` into `Writer.jpg` and checks the adapter's backup bytes.
The absent-delete case uses an absent EXIF tag. XMP deletion, BMP write
diagnostics, and XMP creation still have only reference captures.

Some EXIF enumerations, composites, invalid-input diagnostics, protected
data relocation, and raw-value oracle comparisons are still incomplete.
Thumbnail editing and path-level backup or timestamp policy also remain
open. Keep the JPEG cases' recorded scopes when reporting parity.

## milestone 2 base gate complete

### done: JPEG APP13 Photoshop resources and IPTC

- [photoshop/](../src/photoshop/mod.rs) splits IRB streams, decodes the
  documented non-unknown resources (resolution, print scale, slices, version,
  JPEG quality, URLs, digest, thumbnails) and rewrites the IPTC resource
  while re-emitting the others with their names and padding. Embedded ICC,
  EXIF and XMP resources are covered by `reads_nested_metadata_and_pascal_names`.
- [iptc/](../src/iptc/mod.rs) reads records 1 and 2 with ExifTool's names,
  list merging, date/time conversions and print conversions, and writes them
  with a port of the reference merge: a replaced dataset keeps the position of
  its first occurrence, new datasets go to the end of their record, and
  records gain or lose the mandatory version dataset as the reference does.
  Text records default to Windows-1252 and honor the UTF-8 designation in
  `CodedCharacterSet`. Unsupported ISO 2022 shifts produce a diagnostic.
  JPEG and TIFF accept explicit `Photoshop:IPTCDigest` edits. The values
  `new` and `old` hash the edited or original standard IPTC block. Ordinary
  IPTC edits preserve the stored digest. Writers accept display labels for
  enumerated IPTC values and the Photo Mechanic preferences string. IPTC
  date and time fields accept `now`.
- IPTC and digest edits run in each modern JPEG Photoshop record. Consecutive
  APP13 segments form one record. If only legacy Photoshop APP13 is present,
  a new writable value goes in a modern record and the legacy data is copied.
- `Edit::AddItems` and `Edit::RemoveItems` port the reference's `+=` and `-=`
  through a per-dataset state like its new-value hash: a set after an item
  edit adds to the new values instead of replacing them, `+=` keeps every
  existing item, `-=` removes matching items (compared after charset
  decoding), and a set then fills the first removed position. On an existing
  single value, `+=` shifts numbers, dates and times, and `-=` subtracts a
  date or time shift. The `iptc-list-items-*` and `iptc-shift-*` cases cover
  these operations.
- A JPEG with several EXIF APP1 segments has the same EXIF edits applied to
  each of them, with the reference's `Multiple APP1 EXIF records` warning;
  clearing EXIF removes them all and creates the first one again when a tag
  is also set. An EXIF APP1 that directly follows another and does not
  start with a TIFF header continues it (the reference's multi-segment
  EXIF): reads and writes join the run into one block, and EXIF larger than
  one segment is written over several, never starting a continuation with
  a TIFF header. The warnings follow the reference: `File contains`,
  `Creating` or `Writing multi-segment EXIF` and `Writing large value for`.
- JPEG reads combine consecutive APP13 segments, add `CurrentIPTCDigest` and
  the stale-digest warning. Writes route each edit to EXIF first and IPTC
  second, create APP13 after JFIF APP0 and EXIF APP1, and split it into
  segments when it outgrows one.
- `Metadata::get` ranks Photoshop resolution below EXIF and above JFIF, which
  matches ExifTool's priority 0 and -1 for those tags.
- The JPEG suite has 40 cases, all matching ExifTool 13.64: 11 APP13 reads on
  five fixtures and 9 IPTC edits that match full output bytes and readback.

### done: JPEG ICC profiles

- [icc/](../src/icc/mod.rs) decodes the header, the tag table and the
  element types ExifTool reads (text, description, mluc, XYZ, signatures,
  dates, numeric arrays, measurement and viewing conditions). It also reads
  chromaticity, coding-independent color points, colorant tables and metadata
  dictionaries. Unknown elements can be included with
  `ReadOptions::unknown_tags`. JPEG reads join
  APP2 chunks by sequence number. Writes embed, replace or delete the whole
  `ICC_Profile` block after the reference's profile validation, create APP2
  in the reference's segment chain, and report its deletion warning through
  `WriteReport::warnings`.
- [formats/jpeg/](../src/formats/jpeg/mod.rs) is now a folder: the reader in `mod.rs`, the
  writer and the segment creation order in `write.rs`.

### done: JPEG XMP reads

- [xmp/](../src/xmp/mod.rs) ports the reference's RDF scanner rather than a
  strict XML parser, so damaged packets fail the same way. It decodes UTF-16
  and UTF-32 packets, translates namespace prefixes, names tags with
  `GetXMPTagID` and the generated catalog of 79 namespaces and 4,279 tags
  (structure fields flattened), applies date, rational, base64, binary and
  table print conversions, and rebuilds lists and structures the way
  `RestoreStruct` does for `-struct` output (`Value::Struct`).
- JPEG reads standard XMP and the extended XMP that `HasExtendedXMP` names.
- The suite reads six fixtures with XMP in both modes; all 61 cases match.

### done: JPEG XMP writes

- [xmp/write.rs](../src/xmp/write.rs) ports `WriteXMP`: the parser captures
  raw property paths, edits replace, add or delete paths with the reference's
  list-index and lang-alt rules, and the serializer reproduces its default
  layout, namespace grouping, padding, the move of large properties last and
  `LimitXMPSize` with an MD5 GUID for extended XMP.
- A name goes to the first writable, non-avoided namespace and is also edited
  where it already exists in other namespaces, as the reference's edit-only
  rule does (`XMP:Title` updates an existing `XMP-pdf:Title`).
- Edits repair simple properties with the wrong tag ID case or RDF list type
  and report the repair in the write diagnostics. The same repair is used
  for standalone XMP and embedded packets.
- JPEG writes join main and extended XMP before editing, write the result at
  the last old XMP segment, and create APP1 XMP in the reference's segment
  chain. `WriteOptions::xmp_toolkit` sets `x:xmptk`; the conformance adapter
  sets the reference's own name so output bytes compare.
- The suite has 14 XMP edits, all byte-identical to ExifTool, including list,
  lang-alt, extended-XMP rewrite and extended-XMP creation cases.
- A name without a group that EXIF or IPTC takes also edits its XMP copies
  when they exist (`xmp::shadows`), in JPEG, TIFF and the block carriers.
  `Rating` and `RatingPercent` are `Avoid` in EXIF: XMP creates them and EXIF
  only edits an existing tag (`exif::avoided`). The other names the reference
  prefers in XMP (`Lens`, `Converter`, `Brightness`, ...) have no EXIF writer
  here, so they already go to XMP. The `shared-name-*` cases cover JPEG.
- Repeated PNG metadata chunks are edited one by one, as the reference
  does: the first chunk of each family takes the edits as before, and each
  later one takes them again without creating blocks, keeping its own ICC
  name and Photoshop resources. Repeated eXIf is the exception: the
  reference fails on it ("IFD0 pointer references previous IFD0
  directory"), so only clearing EXIF goes through and removes them all
  (`edits_each_repeated_png_metadata_chunk`).
- A PNG text name without a group (`Artist`, `Title`, `Source`, ...) is
  preferred in PNG text and also reaches the EXIF, IPTC and XMP copies,
  standard or raw profile, through `blocks::rewrite_secondary`: the first of
  those families that has the name creates the tag inside an existing block,
  later ones only edit it, and no block is created. The
  `png-text-name-*` cases cover it. Legacy raw profiles route every edit
  the same way, so an XMP profile also takes the edit-only XMP copy of a
  name EXIF takes first (`rewrites_legacy_png_raw_profiles`).

### done: XMP sidecar files

- [formats/sidecar.rs](../src/formats/sidecar.rs) reads and rewrites UTF-8 XMP files:
  `read` and `rewrite` choose JPEG by its SOI marker and try anything else as
  XMP; `create_sidecar` starts from an empty packet.
- `xmp::apply` without a size limit is the reference's XMP-file mode: no
  padding, no reordering, no extended XMP, and an empty packet stays.
- The suite reads eight sidecar fixtures and edits two, byte-identical;
  `tests/all/sidecar.rs` compares a created sidecar with the reference's.
- XMP-exif APEX conversions and `PrintExposureTime` are ported.
- EXIF writes drop a directory left with only mandatory tags at their
  default values, as the reference's `$allMandatory` does: it must have lost
  an entry or be new, have had no next IFD, and no edit may have changed one
  of those tags. IFD0 counts JFIF's resolution as mandatory. An emptied
  ExifIFD or GPS directory takes its pointer with it, so IFD0 can follow.
- EXIF text (`UserComment`, `GPSProcessingMethod`, `GPSAreaInformation`)
  follows the reference's `ConvertExifText`: JIS X 0208 through a table that
  [tools/gen_jis.py](../tools/gen_jis.py) generates from `Charset/JIS.pm`,
  with the reference's byte-order retry; UTF-16 without a byte order mark
  in the guessed order; decoded text ends at a NUL; an unknown header keeps
  the whole value and warns `Invalid EXIF text encoding for <tag>`. The
  suite fixtures have no JIS text and ExifTool cannot write it, so the
  checks are the unit test and probes made by patching a written comment.
  The conformance adapter drops NULs from its JSON as `EscapeJSON` does.

### done: JPEG MPF and trailer copying

- [formats/jpeg/mpf.rs](../src/formats/jpeg/mpf.rs) reads the MPF index IFDs (`MPF0`, `MPF1`, ...),
  the 16-byte image entries (`MPImage1`, ...) with the reference's masks and
  print conversions, `MPImageStart` as a file offset, and the first large
  thumbnail as `PreviewImage`.
- The writer copies data after EOI. When an edit resizes a segment after
  the MPF index, it moves the start of each MPF image that is a JPEG inside
  the file. The reference never edits these offsets and loses the images.
  Offsets that point outside the file are copied unchanged, as the reference
  copies them. An edit that changes bytes inside an MPF image is refused.
  The writer also refuses resizing after EXIF when EXIF has a maker note
  and a trailer exists (the reference relocates maker-note previews).

### jpeg trailers

- [The JPEG trailer handler](../src/formats/jpeg/trailer.rs) reads AFCP,
  FotoStation, PhotoMechanic, Vivo and Samsung metadata. [The MIE
  reader](../src/formats/mie.rs) ports `ProcessMIE` and `ProcessMIEGroup`
  element by element, with the reference's group numbering, units, locales,
  formats, compression, stacked documents and warning groups;
  `tests/all/jpeg_mie.rs` pins it to the reference's listing. ID3 blocks in
  `Meta` are skipped because there is no ID3 reader; the Canon VRD
  inside `MIE-Canon` reads with the CanonVRD tables. It uses the XMP
  directory to locate Google trailer payloads, in the photo container and
  the depth-map device container. `tests/all/jpeg_google.rs` pins item naming,
  length alignment, padding, unknown-data skipping and the warnings to the
  reference's verbose dump, and edits and trailer removal byte for byte. The
  reference's `-b` output repeats the last buffer it read for every Google
  payload; we return the located payload instead.
- The writer edits IPTC in AFCP, FotoStation and MIE. [The MIE
  writer](../src/formats/jpeg/mie.rs) ports `WriteMIEGroup` and rewrites
  the trailer on every write like the reference, in JPEG and TIFF files:
  every stacked document, MIE tags set, shifted, edited by item and removed
  in every group, new tags and groups in sorted order, units, languages,
  UTF-8/16/32 strings and lists, groups emptied by an edit dropped, free
  space dropped, group lengths cleared, compressed data recompressed, and
  extended terminators for groups its tables do not list. Every MIE table
  is preferred, so an unqualified name writes its MIE tag too; such an
  edit then creates no EXIF directory, IPTC or XMP block in `Meta`, as the
  reference's `CreateGroups` rule does. Values MIE cannot store are errors
  for MIE edits and skipped for the MIE copy of another family's tag.
  `MIE:All` removal drops the trailer. It moves AFCP entries and
  updates absolute offsets in Samsung QDIO audio records. The reader walks
  through recognized MIE and Canon VRD boundaries to reach earlier trailers.
- `Group::Trailer` and the name `All` select the complete tail for deletion.

### tiff and bigtiff

- [The TIFF handler](../src/formats/tiff.rs) uses the EXIF IFD parser and
  dispatches embedded blocks to their metadata codecs. Classic TIFF IPTC,
  XMP and Photoshop blocks are read and edited in later directories too.
- Classic TIFF EXIF and XMP edits, IPTC creation, replacement and removal,
  and ICC embedding, replacement and deletion compare byte for byte. An
  independent check compares IFD0 strips and tiles. A two-page fixture
  verifies that later-page strips keep their bytes and move in reference
  order. Separate fixtures verify an array and a chain of two SubIFDs.
- GeoTIFF keys and raw blocks read from TIFF and GeoJP2. TIFF block copying preserves byte order and the image payload.
- BigTIFF reads handle 64-bit fields. ExifTool 13.64 rejects BigTIFF writes,
  and the native writer also rejects changes before producing output.
- Classic TIFF reads charge the metadata budget for directories and referenced
  fields. Rewrites stream image strips and tiles with validated offsets.

### still-image carrier coverage

The checks below compare complete output bytes where the reference outcome is
deterministic, and every write also checks that the carrier's image payload
is unchanged.

The gate is met by the `matrix-*` cases. Every writable still-image carrier
(PNG, WebP, GIF, JP2, boxed JXL, HEIC, SlimHEIF AVIF and FLIF, with JPEG and
TIFF covered by their own suites) creates, replaces and deletes each metadata
family the reference writes there, and runs a no-op. Where the reference
refuses or ignores a family (ICC on HEIC and JXL, JP2 profile deletion,
SlimHEIF profile replacement), the case asserts that outcome. A setup step
lets the reference prepare a family the upstream fixture lacks, and both
sides start from the same prepared bytes. HEIF payloads compare per
`iloc` item, so metadata placed in a shared `mdat` does not hide image changes.

The right-hand column records follow-up variants beyond the original
milestone 2 gate. The active ones are required for closeout and tracked in
[deferred work](deferred.md#1-format-variants).

| Carrier | Verified operations | Follow-up variants |
| --- | --- | --- |
| JPEG and MPF | EXIF, IPTC, ICC and XMP edits. MPF reads, index removal and secondary-image preservation. JUMBF in APP11, including fragmented C2PA manifests and their JSON, CBOR and embedded binary data. AFCP and FotoStation IPTC edits, trailer removal, compound trailer reads and Google container and device-container payloads, their warnings and preservation. | Remaining non-camera trailers. ID3 in MIE `Meta` waits for an ID3 reader. CanonVRD trailers are read but not written. |
| TIFF and BigTIFF | TIFF EXIF, XMP, IPTC and ICC writes. Classic TIFF strip relocation on successive pages and in SubIFD arrays and chains, including image data larger than the metadata budget. Classic TIFF reads trailers through the shared parser. AFCP offsets relocate and IPTC edits reach AFCP and FotoStation records, including stacked trailers after an odd-length strip. BigTIFF read and write refusal. | More IFD and trailer layouts. |
| PNG and APNG | PNG text, EXIF, XMP, IPTC and ICC edits. Late text placement. APNG EXIF and XMP creation and complete output comparison on a two-frame image. | Raw EXIF, APP1, XMP and ICM replacements also match the reference. IPTC edits reach raw Photoshop profiles and preserve their other resources. Native density, timestamp, gamma, sRGB intent and ICC profile-name creation matches on APNG. More APNG frame layouts remain open. |
| GIF | Comments, XMP and ICC replacement and deletion. Creation and removal on a two-frame GIF with looping and an unrelated application extension. | More animation layouts. Repeated XMP and ICC edits run per extension, and an edited XMP packet with NUL is refused as in ExifTool. |
| WebP | EXIF and XMP rewrites and ICC embedding. Standard lossless WebP promotion to extended format and restoration of the original bytes after metadata removal. Animated VP8X EXIF and XMP creation. | Repeated EXIF and XMP use the last packet’s rewrite for all copies. A repeated ICC profile is removed or replaced with one profile. The writer corrects RIFF length where ExifTool miscounts repeated metadata. Broader animation and ICC cases remain open. |
| JPEG 2000 | Boxed JP2 EXIF, IPTC, ICC, XMP and XML edits. XML tag reads and binary extraction, native color specification edits, and capture and display resolution reads. Repeated EXIF and XMP boxes are edited independently. Repeated JP2 headers receive color edits in each header. Bare J2C reads and write refusal. | Fragmented JPX remains read-only. GeoJP2 keys are readable, and more JP2-family variants remain open. |
| JPEG XL | Bare and boxed codestream headers, Brotli EXIF and XMP decoding, and EXIF/XMP edits on split codestreams and when wrapping a bare codestream by opt-in. Repeated XMP boxes are edited independently. Clearing repeated EXIF allows one replacement. | ExifTool also refuses other rewrites with repeated EXIF boxes. More boxed layouts remain open. |
| HEIF and AVIF | HEIF item creation and relocation. Conventional, derived-grid and 10-bit HDR AVIF creation. Coded media and tile preservation. Multipart XMP reads and write refusal, with exact output for an independent EXIF edit. SlimHEIF EXIF, XMP and ICC edits with coded-image and configuration checks. | Multiple primary relationships and more compressed and HDR variants. |
| Sidecars | XMP reads, edits and creation, with wide Unicode packet variants. EXIF, EXV and ICC creation and readback. SVG and INX reads and write refusal. Standalone RDF/XML reads and rewrites. Original tag groups in ExifTool RDF/XML exports. SVG JUMBF reads. | Broader sidecar copy cases and additional exported XML layouts and rewrites. |

### additional still-image formats from the reference inventory

The [ExifTool 13.64 inventory](exiftool-13.70-formats.tsv) groups aliases by
detection candidate. These entries need explicit coverage because an existing
candidate handler can still reject their signatures or miss their variant rules.

| Image formats | Reference policy and milestone 2 coverage |
| --- | --- |
| PBM, PGM, PPM | Writable Netpbm comments. PPM reads, replacement, deletion and no-op match the reference. |
| FLIF | Raw-deflate EXIF, XMP and ICC reads and edits. EXIF and XMP creation matches reference output on still images and on interlaced RGBA and non-interlaced 16-bit grayscale animations after inflating metadata. The coded image stream is independently compared. Repeated XMP and ICC edits run per chunk. Repeated EXIF can be cleared, with optional recreation in the first chunk, and other EXIF edits are refused as in ExifTool. |
| JNG, MNG | Reads PNG-family chunks and JNG/MNG headers. EXIF and XMP creation matches complete output on JNG and a two-frame MNG, with independently compared image chunks. More animation and metadata variants remain open. |
| JXR, HDP, WDP | TIFF-derived JPEG XR reads and writes. EXIF and XMP creation matches reference output on RGB and alpha fixtures. Color and alpha streams are compared independently, and a truncated alpha range is refused. More bit depths and multi-image layouts remain open. |
| JP2 aliases and variants | J2K, JPF, JPH, JPM and JPX advertise writes. J2C and JPC are read-only codestreams. Test the actual container or codestream for each representative layout. |
| JPEG and HEIF aliases | JPE, JPS, THM, MPO and INSP use the JPEG candidate. HEIC, HEIF, HIF and AVIF use the ISO BMFF candidate. Test distinct payload and metadata layouts. |
| BMP/DIB, ICO/CUR, PCX | Header metadata and write refusal. Upstream BMP, ICO and PCX match in both read modes and on rejected edits. DIB and CUR share the readers and honor filename aliases. More profile and multi-icon fixtures remain open. |
| BPG, PGF, Radiance HDR | Both read modes and write refusal match. BPG reads embedded EXIF, ICC and XMP, PGF reads the embedded PNG, and HDR preserves repeated command lines. Some BPG photographic composites are deferred. |
| OpenEXR | Typed attributes match in both read modes. `ReadOptions::extract_exr_parts` reads multipart headers and `Tag::document_number()` identifies the subdocument. File dimensions come from the main part. Altitude, coordinates, exposure time and time zone match the reference in the multipart fixture. Write refusal matches. |
| XCF | GIMP image properties and embedded EXIF, XMP, ICC and IPTC. Both read modes and write refusal match upstream. |
| DPX | Fixed image, orientation and acquisition header fields match both read modes. Write refusal matches upstream. |
| MIFF | ImageMagick text headers and embedded Photoshop/IPTC, EXIF and XMP. Both read modes and write refusal match upstream. |
| XISF | Flattened XML properties, the original XML block and embedded image data. `ReadOptions::extract_xisf_structures` also returns nested metadata, with display and numeric cases against ExifTool's combined structured and flattened output. The tree keeps the first conflicting shape in XML order, and flattened tags retain the values from both shapes. Write refusal matches. |
| WPG | WordPerfect Graphics record sequences and dimensions. Both read modes and write refusal match upstream. A version 2 fixture remains open. |
| PaintShop Pro | Image and creator blocks, including its IFD-relative embedded EXIF. Both read modes and write refusal match upstream with the character encoding scoped in the comparison. More version and alias fixtures remain open. |
| Kodak Photo CD | Image Pac header at the second sector, including scene balance and film IDs. Both read modes and write refusal match upstream. |
| Sony PMP | The DSC-F1 header as `MakerNotes:Sony`, the reference's own `Make` and `Model`, and the embedded JPEG through the JPEG reader. Both read modes and write refusal match upstream. |
| PICT, PCT | Version 1 and 2 picture frames at offset 0 or after the 512-byte file header, with extended version 2 resolution. `ReadOptions::unknown_tags` walks the opcodes and reads the QuickTime JPEG preview. Both read modes and write refusal match upstream. The preview and truncated-opcode cases are covered by a local fixture. |
| QTIF, QTI, QIF | `idsc` sample description, `iicc` profile and `idat` image atoms. Sample descriptions also read color, pixel aspect ratio, gamma and field order child atoms. Local fixtures match the reference's values in both modes, and write refusal matches. |
| FPX and compound binary documents | Sector tables, the directory, SummaryInformation, DocumentSummaryInformation with user-defined properties and hyperlinks, CompObj, ICC, preview and current-user streams, and the file type from the extension or writing application. `FlashPix.ppt` matches in both read modes and on write refusal. Strings honor the reference's 21 Windows, DOS and Mac single-byte code pages as well as UTF-8 and UTF-16. FlashPix image property sets and JPEG FPXR streams are covered. Word FIB headers and document tables (DOP, comment authors, save history), FLA and Scene7 VNT contents with embedded images, Revit file types and nested embedded-document numbers match in both read modes on the `tests/all/fpx_documents.rs` fixtures. |

Camera RAW and camera-specific metadata remain paused in milestone 3.
PSD, PSB and PSDT are done: resources, layers and trailers read and write
like the reference, with the writable Photoshop tags (`CopyrightFlag`,
`URL`, `GlobalAngle`, `GlobalAltitude`, `IPTCDigest`, thumbnails, resolution
and `PhotoshopQuality`) and JFIF density shared with JPEG and TIFF.
Standalone MIE reads, rewrites every document and creates a new file through
`SidecarFormat::Mie`, refusing `-all=` and `MIE:All=` like the reference.
Nikon `NKSC` and `NXD` XMP sidecars read and write as XMP under the
reference's file types. InDesign documents rewrite their XMP stream like
`ProcessIND`. PostScript and EPS (with DOS EPS previews) port `ProcessPS`
and `WritePS`, sharing the PSD IRB editor (`psd::edit_irb`). PDF (and
Illustrator's PDF form) ports `ReadPDF`, `ProcessDict` and `WritePDF` in
`src/formats/pdf/`: `object.rs` parses and writes objects, `filter.rs`
decodes streams, `crypt.rs` is the security handler, and `write.rs` appends
the incremental update.
FITS remains with the scientific formats. Test the ExifTool
executable where the extension inventory and format-specific behavior differ.

### shared tag coverage still open

- IPTC charset conversion, unknown datasets, list add/remove, explicit
  `IPTCDigest` updates and inverse print conversions. A time without an offset
  is written as UTC. ExifTool uses the local zone.
- ICC structured `chrm`, `cicp`, `clrt` and `meta` elements. Both writers use
  whole ICC blocks for the covered image carriers.
- XMP empty structures and fields of namespace-less structures. Every XMP
  value and print conversion has a port; the catalog generator stops on new
  Perl code. PLUS
  `MediaSummaryCode` matches the upstream sidecar in numeric and display modes.
- Additional IPTC and XMP precedence combinations, and the reference's handling of offset-bearing
  MakerNotes.

### milestone 2 gate verification

The ExifTool 13.64 differential suite matched 333 standard cases, 78 of
them in the carrier matrix, and five additional JXL Brotli cases with
IO::Compress::Brotli 0.023 on `PERL5LIB`.
The crate passed 74 Rust tests and the harness passed four Python tests.
Rust formatting and Clippy passed, along with Ruff lint and Pyrefly. These
checks ran on macOS. The conformance folder has no Ruff configuration, so
`ruff format` there falls back to 88 columns; the code follows the
repository's 120.

## milestone 3 in progress

### approach

ExifTool 13.64 reaches 813 tag tables and 16,545 tag ids from the EXIF tables,
most of them maker notes. Their conversions use 1,074 distinct Perl snippets
and their conditions 943 more (1,989 in all, 838 using regex, 2 needing
lookahead). Canon alone has 115 tables, 2,252 tag ids and 141 conversion
snippets. Most of that is data. The code part is ported to Rust only as far as the
conformance diff needs, so milestone 3 is built in three layers:

1. **Tables as data.** [tools/dump_tables.pl](../tools/dump_tables.pl) loads
   the pinned ExifTool and writes every table reachable from the given roots
   as JSON: ids, names, formats, counts, conditions, lookup tables, flags,
   sub-directories, and conversions as source text or `sub Package::Name`
   for code references. A generator turns that into Rust catalog data.
2. **Conversions as Rust.** No Perl runs at runtime and none is
   interpreted. Lookup-hash conversions (most of them) become generated data.
   Snippets map to hand-written Rust functions keyed by their source text, ported
   in the order the conformance diff asks for them; a snippet without a port
   keeps the raw value, as the XMP catalog does. Conditions become a small
   declarative enum for the common shapes (Make/Model pattern, count, format,
   leading bytes), with the rest written by hand per vendor.
3. **Carriers.** The maker-note framework (vendor detection from
   `MakerNotes.pm`, byte order and offset base, relocation on write), then the
   RAW containers on the TIFF and ISO BMFF handlers.

### order when resumed

1. Commit the dumper and a generator that emits the catalog data and a
   report of which snippets and conditions are not yet ported.
2. Maker-note framework with Canon: `Canon.jpg` reads match in both modes,
   and an edit that resizes EXIF relocates the maker note byte for byte (this
   also closes the MakerNote trailer relocation item in
   [paused camera work](deferred.md#5-paused-camera-work)).
3. The other vendors with upstream JPEG fixtures (Nikon, Olympus, Panasonic,
   Pentax, FujiFilm, Sony and the rest), then the MakerNote JPEG corpus in
   `sandbox/`.
4. RAW containers with upstream fixtures: DNG, CR2, NEF, RW2, ORF, RAF, MRW,
   CRW, CR3, X3F, IIQ, then the 34 native RAW captures.

### status

- Step 1 and the Canon framework are complete. `makernotes-canon-numeric` and
  `makernotes-canon-display` match ExifTool for every `MakerNotes:` tag of
  `Canon.jpg`. `makernotes-canon-copy-artist` also matches the reference's
  complete output, backup, and source warning when copying from `ExifTool.jpg`.
  Resizing EXIF with a trailer-backed MakerNote preview remains open.
- [tools/gen_makernotes.py](../tools/gen_makernotes.py) writes Rust code into
  `src/makernotes/<vendor>/tables.rs`, never data for the runtime to
  interpret:
  - one function per tag table, `match e.id` for an IFD, fixed offsets for
    binary data, sequential reads for Canon's serial data;
  - one `fn name(value: i64) -> Option<&'static str>` per distinct lookup;
  - conditions as `if`/let-chain expressions, model and byte patterns as
    `LazyLock<Regex>` statics;
  - the values ExifTool keeps in `$$self` as fields of a generated `State`;
  - simple arithmetic, comparisons and `"$val mm"` written out as Rust.
- Other Perl snippets map in `PORTS` to hand-written Rust:
  [canon/mod.rs](../src/makernotes/canon/mod.rs) for Canon and
  [convert.rs](../src/makernotes/convert.rs) for shared ones. An unported
  snippet keeps the raw value; `--report` lists them (Canon: 106 snippets,
  436 uses).
- The generator keeps only functions reachable from the root table, and the
  lookups, patterns and state fields they use, so clippy stays clean. A format
  or count with no reader stops it with a message.
- [makernotes/mod.rs](../src/makernotes/mod.rs) holds the hand-written
  runtime: `Block` typed reads, IFD `Entry`, the `Tags` builder and the label
  helpers.
- Values stored outside the maker note are read from the whole TIFF block;
  a streamed TIFF file has none and skips them (`shortcut:` in
  `makernotes/mod.rs`).
- A Canon note moves when an EXIF edit shifts it: `makernotes::relocate`
  shifts its out-of-line offsets and writes the reference's TIFF-style
  footer, as `makernotes-canon-relocate` checks. Other vendors' notes and
  values outside the note still refuse the rewrite.
- `src/makernotes/detect.rs` is generated from `MakerNotes::Main`: each
  entry's condition on Make, Model and the note's leading bytes, and where
  its IFD starts, what its offsets count from and its byte order. The
  reference's guess for an `Unknown` byte order is in `Note::locate`.
  Entries using `ProcessUnknown` scan for an IFD or TIFF header, including the
  Pentax AOC header.
  Code-block conditions are written out in `DETECT_CONDITIONS`.
- [makernotes/layout.rs](../src/makernotes/layout.rs) ports `FixBase`
  (value-block gaps, entry-based offsets, the Canon footer) and
  `GetMakerNoteOffset`. Not applied yet (`shortcut:` in `makernotes/mod.rs`):
  `FixOffsets`, `Validate`, the OlympusCAMER flag, and the
  `MakerNoteByteOrder` tag. The Sigma reader gets MakerNoteSigmaVer from
  the note header.
- Read vendors: Canon, Casio (both types), JVC, FujiFilm, Sanyo, Ricoh,
  Motorola, GE, FLIR, Apple, Panasonic, Olympus, Sigma, Kodak, Minolta,
  Pentax, Nikon and Sony, each with `makernotes-<sample>` cases. Olympus
  cases cover the text directory, embedded IFDs, offset-based SubIFDs, and
  an invalid E-1 preview.
  `vendors.rs` is generated and dispatches the detected table to them.
- An IFD inside an entry (`Entry::ifd`) takes the subdirectory's `Start`,
  `Base` and `ByteOrder` and a byte-pattern `Validate`; other forms are
  noted `SubIFD` by `--report`. Binary plist tables use
  [makernotes/plist.rs](../src/makernotes/plist.rs), scalars only.
- A maker note's `PreviewImageStart` and `PreviewImageLength` give the
  reference's Composite `PreviewImage` after the note's tags.
- Pentax K10D matches both read modes, including exposure values, packed
  bit fields, lens and battery data, and shutter count. Other Pentax layouts
  still need fixtures, including those with lens data that shifts offsets.
- Nikon's three upstream JPEGs match both read modes, including encrypted
  lens and white-balance values, and the separate PreviewIFD group. The
  encrypted Nikon layouts that use a dynamic offset table remain open.
- Sony's DSC-S600 and MHS-TS20 samples match both read modes, and an MHS-TS20
  log block is checked byte for byte. The suite verifies these against
  [pinned samples](makernotes-reads.tsv) from the optional MakerNote corpus.
  The log case defers an unrelated out-of-range preview warning. Sony's
  enciphered directories and other camera families remain open.
- Canon custom functions (`ProcessCanonCustom`) are a generated table kind,
  and binary subtables now take their own family 1 group (`CanonCustom`,
  and some Nikon and Olympus subtables) as the reference does.
- Step 4 started with DNG. `DNG.dng` reads match in both modes: the file
  type, the DNG tags, SubIFD print conversions, the reference's preview
  names and images for JPEG reduced-resolution IFDs in TIFF files, ImageSize
  from the full-resolution IFD, and the Canon maker note from the Adobe
  `MakN` record with `MakerNoteByteOrder`. EXIF, XMP, IPTC and ICC writes
  match byte for byte in the `matrix-dng-*` rows when the private data is
  only maker notes. The RAW comparisons still exclude maker-note and lens
  composites listed in [deferred work](deferred.md).
- CR2 reads and writes match. The TIFF type now comes from the header
  (the CR2 signature) or the extension (NEF, ARW, PEF and the other
  TIFF-based RAW types), IFDs after IFD1 are named IFD2, IFD3 and so on,
  IFD0 strips of a CR2 are its PreviewImage, and ImageSize uses ExifIFD's
  size for CR2 and IIQ. Writes keep the CR2 header and its pointer to the
  last IFD, put the IFD1 thumbnail after the whole IFD chain, keep unknown
  data after the TIFF structure, and give a relocated Canon maker note the
  gap after its IFD that `GetMakerNoteOffset` expects (6 bytes for the
  20D and 350D).
- NEF reads match. The JPEG pointer (0x201/0x202) of the first SubIFD and
  IFD2 is JpgFromRaw, and of a Sony IFD0 PreviewImage. EXIF gained
  TIFF-EPStandardID, the full compression table, CFAPattern decoding and the
  reference's UserComment header and blank trimming. The generator honours a
  subdirectory's `ByteOrder` and `Validate` for binary tables, and ports
  `ProcessNikonCaptureOffsets` and `ProcessNikonCapture`. A maker-note
  preview inside the note is read from a streamed TIFF file. The SubSec
  composites and Nikon's AutoFocus and LensSpec are built.
- Phase One IIQ reads match: a generated `phaseone` vendor ports
  `ProcessPhaseOne` (16- and 12-byte entries, the format guessed from the
  entry and the int32s float heuristic). EXIF reads `Rating` and
  `RatingPercent`. `RebuildTIFF` and `GenerateTIFF` are ported, so
  ThumbnailTIFF and PreviewTIFF are built byte for byte (DNG and IIQ binary
  cases), and ThumbnailTIFF is no longer excluded from the DNG case.
- Panasonic RW2 reads match: IFD0 uses the PanasonicRaw table
  (`src/exif/panasonic_raw.rs`) with its WBInfo, WBInfo2 and DistortionInfo
  directories and the sensor-border ImageWidth and ImageHeight composites.
  The JpgFromRaw preview's metadata is read in place, as the reference's
  Doc1 groups merge with the file's in its output. EXIF gains the GainControl,
  SubjectDistanceRange and SensitivityType lookups, the `mm` print of
  FocalLengthIn35mmFormat and the trailing-blank trim of Software; the
  generator ports state-count RawConvs (Panasonic face positions) and
  identity `OTHER` lookups. RW2 and RWL writes are refused (deferred).
- FujiFilm RAF reads match (`src/formats/raf.rs`): the header, the JPEG
  preview that carries the EXIF (offsets moved to the file's), PreviewImage,
  and the RAF directories as `RAF` and `RAF2`. ImageSize uses the first
  RawImageCroppedSize. EXIF trims Make, Model and Copyright as the reference
  does; the FujiFilm InternalSerialNumber and WhiteBalanceFineTune prints are
  ported. M-RAW, FujiIFD and RAFData are not read and RAF writes are
  refused (deferred).
- Minolta MRW reads match (`src/formats/mrw.rs`): the TTW segment is read
  as a TIFF with no base, as the reference does, and PRD, WBG and RIF with
  a generated `minoltaraw` vendor that `makernotes::minolta_raw` calls (the
  generator now gives non-maker-note roots `Table` variants). The DOF
  composite joins the deferred optics composites. MRW writes are refused.
- Canon CRW reads match (`src/formats/crw.rs`): the CIFF heap walk passes
  its records to a generated `canonraw` vendor (a `ciff` kind that reads
  records like IFD entries and borrows the Canon ports), and the CanonVRD
  trailer is read in full (see the VRD entry below). The generator now ports CanonEv, reads
  a sizeless binary `string` to the end of its block, and gives the CIFF
  `DIR_NAME` condition. Aperture, ShutterSpeed and ImageSize also come
  from maker-note tags, as the reference takes them from any group. CRW
  writes are refused.
- Canon CR3 reads match for the ISO BMFF layer (`src/formats/cr3.rs`):
  `ftyp`, Canon's `uuid` box (CNCV, CMT1 IFD0, CMT2 ExifIFD and CMT4 GPS
  as TIFF blocks with their own root IFD through `exif::extract_as`, CMT3
  as the Canon maker note, THMB) and the XMP `uuid` box. The movie header,
  tracks, timed metadata, PRVW, `mdat` and the QuickTime composites are
  excluded (`CR3_DEFERRED`) while camera work is paused. General QuickTime
  infrastructure remains open. `CR3_DEFERRED` also lists the
  Canon creative-filter and CanonCustom2 tags of the EOS M50 note, which
  need their own processors; listed in deferred work. CR3 writes are refused.
- Kyocera RAW reads match for the Contax N Digital. The parser recognizes
  the reversed Make field and reads the fixed big-endian header, including
  the camera's ISO, shutter and aperture value conversions.
- Sigma X3F reads match for the SD10 and DP2. The reader follows the footer
  directory to the UTF-16 property block and the JPEG previews, without
  loading sensor data. The DP2's embedded JPEG supplies EXIF and Sigma
  MakerNotes. Both preview payloads are compared byte for byte, with the
  warning from the same-name dummy MakerNote preview excluded. Writes are
  deferred because resizing EXIF moves a MakerNote-referenced preview.
- Canon VRD and DR4 recipe files read as the reference
  ([formats/canon_vrd.rs](../src/formats/canon_vrd.rs),
  [makernotes/canonvrd](../src/makernotes/canonvrd/mod.rs)). The generated
  `canonvrd` vendor has CanonVRD as its family 0 group (`Group::CanonVrd`,
  set on `Tags`), an `edit` table kind for ProcessEditData's sections and a
  `dr4` kind for the DR4 directory, its flags read as `id.n` tags. Binary
  tables take `var_int16u` values, member-sized hooks
  (`$varSize += $$self{DLODataLength} + 0x16`) and member counts, and a
  Hook now runs only when its tag's Condition holds. Prints take `%g` and
  `%+.Nf`. CanonVRD trailers read after JPEG, PSD and every TIFF-based
  file (the reference identifies trailers after all of them, so the TIFF
  trailer scan no longer stops at plain TIFF) and inside MIE `Canon`
  groups; writes copy them unchanged.
- The generator honours a tag's own `PrintHex` key, not only a `PrintHex`
  flag, so unknown lookup values print as `Unknown (0x..)`.
- The [34 native RAW captures](deferred.md#6-native-raw-conformance) are
  compared with `--with-native-raw`; 30 files match in both modes.
- Composites follow the reference's build passes
  ([exif/schedule.rs](../src/exif/schedule.rs), specs generated by
  [tools/gen_composites.py](../tools/gen_composites.py)), with LensID from
  the vendor lens tables ([makernotes/lens.rs](../src/makernotes/lens.rs)),
  the Canon composites, Red/BlueBalance and CFAPattern.
- TIFF files are typed from the header as the reference does: ORF, DCP,
  Panasonic `RAW` and Canon 1D RAW. Rationals print as `%.10g`, and
  zero-denominator rationals read as `undef`/`inf` in maker-note conversions.
- Verification on macOS matched 442 standard conformance cases, five optional
  Brotli cases, and five optional MakerNote JPEG corpus cases against ExifTool
  13.64. All 119 Rust tests and four harness tests passed.

If the maintainer resumes milestone 3, continue from the checkpoint above.
Keep whole-file, media payload and carrier matrix comparisons enabled, and
add a carrier row when the reference writes a RAW format.
