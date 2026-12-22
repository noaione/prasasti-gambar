"""Writes the JPEGs, and their transcodes by libjxl's `cjxl`, for tests/all/jxl_jbrd.rs.

The JPEGs hold what has to survive a rewrite of the JPEG reconstruction data:
extended XMP, segments between tables and offsets into the trailer.
"""

from __future__ import annotations

import pathlib
import struct
import subprocess

DATA = pathlib.Path(__file__).resolve().parents[1] / "tests" / "data"
GUID = b"0123456789ABCDEF0123456789ABCDEF"
RDF = (
    b"<x:xmpmeta xmlns:x='adobe:ns:meta/'>"
    b"<rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'>"
    b"<rdf:Description rdf:about='' xmlns:dc='http://purl.org/dc/elements/1.1/' "
    b"xmlns:xmpNote='http://ns.adobe.com/xmp/note/'%s>%s</rdf:Description>"
    b"</rdf:RDF></x:xmpmeta>"
)


def segment(marker: int, data: bytes) -> bytes:
    return bytes([0xFF, marker]) + struct.pack(">H", len(data) + 2) + data


def with_mpf() -> bytes:
    """`mpf-three.jpg` with extended XMP, Adobe, JFIF and a late comment."""
    jpeg = bytearray((DATA / "mpf-three.jpg").read_bytes())
    extension = RDF % (b"", b"<dc:source>extended</dc:source>")
    attribute = b" xmpNote:HasExtendedXMP='%s'" % GUID
    main = RDF % (attribute, b"<dc:format>image/jpeg</dc:format>")
    added = (
        segment(0xE0, b"JFIF\0\x01\x02\x01\x00\x48\x00\x48\0\0")
        + segment(0xE1, b"http://ns.adobe.com/xap/1.0/\0" + main)
        + segment(
            0xE1,
            b"http://ns.adobe.com/xmp/extension/\0"
            + GUID
            + struct.pack(">II", len(extension), 0)
            + extension,
        )
        + segment(0xEE, b"Adobe\0d\0\0\0\0\x01")
    )
    # a comment between two tables, which is past the MPF segment: its images
    # move further from it
    comment = segment(0xFE, b"between tables")
    mpf = jpeg.index(b"MPF\0") + 4
    ifd = mpf + struct.unpack_from(">I", jpeg, mpf + 4)[0]
    for entry in range(struct.unpack_from(">H", jpeg, ifd)[0]):
        at = ifd + 2 + 12 * entry
        if struct.unpack_from(">H", jpeg, at)[0] != 0xB002:
            continue
        size, offset = struct.unpack_from(">II", jpeg, at + 4)
        for image in range(mpf + offset, mpf + offset + size, 16):
            start = struct.unpack_from(">I", jpeg, image + 8)[0]
            if start:
                struct.pack_into(">I", jpeg, image + 8, start + len(comment))
    tables = jpeg.index(b"\xff\xc4")
    return bytes(jpeg[:2] + added + jpeg[2:tables] + comment + jpeg[tables:])


def with_afcp() -> bytes:
    """`dup-app13.jpg` with an AFCP trailer, which points at itself by position."""
    jpeg = (DATA / "dup-app13.jpg").read_bytes()
    start = len(jpeg)
    header = b"AXS!\x01\0\0\x01\0\0\0\0"
    entry = b"TEXT" + struct.pack(">II", 2, start + 24)
    footer = b"AXS!" + struct.pack(">I", start) + bytes(4)
    return jpeg + header + entry + b"hi" + footer


def main() -> None:
    for name, jpeg, options in [
        ("jbrd-mpf", with_mpf(), []),
        ("jbrd-afcp", with_afcp(), ["--compress_boxes=0"]),
    ]:
        source = DATA / f"{name}.jpg"
        source.write_bytes(jpeg)
        command = ["cjxl", "--quiet", "--lossless_jpeg=1", *options]
        subprocess.run([*command, source, DATA / f"{name}.jxl"], check=True)


if __name__ == "__main__":
    main()
