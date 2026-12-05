# metagambar implementation plan

Metagambar will read, edit, and create metadata in every format supported by
ExifTool 13.64. ExifTool covers images, camera RAW, audio, video, documents,
archives, fonts, executables, and sidecars. This includes the metadata formats,
vendor MakerNotes, embedded documents, and per-format operations ExifTool
supports. The reference version is the distribution already in
`sandbox/exiftool-13.64`.

[Format baseline](exiftool-13.64-formats.tsv) ·
[Rust API and internals](architecture.md) ·
[Conformance and fixtures](conformance.md) ·
[Deferred work](deferred.md)

## parity contract

- Reading matches format detection, tag identities and order, duplicates,
  group families, values at each conversion stage, binary extraction, derived
  tags, and diagnostics for the same input and options.
- Editing matches target selection, defaults and preferred groups, conversions,
  operation ordering, and the updated, unchanged, created, or rejected result.
  Compare the complete resulting file byte for byte with ExifTool when the
  reference result is deterministic. Pin variable inputs such as time and paths
  wherever possible. A matching readback alone leaves writer parity open.
- File capabilities are separate from tag capabilities. Test read, edit,
  deletion, copy, and creation at the format, variant, and tag levels. Match
  ExifTool's actual behavior for read-only formats, conditional writes,
  protected tags, and recognized but unsupported inputs.
- Compare built-in metadata behavior through a Rust library API. Rust options
  and typed edit operations express the behavior represented by ExifTool
  workflows, including tag copy, date and GPS transforms, validation, embedded
  data, and filesystem pseudo-tags. Perl configuration, scripting, and CLI
  presentation are separate interface questions.

The [extension baseline](exiftool-13.64-formats.tsv) records all 334 readable and
111 writable extensions advertised by the reference CLI, plus the 12 reported
by `CanCreate`. Extensions can alias one handler or route to multiple handlers.
Creation and update flags are independent. These are reference capabilities.
The implementation coverage matrix will track verification by detected format,
variant, metadata family, and operation.

## milestones

| Milestone | Work | Completion gate |
| --- | --- | --- |
| 0. Reference harness | Pin the reference and fixture manifests. Inventory upstream tests, formats, tag tables, options and optional data or modules. Define a comparison record for each operation. | The harness can capture positive, unchanged, and rejected cases, reports omissions by capability, and distinguishes missing fixtures from passed checks. |
| 1. JPEG and EXIF | Build input detection, ordered metadata, tag lookup and conversion, diagnostics, and the patch writer. Start with JPEG segments, TIFF/Exif IFDs, GPS and thumbnails. Cover explicit and preferred-group writes, deletion, copying, and no-ops. | Default, grouped, numeric, structured, and binary reads match representative upstream fixtures. Both cross-tool readbacks and output bytes agree for the covered writes. |
| 2. Shared metadata and still images | Add XMP, IPTC, Photoshop IRB, ICC, JPEG trailers and multipicture variants, TIFF and BigTIFF, then PNG/APNG, GIF, WebP, JPEG 2000, JXL, HEIF, and AVIF. Implement applicable sidecar creation with each metadata family. | A format row passes only when carrier rules, payload preservation, and all applicable edits and creation cases pass. Record incomplete namespace and tag coverage separately. |
| 3. Camera RAW and MakerNotes | Build on TIFF for DNG, CR2, ARW, NEF and their relatives, and on ISO BMFF for CR3. Add CIFF/CRW, RAF, MRW, X3F, other proprietary carriers, and all vendor schemas in the pinned tag inventory. Match preview extraction, offset repair, and variant-specific write policy. | Test compact upstream cases, the MakerNote JPEG corpus, native RAW files, and a case for each discovered write policy. Verify RAW payloads and embedded previews survive edits except where the reference changes them. |
| 4. Remaining writable formats | Extend BMFF to QuickTime/MP4 tracks and timed metadata. Cover PDF, PostScript/EPS, PSD, InDesign, MIE, Meta Image Format, legacy formats and vendor sidecars. Implement the remaining write, copy and creation recipes. | Each writable or creatable extension resolves to a tested behavior. Close the per-tag and per-variant operation gaps before claiming parity for a format. |
| 5. Remaining readable formats and workflows | Cover RIFF/audio metadata, Ogg/FLAC, EBML, other video and timed telemetry, ZIP and packaged documents, legacy office formats, web/text, fonts, executables, medical and scientific formats. Complete composite, enrichment, tag selection, filesystem and batch workflows. | Every reference handler and subtype has a corpus or a spec-backed fixture, a read comparison, and the appropriate refusal or write tests. Cover platform-dependent operations on their reference platforms. |
| 6. Release audit | Run the whole differential matrix, payload checks, malformed-input tests, and large-file tests. Review the public API, dependency and fixture provenance, and version upgrade process. | No unexplained reference deltas or untested advertised capabilities. Publish the versioned coverage matrix with the release. |

Milestones group work by dependency. The coverage matrix remains the source of
truth for formats and tags within each milestone. Begin with the JPEG/EXIF
vertical slice so API design, reference capture and writing can be tested
together before expanding the public surface.

## current state

Milestones 0 and 1 and the milestone 2 base gate are complete. Every
still-image format in milestone 2 has
a native handler, and every writable carrier passes the create, replace,
delete and no-op matrix for each metadata family the reference writes there.
Variant depth and open namespace and tag coverage are recorded separately in
the [implementation handoff](handoff.md), and every deferred item with its
location and completion check is in [deferred work](deferred.md). Follow
[the current handoff](handoff.md#where-to-pick-up) to close the non-camera
milestone 2 backlog, then finish non-camera milestone 4. Milestone 3 is paused.

## references

- [ExifTool 13.64 source and upstream fixtures](https://github.com/exiftool/exiftool/tree/13.64)
- [ExifTool library API](https://exiftool.org/ExifTool.html)
- [ExifTool application documentation](https://exiftool.org/exiftool_pod.html)
- [ExifTool tag tables](https://exiftool.org/TagNames/)
- [ExifTool conversion stages](https://exiftool.org/under.html)
