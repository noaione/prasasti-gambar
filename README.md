# prasasti-gambar

![rust powered](https://img.shields.io/badge/_-rust_powered-%23F74C00?logo=rust&labelColor=%23000)
![python minimum](https://img.shields.io/python/required-version-toml?tomlFilePath=https%3A%2F%2Fraw.githubusercontent.com%2Fnoaione%2Fprasasti-gambar%2Frefs%2Fheads%2Fmaster%2Fcrates%2Fprasasti-gambar-python%2Fpyproject.toml)
![version](https://img.shields.io/endpoint?url=https%3A%2F%2Fpypi.serik.at%2Fapi%2Fbadges%2Fversion%2Fprasasti-gambar)
[![License](https://img.shields.io/github/license/noaione/prasasti-gambar)](https://github.com/noaione/prasasti-gambar/blob/master/LICENSE)
[![CI](https://github.com/noaione/prasasti-gambar/actions/workflows/ci.yml/badge.svg)](https://github.com/noaione/prasasti-gambar/actions/workflows/ci.yml)

exiftool-like image and sidecar metadata reader, writer, stripper, and sidecar
builder in pure Rust, with a typed Python package (`prasasti_gambar`) on top.
behaviour follows ExifTool 13.70 without decoding pixel data, spawning external
binaries, or importing Pillow or NumPy.

- `crates/prasasti-gambar`: the pure Rust library, see
  [its readme](https://github.com/noaione/prasasti-gambar/blob/master/crates/prasasti-gambar/README.md).
- `crates/prasasti-gambar-python`: the Python bindings (`prasasti-gambar` on the
  index, imported as `prasasti_gambar`).

> **serik.at image toolkit**
>
> part of the `serik.at image toolkit`:
> - [gambaran](https://github.com/noaione/gambaran-python) — image decoding, conversion, resizing, colour management, and HDR mapping
> - [goresan](https://github.com/noaione/goresan-python) — manga page analysis, filtering, and optional Vulkan acceleration
> - [pemulih-gambar-rt](https://github.com/noaione/pemulih-gambar-rt) — upscaling and restoration inference with CUDA/HIP/Vulkan backends
> - [lukisan](https://github.com/noaione/lukisan-python) — still-image encoding, optimization, and SSIMULACRA2 scoring
> - [prasasti-gambar](https://github.com/noaione/prasasti-gambar) *(this project)* — (*experimental*) exiftool-like image metadata reader and writer in pure Rust

## installation

`prasasti-gambar` requires Python 3.12 or newer (including free-threaded
CPython 3.14t and 3.15+) and is published to the
[serik.at package index](https://pypi.serik.at/simple/):

```sh
pip install --index-url https://pypi.serik.at/simple/ prasasti-gambar
```

prebuilt wheels are provided for Linux `x86_64` (glibc and musl), macOS `arm64`,
and Windows `x64`.

## quickstart

```python
from pathlib import Path
import prasasti_gambar
from prasasti_gambar import Edit, KeepIcc

# read metadata from a path or bytes without decoding pixels
meta = prasasti_gambar.read_path("photo.jpg")
artist = meta.get("IFD0:Artist")
if artist is not None:
    print(artist.value, artist.display_value)

# edit EXIF, XMP, and IPTC in memory or atomically on disk
raw = Path("photo.jpg").read_bytes()
edited = prasasti_gambar.rewrite(
    raw,
    {
        "IFD0:Artist": "Ada Lovelace",
        "XMP:Title-fr": "Bonjour",
        "IPTC:Keywords": ["rust", "python"],
    },
)
print(edited.changed, len(edited.data))

# strip writable metadata while keeping non-sRGB ICC profiles (e.g. Display P3)
prasasti_gambar.strip_path(
    "photo.jpg",
    "stripped.jpg",
    keep_icc=KeepIcc.FOREIGN,
    preserve_timestamps=True,
)

# create a standalone metadata sidecar ("xmp", "exif", "exv", "icc", "mie")
xmp = prasasti_gambar.create_sidecar([Edit.set("XMP:Creator", ["Ada"])], format="xmp")
```

## formats and metadata

- **metadata families:** EXIF (`IFD0`, `ExifIFD`, `GPS`, `InteropIFD`, `IFD1`,
  `SubIFD`), IPTC-IIM, Photoshop IRB (including `IPTCDigest`), XMP / Extended XMP
  (structures, lists, lang-alt, and shifts), ICC profiles, JUMBF/C2PA manifests,
  SEAL (read), vendor MakerNotes, and ExifTool-compatible composites.
- **writable still images and documents:** JPEG (`MPO`, `JPS`), Classic TIFF,
  Adobe DNG (partial), HD Photo / JPEG XR (`HDP`, `JXR`, `WDP`, partial),
  PNG / APNG / MNG / JNG, GIF, WebP, JPEG 2000 (`JP2`, `JPH`, `JPM`),
  JPEG XL (container and wrapped codestreams), HEIF / HEIC / AVIF / SlimHEIF (`mini`),
  FLIF, Photoshop (`PSD`, `PSB`, `PSDT`), InDesign (`IND`, `INDD`, `INDT`),
  PostScript (`PS`, `EPS`, `AI`), PDF (`PDF`, `AI`), `MIE`, and Netpbm (`PBM`, `PGM`, `PPM`).
- **sidecars and trailers:** read, edit, strip, and create `XMP`, `NKSC`, `NXD`,
  `EXIF`, `EXV`, and `ICC`/`ICM` sidecars (plus `MIE` creation); edit and delete
  trailers (`MIE`, `AFCP`, `FotoStation`, `PhotoMechanic`, `Vivo`, `OnePlus`,
  `Google`, `Samsung`).
- **read-only formats:** legacy rasters and HDR formats (`BMP`, `ICO`, `CUR`,
  `PCX`, `BPG`, `PGF`, `HDR`, `OpenEXR`, `XCF`, `DPX`, `MIFF`, `XISF`, `WPG`,
  `PSP`, `PCD`, `PMP`, `PICT`, `QTIF`), `MSF3`, `ITC`, `CZI`, `LIF`, `NKA`,
  `MRC`, `COS`/`NEWER`, `ONP`, `FITS`, `PFM`, `DICOM`/`ACR-NEMA`, BigTIFF,
  bare `J2C`/`JPC`, fragmented `JPX`, camera RAW (`CR3`, `CRW`, `FLIR`/`SEQ`,
  `VRD`/`DR4`, `RAF`, `MRW`, `X3F`, `RAW`, and TIFF-based RAW variants),
  `SVG`/`INX`/`XML`, and OLE2/FlashPix compound documents.

see [supported formats](https://github.com/noaione/prasasti-gambar/blob/master/crates/prasasti-gambar/docs/formats.md)
for the complete format and capability table.

## reading, editing, and stripping

```python
import prasasti_gambar
from prasasti_gambar import Edit, MetadataGroup, ReadOptions, TagSelector, WriteOptions

read_opts = ReadOptions(filesystem_tags=True, unknown_tags=False)
meta = read_opts.read_path("photo.jpg")

iptc_city = meta.get(TagSelector("City", location="IPTC"))
ifd0_tags = meta.select_group(MetadataGroup.IFD0)

# atomic in-place rewrite with _original backup and symlink guard
write_opts = WriteOptions(new_exif_byte_order="big")
report = write_opts.rewrite_path(
    "photo.jpg",
    "photo.jpg",
    [Edit.clear_exif(), Edit.set("XMP:Title", "Example")],
    backup=True,
    preserve_timestamps=True,
    follow_symlinks=False,
)

# fault-isolated batch operations return per-path BatchResult(path, value, error)
results = prasasti_gambar.strip_batch(["a.jpg", "b.jpg"], keep_icc="foreign")
for item in results:
    print(item.path, item.ok, item.error)
```

| operation | summary |
| --- | --- |
| `read(source)` / `read_path(path)` / `read_batch(paths)` | read tags from `bytes`, `memoryview`, seekable streams, or paths (with optional `geolocation_database` enrichment) |
| `rewrite(source, edits)` / `rewrite_path(...)` / `rewrite_batch(...)` | apply mapping shorthand or `Edit` / `EditPlan` operations (`set`, `remove`, `add_items`, `remove_items`, `clear_exif`, `clear_all`, `clear_except`, `copy`) |
| `strip(source, ...)` / `strip_path(...)` / `strip_batch(...)` | strip writable metadata while keeping selected blocks or tags (`keep`, `keep_icc=False \| True \| "foreign"`) |
| `has_foreign_icc(source)` / `has_foreign_icc_path(path)` | check for a non-sRGB embedded ICC profile without decoding pixels |
| `create_sidecar(edits, format="xmp")` | build standalone `xmp`, `exif`, `exv`, `icc`, or `mie` sidecars in memory |

Stripping a JPEG keeps its HDR gain map (Ultra HDR, ISO 21496-1, Apple or
JPEG-HDR), so an HDR photo stays HDR. Pass `remove_gain_maps=True` to remove it.

- **atomic on-disk writes:** `rewrite_path` and `strip_path` write through a
  sibling temporary file and replace the destination atomically, preserving
  permissions and keeping the original file untouched when an edit makes no
  change; `backup=True`, `overwrite=False`, `preserve_timestamps=True`, and
  `follow_symlinks=False` mirror ExifTool path policies.
- **python ergonomics:** the GIL is released during Rust work, options are
  reusable frozen dataclasses (`ReadOptions`, `WriteOptions`) with `StrEnum`
  choices, errors raise `MetadataError` subclasses (`UnsupportedFormatError`,
  `InvalidMetadataError`, `UnsupportedTagError`, `InvalidTagValueError`,
  `MetadataLimitError`, `UnsafeRewriteError`), and complete `.pyi` stubs are
  shipped.

more examples and details in
[docs/metadata.md](https://github.com/noaione/prasasti-gambar/blob/master/docs/metadata.md).

## documentation

| guide | what's inside |
| --- | --- |
| [Python metadata guide](https://github.com/noaione/prasasti-gambar/blob/master/docs/metadata.md) | Python reader, rewriter, stripping, sidecar, selector, and batch examples |
| [Rust library readme](https://github.com/noaione/prasasti-gambar/blob/master/crates/prasasti-gambar/README.md) | pure Rust API, writer behaviour, and ExifTool 13.70 latency benchmarks |
| [Supported formats](https://github.com/noaione/prasasti-gambar/blob/master/crates/prasasti-gambar/docs/formats.md) | every readable, writable, partial, trailer, and sidecar format |
| [Architecture](https://github.com/noaione/prasasti-gambar/blob/master/crates/prasasti-gambar/docs/architecture.md) | Rust crate layout and internals |
| [Conformance](https://github.com/noaione/prasasti-gambar/blob/master/crates/prasasti-gambar/docs/conformance.md) | ExifTool 13.70 test oracle and fixture setup |

## building from source

**prerequisites:** Rust 1.95+ and Python 3.12+.

```sh
uv venv .venv --python 3.12
uv pip install --python .venv maturin pytest

cd crates/prasasti-gambar-python
uv run --no-project --python ../../.venv maturin develop
uv run --no-project --python ../../.venv python -m pytest -q
```

the Rust tests read ExifTool 13.70's sample files:

```sh
git clone --depth 1 --branch 13.70 https://github.com/exiftool/exiftool sandbox/exiftool-13.70
cargo test -p prasasti-gambar
```

formatting and checks use `cargo fmt --all` and `cargo clippy -- -D warnings`
for Rust, and `ruff` + `pyrefly` for Python (configured in
`crates/prasasti-gambar-python/pyproject.toml`).

## license

licensed under [MPL-2.0](https://github.com/noaione/prasasti-gambar/blob/master/LICENSE).
