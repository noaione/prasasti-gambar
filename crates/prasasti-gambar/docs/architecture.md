# rust api and internals

## library interface

The [crate README](../README.md) shows the implemented JPEG/EXIF entry points.
`read`, `read_bytes`, and `read_path` return ordered tag occurrences and
recoverable metadata diagnostics. `rewrite` takes an ordered `EditPlan` and
reports which operations applied. A successful assignment of an existing
value can report an update with identical output bytes.

`ReadOptions::filesystem_tags` includes filesystem pseudo-tags in `read_path`.
The reader captures them from the open file before reading the metadata.
The result includes the path name and directory, size, modification and access
times, and platform-specific inode or creation time and permissions where
implemented. Tags belong to the `File:System` group.

### design through later milestones

- Accept seekable input through `Read + Seek`, with slice and path entry points.
  Path entry points supply the filename hint and filesystem context. A buffer
  caller can supply the hint explicitly. Seek beyond metadata as needed and copy
  large unchanged ranges in bounded chunks.
- Return a `Result` for fatal failures and retain warnings and recoverable
  format errors alongside metadata or write results. Carry stable diagnostic
  categories, location and tag context, and the reference wording where parity
  requires it.
- Preserve ordered tag occurrences. Identify them by name, native ID, group
  families, embedded document and duplicate instance. Support unqualified
  selection with ExifTool's precedence as well as group-qualified selection and
  iteration over all matches.
- Keep stored bytes or lazy byte ranges, decoded raw values, converted values
  and display values distinct. Model signed and unsigned numbers, exact
  rationals, text, bytes, lists, ordered structures and language alternatives.
  Preserve unknown native IDs and raw data. Keep application export formatting
  outside the core value model.
- Use an ordered edit plan with typed set, remove, clear group, list add/remove,
  copy, and transform operations. Resolve write targets using the detected
  format, requested group and edit policy. Carry distinct input modes for
  typed converted values and ExifTool-compatible display values when inverse
  conversion differs. Report the status and diagnostics of each requested edit.
- Support creating sidecars through an explicit target format. For filesystem
  updates, stage the result in the destination directory, then publish with the
  requested replacement, backup and timestamp policy. Test symlinks, destination
  conflicts, and platform-dependent behavior through path entry points, which
  also handle filesystem pseudo-tags. A caller-supplied writer has normal Rust
  I/O failure semantics and may contain partial output if writing fails.

## internal boundaries

| Component | Responsibility |
| --- | --- |
| Input and detection | Check signatures and bounds; apply extension hints with reference precedence; distinguish malformed, unsupported and unknown files; expose checked ranges for nested containers. |
| Container handlers | Locate metadata blocks and payloads; enumerate embedded documents; record byte order, references, placement and integrity fields for rewriting. Assign handlers to container families and keep variant-specific rules local. |
| Metadata codecs | Parse and serialize TIFF/Exif, XMP, IPTC, ICC, IRB and other metadata families independently of the outer carrier. Preserve opaque bytes, byte order, duplicate fields, and ordering when the reference preserves them. |
| Tag catalog and conversions | Resolve IDs within a namespace/table and optional model conditions. Carry cardinality, groups, read/write flags, preferred location and other policy. Use data tables for mappings and typed Rust functions for conversions, dependency-based composites, and vendor quirks. |
| Edit planner and writer | Resolve the full edit sequence before writing. Choose the applicable update or creation policy, plan changes to ranges and offsets, and regenerate only the structures the reference rewrites. Preserve untouched payloads when the reference does. |
| Compatibility and conformance | Map documented ExifTool operations to native options and project results for comparison. Keep reference-process invocation and corpus I/O in test tooling. The library and its build run as Rust without Perl. |

Keep parser offsets relative to explicit bases and validate them before use.
Handle cycles in IFD chains, nested boxes and archives, oversized declared
lengths, and truncated input with checked arithmetic and bounded traversal.
Expose resource limits for untrusted or very large inputs and record any
limit-triggered comparison separately from a behavioral match. Implement
incremental PDF updates, TIFF/MakerNote relocation, and container size or
checksum updates in their own writers. Run data-preservation checks outside
the tag reader so a shared parser mistake cannot validate its own output.

## code markers

- `// shortcut: ...` marks an intentional simplification, skipped field, or
  temporary limit that future work should revisit.
- `// alignment: ...` marks behavior deliberately matched to an ExifTool quirk,
  omission, or refusal even though `prasasti-gambar` could handle the case more
  broadly, so later work can decide whether to diverge and improve on it.

## source and dependencies

Use public format specifications, fixture observations, and documented
ExifTool behavior as references. Write the parsers, conversions, and writers
in Rust. Evaluate Rust dependencies for low-level tasks such as decompression,
XML handling and checksums against preservation, platform support, and
licensing requirements.

The crate is MPL-2.0. ExifTool is distributed under Perl's licensing terms.
Record provenance for tag data and fixtures and review the terms before
checking in or redistributing upstream tables, code, or fixture derivatives.
The compatibility harness can query the external reference locally to produce
test observations and versioned inventories. [ExifTool 13.64 license terms](https://github.com/exiftool/exiftool/blob/13.64/README#L171)

The JPEG and EXIF implementation uses the standard marker layout, TIFF
directory types and Exif tag definitions. [ITU-T JPEG APP marker assignments](https://www.itu.int/epublications/publication/itu-t-t-86-v2-2024-02-information-technology-digital-compression-and-coding-of-continuous-tone-still-images-appn-markers),
[CIPA Exif standards](https://www.cipa.jp/e/std/std-sec.html)
