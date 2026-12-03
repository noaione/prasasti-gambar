# implementation handoff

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
fixture remain reference-only. The original copy case targeting `Canon.jpg`
would need MakerNote relocation. The native suite instead copies an EXIF tag
from `GPS.jpg` into `Writer.jpg` and checks the adapter's backup bytes.
The absent-delete case uses an absent EXIF tag. XMP deletion, BMP write
diagnostics, and XMP creation still have only reference captures.

Some EXIF enumerations, composites, invalid-input diagnostics, protected
data relocation, and raw-value oracle comparisons are still incomplete.
Thumbnail editing and path-level backup or timestamp policy also remain
open. Keep the JPEG cases' recorded scopes when reporting parity.

## milestone 2 in progress

### done: JPEG APP13 Photoshop resources and IPTC

- [photoshop/](../src/photoshop/mod.rs) splits IRB streams, decodes the
  documented non-unknown resources (resolution, print scale, slices, version,
  JPEG quality, URLs, digest, thumbnails) and rewrites the IPTC resource
  while re-emitting the others with their names and padding.
- [iptc/](../src/iptc/mod.rs) reads records 1 and 2 with ExifTool's names,
  list merging, date/time conversions and print conversions, and writes them
  with a port of the reference merge: a replaced dataset keeps the position of
  its first occurrence, new datasets go to the end of their record, and
  records gain or lose the mandatory version dataset as the reference does.
  `IPTCDigest` is left alone, as ExifTool does unless asked for `new`.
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
  dates, numeric arrays, measurement and viewing conditions). JPEG reads join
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
- JPEG writes join main and extended XMP before editing, write the result at
  the last old XMP segment, and create APP1 XMP in the reference's segment
  chain. `WriteOptions::xmp_toolkit` sets `x:xmptk`; the conformance adapter
  sets the reference's own name so output bytes compare.
- The suite has 14 XMP edits, all byte-identical to ExifTool, including list,
  lang-alt, extended-XMP rewrite and extended-XMP creation cases.

### done: XMP sidecar files

- [formats/sidecar.rs](../src/formats/sidecar.rs) reads and rewrites UTF-8 XMP files:
  `read` and `rewrite` choose JPEG by its SOI marker and try anything else as
  XMP; `create_sidecar` starts from an empty packet.
- `xmp::apply` without a size limit is the reference's XMP-file mode: no
  padding, no reordering, no extended XMP, and an empty packet stays.
- The suite reads eight sidecar fixtures and edits two, byte-identical;
  `tests/sidecar.rs` compares a created sidecar with the reference's.
- XMP-exif APEX conversions and `PrintExposureTime` are ported.

### done: JPEG MPF and trailer copying

- [formats/jpeg/mpf.rs](../src/formats/jpeg/mpf.rs) reads the MPF index IFDs (`MPF0`, `MPF1`, ...),
  the 16-byte image entries (`MPImage1`, ...) with the reference's masks and
  print conversions, `MPImageStart` as a file offset, and the first large
  thumbnail as `PreviewImage`.
- The writer copies data after EOI. Like the reference it never edits MPF
  offsets, so it refuses a resized segment after the MPF segment, and it
  refuses resizing after EXIF when EXIF has a maker note and a trailer
  exists (the reference relocates maker-note previews).

### done: JPEG trailers

- [formats/jpeg/trailer.rs](../src/formats/jpeg/trailer.rs) finds AFCP, FotoStation and
  PhotoMechanic trailers from the end of the file, reads their tags and
  IPTC (numbered `IPTC2`, ... with low priority), and rebuilds AFCP at its
  new offset as the reference does on every write.
- IPTC edits are refused while an AFCP or FotoStation trailer exists.

### done: TIFF and BigTIFF reads

- [formats/tiff.rs](../src/formats/tiff.rs) reads the whole file through the EXIF IFD
  parser, which now also handles BigTIFF (8-byte counts and offsets,
  20-byte entries, LONG8/SLONG8/IFD8), and hands IFD0's XMP, IPTC,
  Photoshop and ICC blocks to their codecs.
- The suite reads three TIFF fixtures in both modes.
- TIFF EXIF edits reuse the EXIF serializer in a file layout (no segment
  limit, IFD0 strip and tile offsets left for the caller), then append the
  image data in order and patch the offsets; five edits match the
  reference byte for byte. A block's tags are read where its IFD0 entry is.
- TIFF XMP goes in IFD0 tag 0x02bc as a padded BYTE packet with no size
  limit (`xmp::Carrier::Embedded`); three edits match byte for byte.

### open in this area

- IPTC in JPEG trailers (`IPTC2`/`IPTC3`), CodedCharacterSet decoding,
  unknown datasets with `unknown_tags`, list add/remove edits, `IPTCDigest`
  updates on request, and inverse print conversions (`8 (least urgent)`).
- ICC, XMP and EXIF resources inside the IRB, and Pascal-string resources.
- A time without an offset is written as UTC; ExifTool uses the local zone.
- ICC: `chrm`, `cicp`, `clrt` and `meta` elements, and writes of single ICC
  tags (the reference only writes the whole block too).
- XMP tag coverage: 43 tags with Perl value conversions and the code print
  conversions other than units, fixed decimals and PhotoMechanic `Prefs`
  keep their stored value (GPS coordinates, PLUS URIs aside, Unix times,
  base64 doubles). Blank nodes (`rdf:nodeID`), `rdf:datatype` base64 values,
  namespace URIs that differ only by version, unknown fields in known
  structures (named from the path, not `FlatName`), variable-namespace
  structure fields and the `Invalid XMP encoding marker` warning are not
  handled yet.
- XMP writes: structures and flattened structure fields, `rdf:type`,
  incorrect list-type fixes, blank nodes, the literal-resource warning, a
  BOM on packets without the xpacket wrapper, and print-conversion input
  (`8 (least urgent)`). A name that EXIF or IPTC also writes is not edited
  in XMP as well.
- JPEG trailers: CanonVRD, MIE, Samsung, Google, Insta360, NikonApp, Vivo
  and OnePlus trailers and the reference's scan for trailers it cannot find
  from the end (`ExifTool.jpg` hides its trailers behind Vivo), AFCP `Nail`
  and `PrVw` images, IPTC edits inside trailers, trailer and MPF deletion
  (`Trailer:All`), and an MPF preview outside the file (the reference still
  lists it).
- TIFF: IPTC and ICC writes, BigTIFF writes, image data in IFD1 or
  later pages, SubIFDs, files larger than the
  metadata budget (the file is read whole), GeoTIFF keys, SubIFDs and later
  pages, DNG, and the `SubfileType` bitmask fallback.
- XMP sidecars: UTF-16/32 files, leading comments, `.xml`/`.svg`/`.inx`
  carriers and the BOM kept on packets without an xpacket wrapper.
  `XMP2.xmp` (`rdf:nodeID`), `XMP3.xmp` (unknown structure fields and
  custom namespaces), `XMP5.xmp`, `XMP9.xmp` (empty lang-alt list items)
  and the PLUS `MediaSummaryCode` print do not match yet.

File formats live in `src/formats/` (one module or folder per container);
the metadata families they share (`exif`, `iptc`, `photoshop`, `icc`, `xmp`)
stay at the top of `src/`.

## resume at milestone 2

Continue the shared metadata and remaining still-image work in [the plan](README.md)
when the maintainer resumes. TIFF IPTC/ICC writes are next; IPTC, Photoshop resources, ICC and XMP reads and writes are in place
for JPEG. Add carrier-specific cases while
keeping the existing full-output EXIF comparisons passing, then extend the
shared codecs to the other containers. Update this handoff at the end of
each milestone and stop at the milestone boundary.
