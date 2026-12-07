# reading and editing metadata

`prasasti_gambar.metadata` exposes the native `prasasti-gambar` metadata reader, rewriter,
and sidecar builder without importing Pillow or spawning external tools:

```python
import prasasti_gambar
from prasasti_gambar import metadata

# Read from bytes, memoryview, binary file objects, or filesystem paths
meta = metadata.read_path("photo.jpg")
artist = meta.get("IFD0:Artist")
if artist is not None:
    print(artist.value, artist.display_value)

# Rewrite using mapping shorthand or explicit Edit objects
result = prasasti_gambar.rewrite(
    open("photo.jpg", "rb").read(),
    {
        "IFD0:Artist": "Ada Lovelace",
        "XMP:Title-fr": "Bonjour",
        "IPTC:Keywords": ["rust", "python"],
    },
)
print(result.changed, len(result.data))

# Atomic on-disk update (source and destination may match)
report = metadata.rewrite_path(
    "photo.jpg",
    "photo.jpg",
    [metadata.Edit.clear_exif(), metadata.Edit.set("XMP:Creator", ["Ada"])],
    preserve_timestamps=True,
)

# Clear all writable metadata while keeping selected blocks or tags
result = metadata.rewrite(
    open("photo.jpg", "rb").read(),
    [metadata.Edit.clear_except(["ICC_Profile", "Artist"])],
)

# Batch-strip workflow matching exiftool -all= with conditional ICC retention
# ("foreign" preserves non-sRGB profiles such as Display P3 or Dot Gain)
metadata.strip_path(
    "photo.jpg",
    keep_icc=metadata.KeepIcc.FOREIGN,
    preserve_timestamps=True,
)

# Inspect whether an image carries a non-sRGB ICC profile without decoding pixels
has_foreign = metadata.has_foreign_icc_path("photo.jpg")

# Standalone metadata sidecars ("xmp", "exif", "exv", "icc", "mie")
xmp = prasasti_gambar.create_sidecar({"XMP:Title": "Sidecar"}, format="xmp")

# Selection by family-1 location, embedded document path, group, or native ID
iptc_city = meta.get(metadata.TagSelector("City", location="IPTC"))
main_only = meta.select(metadata.TagSelector("Artist", document_path=[]))
ifd0_tags = meta.select_group(metadata.MetadataGroup.IFD0)
unique = meta.unique_tags()

# Geolocation city/region enrichment using an ExifTool Geolocation.dat database
enriched = metadata.read_path(
    "photo.jpg",
    filesystem_tags=True,
    geolocation_database="/path/to/Geolocation.dat",
)

# Path policies: _original backups, create-only safety, symlink guard, and writable System tags
metadata.rewrite_path(
    "photo.jpg",
    "photo.jpg",
    {"System:FileModifyDate": "now", "IFD0:Artist": "Ada"},
    backup=True,
    follow_symlinks=False,
)

# Fault-isolated batch operations (per-item BatchResult(path, value, error))
reads = prasasti_gambar.read_batch(
    ["a.jpg", "missing.jpg"],
    geolocation_database="/path/to/Geolocation.dat",
)
rewrites = metadata.rewrite_batch(
    [("a.jpg", "a_out.jpg"), ("b.jpg", "b_out.jpg")],
    {"IFD0:Artist": "Ada"},
    backup=True,
    overwrite=False,
)
strips = metadata.strip_batch(["a_out.jpg", "b_out.jpg"], keep_icc="foreign")
```

Top-level aliases (`prasasti_gambar.read`, `prasasti_gambar.read_path`,
`prasasti_gambar.read_batch`, `prasasti_gambar.rewrite`,
`prasasti_gambar.rewrite_path`, `prasasti_gambar.rewrite_batch`,
`prasasti_gambar.strip`, `prasasti_gambar.strip_path`,
`prasasti_gambar.strip_batch`, `prasasti_gambar.has_foreign_icc`,
`prasasti_gambar.has_foreign_icc_path`, `prasasti_gambar.create_sidecar`), `BatchResult`,
`ReadOptions`, `WriteOptions`, enums (`MetadataGroup`, `MetadataByteOrder`,
`SidecarFormat`, `EditOutcome`, `KeepIcc`), and error types (`MetadataError`
subclasses) are exported directly on `prasasti_gambar`.
