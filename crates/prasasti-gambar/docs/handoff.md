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

## resume at milestone 1

Wait for the maintainer to resume, then start the JPEG/EXIF vertical slice
described in [the plan](README.md). The Rust crate still contains its original
stub. Use the existing `jpeg-default`, `jpeg-gps-numeric` and
`jpeg-thumbnail` cases to constrain the first native reader. Add a
test-only adapter that emits the documented comparison record from Rust
results and compare it with fresh reference captures. Expand the JPEG matrix
to cover the milestone gate before advancing. Reuse the existing set, copy
and absent-delete cases as the writer comes online. Update this handoff after
each milestone and stop at the milestone boundary.
