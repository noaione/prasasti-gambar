# conformance and fixtures

## reference

Use ExifTool 13.70 from the repository root at
`sandbox/exiftool-13.70/exiftool`. It corresponds to [upstream revision
`a990b69be950be44677e70a216420584e1d13685`](https://github.com/exiftool/exiftool/tree/a990b69be950be44677e70a216420584e1d13685).
Check `-ver` before each run. Set `LC_ALL=C` and `TZ=UTC`, replace
user configuration with `-config` as the first CLI option (the harness passes
[toolkit.config](../conformance/toolkit.config), which makes the reference name
`prasasti-gambar x.y.z` as the XMP toolkit, as the library does), and record the
OS, Perl version, optional modules, and reference data. Extraction modes that
depend on optional resources get their own profiles and fixtures.

The [extension baseline](exiftool-13.70-formats.tsv) comes from
`Image::ExifTool::GetFileType`, `CanWrite`, and `CanCreate`. The read and write
columns were checked against `-listf` and `-listwf`. Detection candidates are
extension-based hints from the API. Record detected formats from real inputs
and test creation recipes separately. Use `-listx` for a versioned tag inventory
with namespace, group, type, and writable flags. Inventory options and tag
exceptions from the API documentation and upstream tests.

## run the harness

Run from the workspace root with Python 3.12 or newer and Perl. The reference
path is a full ExifTool distribution with its `lib`, `t` and `html` directories.
Use `--reference` to supply another path to version 13.70. The commands write
generated files under the ignored `sandbox/prasasti-gambar-conformance` directory.

```sh
harness=crates/prasasti-gambar/conformance/run.py
python3 "$harness" inventory
python3 "$harness" capture
python3 "$harness" capture --suite native-raw
python3 -m unittest discover -s crates/prasasti-gambar/conformance
```

- `inventory` verifies the extension baseline and emits the full
  `tags.xml` from `-listx`, a table summary, and `inventory.json` with tagged
  options, optional modules and data availability, and upstream fixture, script,
  and expected-output hashes.
- `capture` stages inputs in a fresh scratch directory, verifies each copied
  input's hash, and writes a report even when an individual fixture is missing or
  invalid. Use `--case` to select particular IDs and `--output` to name a
  second capture. The upstream cases are defined in
  [cases.json](../conformance/cases.json). Native RAW cases come from the RAW
  manifest and use IDs such as `native-1116`.
- `compare REFERENCE.json CANDIDATE.json` checks the same case IDs, capability
  and inputs, and the complete observation. Missing, unexpected, unavailable,
  and different cases all cause a nonzero exit. To check reference stability,
  compare two independently generated captures of the same suite.

### comparison record

Schema version 1 uses a top-level `schema_version` and `cases` array. Each
case has an `id`, a `status`, and a `capability` containing the extension,
detected format, variant, metadata family, operation, and profile. A captured
case has `inputs` keyed by fixture path and an `observation` with these fields:

| Operation | Observation |
| --- | --- |
| Metadata read | `outcome`, stderr `diagnostics`, and ordered `tags` as `[key, value]` pairs. ExifTool's projected warning and error tags are included. |
| Binary read | `outcome`, stderr `diagnostics`, and `binary` with `bytes` and `sha256`. |
| Write or create | `outcome`, stderr `diagnostics`, `outputs` mapping filenames to byte counts and SHA-256 digests, and a grouped numeric `readback` of the target where present. Outputs include backup files and sources remaining in the scratch directory. |

Structured objects use `{"fields": [[key, value], ...]}` to preserve field
order and occurrences. Write cases pass structure values to the adapter in
the same form. Lists use ordinary JSON arrays. `evidence` holds the
oracle's arguments, exit codes, and write summary for reproduction. A
candidate needs the comparison fields and can omit oracle evidence and
environment information. Each capture also lists advertised extensions
without a positive reference observation in that run. These lists measure
case omissions. A reference observation by itself establishes no Rust parity.

## still-image suite

Run from the workspace root to build the test-only adapter and compare the
native library with fresh ExifTool observations.

```sh
cargo build -p prasasti-gambar --example jpeg_conformance
python3 crates/prasasti-gambar/conformance/jpeg_suite.py
cargo test -p prasasti-gambar
```

The suite records its scope with each case. Default reads on compound
fixtures select named JPEG and EXIF fields. Grouped reads cover EXIF and
the declared JPEG fields and composites. One JFXX extraction excludes
the unrelated IPTC/XMP synchronization warning. The invalid IFD1 thumbnail
case compares the actual binary-extraction warning and empty result.

The `jpeg-irb-*` cases read APP13 Photoshop resources and IPTC in both
numeric and display modes on five fixtures, plus a default read that checks
duplicate-tag precedence between JFIF and Photoshop resolution. They compare
read warnings as `ExifTool:Warning` tags. IPTC from JPEG trailers
(`IPTC2`/`IPTC3`) and `ExifTool.jpg`'s trailer comment are excluded until
trailers are read.

The `jpeg-icc-*` cases read the ICC profiles of `XMP.jpg` and `ExifTool.jpg`
in both modes.

The `jpeg-xmp-*` cases read the XMP of six fixtures in both modes, including
UTF-16 XMP, extended XMP and structures. The reference runs with `-struct`,
so the adapter reports XMP lists as lists even with one item and structures
as `fields`.

The `xmp-*` edits create XMP in files with and without other metadata, replace
simple, list and lang-alt values, add a language, delete values, rewrite
extended XMP and create it for a packet larger than one segment. Each output
must match the reference byte for byte; the adapter writes the reference's
toolkit name for that.

The `jpeg-trailer-*` cases read the AFCP, FotoStation and PhotoMechanic
fixtures, and the `trailer-*` edits grow the header of those files so the
trailers move; the AFCP block is written again at its new offset and must
match the reference byte for byte.

The `tiff-*` cases read `ExifTool.tif`, `GeoTiff.tif` and `BigTIFF.btf`
in both modes: IFD0 tags, the IPTC, ICC and XMP blocks it carries, and the
image size composites.

The `tiff-*` edits set, create and remove EXIF and XMP tags in `ExifTool.tif` and
`GeoTiff.tif`; the rewritten file must match the reference byte for byte.
The adapter lists File tags first and then each family 1 group in the order
the reader first found it, which is the reference's order.

The `dng-*` cases read `DNG.dng` in both modes, including the Canon maker
note in its DNGPrivateData, and set IFD0 `Artist`. The `matrix-dng-*` rows
edit every family the reference writes there. The rebuilt `ThumbnailTIFF`
and the maker-note and lens composites are excluded until they are built.

The `raw-*` cases read upstream camera RAW fixtures in both modes with the
same scope as the DNG cases. `cr2-artist` and the `matrix-cr2-*` rows edit
`CanonRaw.cr2`, whose header and trailing data must survive byte for byte.

The `jpeg-mpf-*` cases read the MPF index of `ExifTool.jpg`; that fixture is
cut short, so its preview image is checked by `tests/all/jpeg.rs` on a built
file instead, together with an EXIF edit that must match the reference's
bytes.

The `xmp-sidecar-*` cases read eight `.xmp` fixtures and edit two: replace a
value, edit several namespaces at once, remove a list and remove an absent
tag. Sidecar outputs are compared whole. Creating a sidecar from nothing is
checked by `tests/all/sidecar.rs` against a file the reference wrote.

The `icc-*` edits embed `ICC_Profile.icc` into files with and without other
metadata, replace an existing profile, delete one and delete an absent one.
They also compare the reference's deletion warning.

The `iptc-*` edits cover replacement in place, list replacement, appended
datasets, creation of APP13 with and without existing EXIF, removal, an
absent removal, date, time and digit conversions, and a combined EXIF and
IPTC plan. Their preservation check also skips the Photoshop APP13 segment.
Readback compares the composites derived from IPTC and the SubSec ones;
most MakerNote composites are not built yet.

Each edit compares the full output digest and grouped numeric readback.
The TIFF EXIF-clear cases check that the ExifIFD is removed and that
the image directories, GPS, and strip bytes are retained. A TIFF with no
ExifIFD is copied unchanged.

Independent checks compare JPEG scan bytes and unrelated header segments,
TIFF strips and tiles, PNG/APNG image chunks, GIF image and control blocks,
WebP image chunks, JP2 and JXL codestream boxes, HEIF image media, and
SlimHEIF image and codec configuration bytes. The tests also exercise
two-page TIFF, APNG, conventional AVIF, and simple lossless WebP with the
small fixtures in `tests/data`.

The reference uses its optional `Compress::Zlib` module for PNG profile
compression. Pass `--with-brotli` to include compressed JPEG XL metadata reads, edits
and deletion. Those cases require ExifTool's optional `IO::Compress::Brotli`
and `IO::Uncompress::Brotli` modules on Perl's search path. The harness
uses an existing `sandbox/prasasti-gambar-perl/lib/perl5` installation by
default. Set `PERL5LIB` to use a different installation.
Scoped exclusions are part of each case. The IPTC time-write cases set
`TZ` for both tools and compare the current local offset and dated times
on either side of daylight-saving changes.

The `matrix-*` cases create, replace and delete each metadata family on each
writable still-image carrier, plus a no-op. A case may carry `setup`: reference
arguments that prepare the target before the step under test. The harness
records the prepared digest at capture and requires the candidate's prepared
file to match it, so only the step under test is compared.

Grouped profiles other than `jpeg-duplicates-*` keep one tag per family 1
group and name, the last one found, as the reference does without `-a`.
The library itself keeps every occurrence.

The copy case stages the backup in the driver. Filesystem publication and
backup policy are future library work. Both snapshots are saved in
`sandbox/prasasti-gambar-conformance/jpeg`. Use `--case` for a single scenario
or `--adapter` for a non-default Cargo target directory.

## local corpus

| Set | Location | Scope |
| --- | --- | --- |
| Reference fixtures | `sandbox/exiftool-13.70/t/images` | 201 bundled fixture files pinned in the [upstream fixture manifest](upstream-fixtures.tsv). The accompanying 117 Perl test scripts and their expected outputs supply read, edit and create scenarios. Carry applicable scenarios into the differential suite. |
| MakerNote JPEGs | `sandbox/exiftool-raw-collection/makernotes-jpeg` | All 109 archives from the [ExifTool sample page](https://exiftool.org/sample_images.html) are saved in `makernotes-archives` and pinned in [the archive manifest](makernotes-archives.tsv). They hold 7,119 files named `.jpg`. ExifTool identifies 7,118 replacement JPEGs with original camera metadata and reports one empty `FujiFilmISPro.jpg`. Keep that file as a negative case. |
| Native camera RAW | `sandbox/exiftool-raw-collection/native-raw` | 34 files from the [PIXLS.US RAW collection](https://raw.pixls.us/) selected from rows marked [CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/). [The RAW manifest](native-raw.tsv) records the source, published SHA-256, byte count, model, variant and ExifTool's detected type. It includes CR2/sRAW, CR3/CRAW, RAF variants, proprietary RAW and DNG. The `3978.dng` entry is identified as JPEG and exercises extension/signature disagreement. |

Both download sets and their extracted files live in the ignored sandbox.
The differential suite accepts `--with-makernotes` to include the camera
samples pinned in [makernotes-reads.tsv](makernotes-reads.tsv), and
`--with-native-raw` to compare grouped numeric and display reads of the 34
files in [native-raw.tsv](native-raw.tsv). Use
`--corpus PATH` if these extracts are stored outside the default location.
The native set is 759 MB and the MakerNote archives are 159 MB before
extraction. Expand the RAW set by detected subtype and write policy, with
particular attention to legacy families missing from the native set such as
K25, MEF, and RWZ. Use the compact upstream samples where available, add
redistributable native fixtures, and record coverage gaps by subtype. Keep
originals immutable during tests and take disposable copies for every write.

### restore the local corpus

Run from the repository root with Python 3.12 or later and `curl`. The command
uses existing files when present and checks every input against its manifest.
If a publisher changes a file, review the change and its provenance before
updating the pinned hash.

```sh
python3 - <<'PY'
import csv
import hashlib
from pathlib import Path
import subprocess
import tarfile

docs = Path("crates/prasasti-gambar/docs")
root = Path("sandbox/exiftool-raw-collection")
for manifest in ("makernotes-archives.tsv", "native-raw.tsv"):
    with (docs / manifest).open(newline="") as rows:
        for row in csv.DictReader(rows, delimiter="\t"):
            path = root / row["path"]
            path.parent.mkdir(parents=True, exist_ok=True)
            cached = path.exists()
            candidate = path if cached else path.with_suffix(path.suffix + ".part")
            if not cached:
                subprocess.run(
                    ["curl", "-fLsS", "--retry", "3", "-o", candidate, row["url"]],
                    check=True,
                )
            with candidate.open("rb") as stream:
                digest = hashlib.file_digest(stream, "sha256").hexdigest()
            if digest != row["sha256"] or candidate.stat().st_size != int(row["bytes"]):
                raise SystemExit(f"Fixture differs from its manifest: {candidate}")
            if not cached:
                candidate.replace(path)
            if manifest == "makernotes-archives.tsv":
                dest = root / "makernotes-jpeg" / path.name.removesuffix(".tar.gz")
                with tarfile.open(path) as archive:
                    members = archive.getmembers()
                    if any(not (member.isdir() or member.isfile()) for member in members):
                        raise SystemExit(f"Unexpected archive member: {path}")
                    archive.extractall(dest, members=members, filter="data")
PY
```

## read comparisons

For each case record the fixture hash, read options, format and MIME type,
ordered tag occurrences, diagnostics and status. Include default selection
and ordering, grouped duplicates, unknown tags, composites, embedded
documents, and explicit binary capture. Compare decoded raw values, converted
values and display values separately. Preserve array order, duplicate tags,
rational numerators and denominators, and structured XMP field identities.

Run the command below in both numeric and display modes by running it with and
without `-n`. Group families disambiguate occurrences, and `JSONQ` prevents
the CLI from coercing numeric-looking text to JSON numbers. Run a separate default extract
for tag selection and display precedence. The project's comparison records
need an ordered occurrence stream. Use an oracle adapter over the Perl API for
raw values, ordering, or identity that the CLI JSON projection cannot preserve.
Compare binary output using explicit `-b` selectors and record byte lengths
and SHA-256.

```sh
export LC_ALL=C TZ=UTC
oracle=./sandbox/exiftool-13.70/exiftool
"$oracle" -config '' -ver
"$oracle" -config '' -j -a -G0:1:2:3:4:5:6:7:8:9 -s -struct \
  -api StructFormat=JSONQ -n sandbox/exiftool-13.70/t/images/Canon.jpg
```

Normalize declared environmental fields, such as source path, access time or
platform-specific file permissions, only in tests for embedded metadata.
Verify those fields independently in controlled filesystem cases. Preserve
ExifTool warnings, missing tags, different values, and a change in precedence
as comparison outcomes. Record the mode and context when the reference emits
multiple tags with identical names or distinguishes absent and empty values.

## write comparisons

Use identical starting bytes in independent scratch paths. Run the same
operations and options through both implementations, then compare:

1. Status, diagnostics, and filesystem effects under the specified policy.
2. Full output bytes or their SHA-256 digests. Control volatile inputs and
   document any proven nondeterministic reference fields with dedicated
   assertions. Unexplained byte differences fail deterministic cases.
3. ExifTool reads of both files and prasasti-gambar reads of both files under the
   same extraction profiles. Compare the edited values and surrounding metadata.
4. The relevant unchanged ranges or payload digests, including compressed
   images, RAW strips or tiles, previews, media tracks, and opaque blocks.
   Use ExifTool's `ImageDataHash` where supported and independent range checks
   where needed. Test what the reference actually preserves, including its
   documented changes to layout, padding, or trailers.

Test explicit and preferred-group writes, creation, replacement, append and
removal, tag copy, group deletions, conflicting operations, malformed data,
read-only cases and repeated edits. Determine updated or unchanged status
from ExifTool. Assigning the same `IFD0:Artist` twice to the bundled JPEG was
observed to report an update twice.

## test tiers and reporting

- Run small synthetic and approved fixture tests through `cargo test -p
  prasasti-gambar`, with formatter and Clippy checks. Add a minimal regression case
  for each fixed parsing, conversion or write bug.
- Run a pinned reference suite against upstream fixtures, then a separate
  extended suite for every MakerNote JPEG and the native RAW set. An explicitly
  requested reference run fails if the oracle or required fixtures are missing.
  Run filesystem profiles on Linux, macOS and Windows where applicable.
- Maintain rows keyed by format, variant, metadata family, operation, and
  option profile. Track passed, mismatched, unimplemented, missing fixture,
  and reference unavailable separately. Attach a reproducible command and
  fixture hash to each mismatch.
- Exercise corrupt files, truncated offsets, recursive inputs, decompression
  limits, and write failures. Use fuzzing and large-file runs to check that
  traversal and allocation stay bounded and path updates retain originals on
  failures before publication.
- Treat an oracle upgrade as a new baseline. Rebuild inventories and snapshots,
  classify upstream differences, and review them before updating fixtures or
  changing prasasti-gambar behavior.

## references

- [ExifTool API documentation](https://exiftool.org/ExifTool.html)
- [ExifTool application options](https://exiftool.org/exiftool_pod.html)
- [ExifTool data hash tag](https://exiftool.org/TagNames/Extra.html)
