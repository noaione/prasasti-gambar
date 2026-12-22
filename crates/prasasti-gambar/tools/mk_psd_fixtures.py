"""Builds tests/data/psd-notes.psd for tests/all/psd.rs.

A one-pixel PSD with a clipping path resource and, among the global tagged
blocks, an `8B64` block with an 8-byte size before two Photoshop notes.

Run: python3 tools/mk_psd_fixtures.py tests/data/psd-notes.psd
"""

from __future__ import annotations

import sys
from pathlib import Path
from struct import pack


def pascal(data: bytes) -> bytes:
    """A Pascal string padded to an even length."""
    text = bytes([len(data)]) + data
    return text + b"\0" * (len(text) % 2)


def note(
    kind: bytes, rect: tuple[int, ...], author: bytes, date: bytes, text: bytes
) -> bytes:
    body = kind + b"\0" * 4 + pack(">4i", *rect) + b"\0" * 26
    body += pascal(author) + pascal(b"") + pascal(date)
    body += pack(">I4sI", len(text) + 12, b"txtC", len(text)) + text
    body += b"\0" * (len(body) % 4)
    return pack(">I", len(body) + 4) + body


def psd() -> bytes:
    name = b"Path 1"
    path = bytes([len(name)]) + name + pack(">iH", 0x18000, 2)
    resource = b"8BIM" + pack(">H", 0x0BB7) + b"\0\0" + pack(">I", len(path)) + path
    resource += b"\0" * (len(path) % 2)
    notes = pack(">HHI", 2, 1, 2)
    notes += note(
        b"txtA",
        (10, -5, 42, 27),
        b"Ana",
        b"D:20261222101530+07'00'",
        b"\xfe\xff" + "first\rsecond \U0001f600".encode("utf-16-be"),
    )
    notes += note(b"sndA", (0, 0, 1, 1), b"Ben", b"D:20260101000000Z", b"plain")
    blocks = b"8B64FEid" + pack(">Q", 4) + b"\0" * 4
    blocks += b"8BIMAnno" + pack(">I", len(notes)) + notes
    # no layers, an empty global layer mask, then the tagged blocks
    layers = pack(">II", 0, 0) + blocks
    header = b"8BPS" + pack(">H6xHIIHH", 1, 1, 1, 1, 8, 1)
    return (
        header
        + pack(">I", 0)
        + pack(">I", len(resource))
        + resource
        + pack(">I", len(layers))
        + layers
        + pack(">H", 0)
        + b"\0"
    )


Path(sys.argv[1]).write_bytes(psd())
