"""
prasasti_gambar
~~~~~~~~~~~~~~~
exiftool-like image metadata reader and writer

:copyright: (c) 2026-present serik.at collective
:license: MPL 2.0, see LICENSE for more details.
"""

from __future__ import annotations

from prasasti_gambar import metadata
from prasasti_gambar._prasasti_gambar import __build_info__, __version__
from prasasti_gambar.errors import (
    InvalidMetadataError,
    InvalidTagValueError,
    MetadataError,
    MetadataLimitError,
    UnsafeRewriteError,
    UnsupportedFormatError,
    UnsupportedTagError,
)
from prasasti_gambar.metadata import (
    BatchResult,
    Diagnostic,
    Edit,
    EditOutcome,
    EditPlan,
    KeepIcc,
    Metadata,
    MetadataByteOrder,
    MetadataGroup,
    Rational,
    ReadOptions,
    SidecarFormat,
    Tag,
    TagSelector,
    WriteOptions,
    WriteReport,
    WriteResult,
    create_sidecar,
    has_foreign_icc,
    has_foreign_icc_path,
    read,
    read_batch,
    read_path,
    rewrite,
    rewrite_batch,
    rewrite_path,
    strip,
    strip_batch,
    strip_path,
)

__all__ = [
    "BatchResult",
    "Diagnostic",
    "Edit",
    "EditOutcome",
    "EditPlan",
    "InvalidMetadataError",
    "InvalidTagValueError",
    "KeepIcc",
    "Metadata",
    "MetadataByteOrder",
    "MetadataError",
    "MetadataGroup",
    "MetadataLimitError",
    "Rational",
    "ReadOptions",
    "SidecarFormat",
    "Tag",
    "TagSelector",
    "UnsafeRewriteError",
    "UnsupportedFormatError",
    "UnsupportedTagError",
    "WriteOptions",
    "WriteReport",
    "WriteResult",
    "__build_info__",
    "__version__",
    "create_sidecar",
    "has_foreign_icc",
    "has_foreign_icc_path",
    "metadata",
    "read",
    "read_batch",
    "read_path",
    "rewrite",
    "rewrite_batch",
    "rewrite_path",
    "strip",
    "strip_batch",
    "strip_path",
]
