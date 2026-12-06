"""Image and sidecar metadata reading, rewriting, and creation via metagambar."""

from __future__ import annotations

from dataclasses import dataclass
from typing import TYPE_CHECKING, Any

from jixelli._jixelli import (
    Diagnostic,
    Edit,
    EditPlan,
    Metadata,
    Rational,
    Tag,
    TagSelector,
    WriteReport,
    WriteResult,
)
from jixelli._jixelli import (
    create_sidecar as _create_sidecar,
)
from jixelli._jixelli import (
    has_foreign_icc as _has_foreign_icc,
)
from jixelli._jixelli import (
    has_foreign_icc_path as _has_foreign_icc_path,
)
from jixelli._jixelli import (
    read_metadata as _read_metadata,
)
from jixelli._jixelli import (
    read_metadata_path as _read_metadata_path,
)
from jixelli._jixelli import (
    rewrite_metadata as _rewrite_metadata,
)
from jixelli._jixelli import (
    rewrite_metadata_path as _rewrite_metadata_path,
)
from jixelli._jixelli import (
    strip_metadata as _strip_metadata,
)
from jixelli._jixelli import (
    strip_metadata_path as _strip_metadata_path,
)
from jixelli._util import native, resolve
from jixelli.enums import (
    EditOutcome,
    KeepIcc,
    MetadataByteOrder,
    MetadataGroup,
    SidecarFormat,
)

if TYPE_CHECKING:
    from collections.abc import Iterable, Mapping, Sequence
    from os import PathLike
    from typing import BinaryIO

    MetadataSource = bytes | bytearray | memoryview | BinaryIO
    PathInput = str | PathLike[str]
    EditItem = Edit | tuple[TagSelector | str, Any]
    EditInput = EditPlan | Edit | Mapping[TagSelector | str, Any] | Sequence[EditItem]
    KeepSelector = TagSelector | MetadataGroup | str
    KeepInput = KeepSelector | Iterable[KeepSelector] | None

__all__ = [
    "Diagnostic",
    "Edit",
    "EditOutcome",
    "EditPlan",
    "KeepIcc",
    "Metadata",
    "MetadataByteOrder",
    "MetadataGroup",
    "Rational",
    "ReadOptions",
    "SidecarFormat",
    "Tag",
    "TagSelector",
    "WriteOptions",
    "WriteReport",
    "WriteResult",
    "create_sidecar",
    "has_foreign_icc",
    "has_foreign_icc_path",
    "read",
    "read_path",
    "rewrite",
    "rewrite_path",
    "strip",
    "strip_path",
]


@dataclass(frozen=True, slots=True, kw_only=True)
class ReadOptions:
    """Every option accepted when reading metadata."""

    unknown_tags: bool = False
    filesystem_tags: bool = False
    """Expose unrecognized tags and extract previews from PICT opcodes."""
    extract_xml_blocks: bool = False
    """Return complete XML boxes in JPEG 2000 metadata."""
    extract_jumbf_blocks: bool = False
    """Include raw JUMBF box payloads from JPEG, GIF, PNG, and WebP."""
    extract_geo_tiff_blocks: bool = False
    """Include original GeoTIFF directory and parameter blocks."""
    extract_exr_parts: bool = False
    extract_mrc_frames: bool = False
    """Include metadata from every part of a multipart OpenEXR image."""
    extract_xisf_structures: bool = False
    """Include structured XISF tags alongside their flattened properties."""
    max_metadata_bytes: int = 16 * 1024 * 1024
    """Maximum metadata bytes read, including decoded compressed metadata."""

    def to_native(self) -> dict[str, Any]:
        """Converts the options into the dictionary the native module expects."""
        return native(self)

    def read(self, source: MetadataSource) -> Metadata:
        """Reads metadata from bytes-like data or a seekable binary stream."""
        return _read_metadata(source, self.to_native())

    def read_path(self, path: PathInput) -> Metadata:
        """Reads metadata from a filesystem path."""
        return _read_metadata_path(path, self.to_native())


@dataclass(frozen=True, slots=True, kw_only=True)
class WriteOptions:
    """Every option accepted when rewriting metadata or creating sidecars."""

    new_exif_byte_order: MetadataByteOrder | str = MetadataByteOrder.BIG
    """Byte order for newly created EXIF directories; existing EXIF preserves its own."""
    xmp_toolkit: str | None = None
    """Value written to ``x:xmptk`` when rewriting XMP; ``None`` uses metagambar's default."""
    wrap_jxl_codestream: bool = False
    """Allow metadata edits to wrap a bare JPEG XL codestream in an ISO BMFF container."""
    iptc_time_offset_minutes: int | None = None
    """Fixed UTC offset in minutes (-1439..=1439) for IPTC times lacking a zone."""

    def to_native(self) -> dict[str, Any]:
        """Converts the options into the dictionary the native module expects."""
        return native(self)

    def rewrite(self, source: MetadataSource, edits: EditInput) -> WriteResult:
        """Rewrites metadata in bytes-like data or a seekable binary stream."""
        return _rewrite_metadata(source, edits, self.to_native())

    def rewrite_path(
        self,
        source: PathInput,
        destination: PathInput,
        edits: EditInput,
        *,
        preserve_timestamps: bool = False,
    ) -> WriteReport:
        """Rewrites metadata from ``source`` to ``destination`` on disk."""
        return _rewrite_metadata_path(
            source,
            destination,
            edits,
            self.to_native(),
            preserve_timestamps=preserve_timestamps,
        )

    def strip(
        self,
        source: MetadataSource,
        *,
        keep_icc: bool | KeepIcc | str = False,
        keep: KeepInput = None,
    ) -> WriteResult:
        """Strips writable metadata from bytes-like data or a seekable binary stream."""
        return _strip_metadata(source, keep_icc=keep_icc, keep=keep, options=self.to_native())

    def strip_path(
        self,
        source: PathInput,
        destination: PathInput | None = None,
        *,
        keep_icc: bool | KeepIcc | str = False,
        keep: KeepInput = None,
        preserve_timestamps: bool = False,
    ) -> WriteReport:
        """Strips writable metadata from ``source`` on disk."""
        return _strip_metadata_path(
            source,
            destination,
            keep_icc=keep_icc,
            keep=keep,
            preserve_timestamps=preserve_timestamps,
            options=self.to_native(),
        )

    def create_sidecar(
        self,
        edits: EditInput,
        format: SidecarFormat | str = SidecarFormat.XMP,
    ) -> WriteResult:
        """Creates a metadata-only sidecar file in memory."""
        return _create_sidecar(edits, format, self.to_native())


def read(
    source: MetadataSource,
    options: ReadOptions | None = None,
    **overrides: Any,
) -> Metadata:
    """Reads metadata from bytes-like data or a seekable binary file object.

    Pass either a prebuilt ``ReadOptions`` or keyword options such as
    ``unknown_tags=True``.
    """
    resolved = resolve(options, overrides, ReadOptions, "options")
    return _read_metadata(source, resolved.to_native())


def read_path(
    path: PathInput,
    options: ReadOptions | None = None,
    **overrides: Any,
) -> Metadata:
    """Reads metadata from a file path, using the extension hint as metagambar does."""
    resolved = resolve(options, overrides, ReadOptions, "options")
    return _read_metadata_path(path, resolved.to_native())


def rewrite(
    source: MetadataSource,
    edits: EditInput,
    options: WriteOptions | None = None,
    **overrides: Any,
) -> WriteResult:
    """Applies metadata edits to bytes-like data or a seekable binary file object."""
    resolved = resolve(options, overrides, WriteOptions, "options")
    return _rewrite_metadata(source, edits, resolved.to_native())


def rewrite_path(
    source: PathInput,
    destination: PathInput,
    edits: EditInput,
    options: WriteOptions | None = None,
    *,
    preserve_timestamps: bool = False,
    **overrides: Any,
) -> WriteReport:
    """Applies metadata edits from ``source`` to ``destination`` on disk.

    Rewrites through a sibling temporary file and atomically replaces
    ``destination`` when done, so ``source`` and ``destination`` may be the
    same path. In-place updates preserve file access permissions, and an
    unchanged in-place edit keeps the original file. Pass
    ``preserve_timestamps=True`` to copy access and modified
    timestamps from ``source`` (mirroring ExifTool ``-P``).
    """
    resolved = resolve(options, overrides, WriteOptions, "options")
    return _rewrite_metadata_path(
        source,
        destination,
        edits,
        resolved.to_native(),
        preserve_timestamps=preserve_timestamps,
    )


def has_foreign_icc(
    source: Metadata | MetadataSource,
    options: ReadOptions | None = None,
    **overrides: Any,
) -> bool:
    """Returns whether ``source`` embeds a non-sRGB ICC color profile.

    Treats standard sRGB descriptions and libjxl's ``Gra_D65_*_SRG`` gray sRGB
    profiles as native sRGB; images without an embedded ICC profile return ``False``.
    """
    if isinstance(source, Metadata):
        if options is not None or overrides:
            resolve(options, overrides, ReadOptions, "options")
        return _has_foreign_icc(source)
    resolved = resolve(options, overrides, ReadOptions, "options")
    return _has_foreign_icc(source, resolved.to_native())


def has_foreign_icc_path(
    path: PathInput,
    options: ReadOptions | None = None,
    **overrides: Any,
) -> bool:
    """Returns whether the image file at ``path`` embeds a non-sRGB ICC profile."""
    resolved = resolve(options, overrides, ReadOptions, "options")
    return _has_foreign_icc_path(path, resolved.to_native())


def strip(
    source: MetadataSource,
    *,
    keep_icc: bool | KeepIcc | str = False,
    keep: KeepInput = None,
    options: WriteOptions | None = None,
    **overrides: Any,
) -> WriteResult:
    """Strips writable metadata from bytes-like data or a seekable binary stream.

    ``keep_icc`` may be ``False``/``"none"`` (drop ICC), ``True``/``"all"``
    (preserve ICC), or ``"foreign"`` (preserve ICC only when
    :func:`has_foreign_icc` is true). Pass ``keep`` to retain additional blocks
    or tags.
    """
    resolved = resolve(options, overrides, WriteOptions, "options")
    return _strip_metadata(source, keep_icc=keep_icc, keep=keep, options=resolved.to_native())


def strip_path(
    source: PathInput,
    destination: PathInput | None = None,
    *,
    keep_icc: bool | KeepIcc | str = False,
    keep: KeepInput = None,
    preserve_timestamps: bool = False,
    options: WriteOptions | None = None,
    **overrides: Any,
) -> WriteReport:
    """Strips writable metadata from a file on disk.

    When ``destination`` is ``None``, updates ``source`` atomically in place
    (mirroring ExifTool ``-overwrite_original``). Pass ``keep_icc="foreign"``
    to retain non-sRGB profiles and ``preserve_timestamps=True`` to preserve file
    timestamps.
    """
    resolved = resolve(options, overrides, WriteOptions, "options")
    return _strip_metadata_path(
        source,
        destination,
        keep_icc=keep_icc,
        keep=keep,
        preserve_timestamps=preserve_timestamps,
        options=resolved.to_native(),
    )


def create_sidecar(
    edits: EditInput,
    format: SidecarFormat | str = SidecarFormat.XMP,
    options: WriteOptions | None = None,
    **overrides: Any,
) -> WriteResult:
    """Creates a metadata-only sidecar (XMP, EXIF, EXV, or ICC) from edits."""
    resolved = resolve(options, overrides, WriteOptions, "options")
    return _create_sidecar(edits, format, resolved.to_native())
