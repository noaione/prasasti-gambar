"""JPEGs with MIE trailers for tests/all/jpeg_mie.rs.

Run: python3 tools/mk_mie_fixtures.py <groups|stacked|damaged> <output.jpg>
"""

import struct
import sys
import zlib
from pathlib import Path

BASE = bytes.fromhex("ffd8ffc0000b080008001001011100ffda0008010100003f002142ffd9")


class Mie:
    def __init__(self, big):
        self.big = big
        self.order = ">" if big else "<"
        self.group_format = 0x10 if big else 0x18

    def el(self, fmt, tag, value=b""):
        tag = tag.encode("latin1")
        if len(value) < 253:
            head = bytes([0x7E, fmt, len(tag), len(value)]) + tag
        else:
            head = (
                bytes([0x7E, fmt, len(tag), 0xFE])
                + tag
                + struct.pack(self.order + "I", len(value))
            )
        return head + value

    def s(self, tag, text, fmt=0x20):
        return self.el(fmt, tag, text.encode("latin1" if fmt == 0x20 else "utf8"))

    def u8(self, tag, text):
        return self.el(0x28, tag, text.encode("utf8"))

    def num(self, tag, fmt, code, *values):
        return self.el(fmt, tag, struct.pack(self.order + code * len(values), *values))

    def rat(self, tag, *pairs, signed=False):
        flat = [n for pair in pairs for n in pair]
        return self.num(tag, 0x5B if signed else 0x53, "i" if signed else "I", *flat)

    def group(self, tag, *children, compressed=False, sized=False):
        body = b"".join(children) + b"~\0\0\0"
        if compressed:
            return self.el(self.group_format | 0x04, tag, zlib.compress(body))
        if sized:
            return self.el(self.group_format, tag, body)
        return self.el(self.group_format, tag) + body

    def document(self, *children, last=True):
        head = bytes([0x7E, self.group_format, 4, 0]) + b"0MIE"
        body = b"".join(children)
        if last:
            body += self.el(0x00, "zmie")
        size = len(head) + len(body) + 10
        return (
            head
            + body
            + b"~\0\0\x06"
            + struct.pack(self.order + "I", size)
            + bytes([self.group_format, 4])
        )


JPEG_DATA = b"\xff\xd8\xff\xe0preview\xff\xd9"


def groups():
    m = Mie(True)
    meta = m.group(
        "Meta",
        m.group(
            "Audio",
            m.num("Channels", 0x40, "B", 2),
            m.s("Compression", "MP3"),
            m.rat("Duration", (95, 1)),
            m.num("SampleRate", 0x42, "I", 44100),
        ),
        m.group(
            "Camera",
            m.num("Brightness", 0x48, "b", -1),
            m.rat("ColorBalance", (1, 1), (3, 2), (5, 4)),
            m.rat("ExposureTime", (1, 250)),
            m.group(
                "Flash",
                m.rat("ExposureComp", (-1, 3), signed=True),
                m.num("Fired", 0x40, "B", 1),
                m.s("Type", "Internal"),
            ),
            m.num("ISO", 0x41, "H", 400),
            m.num("ImageStabilization", 0x40, "B", 3),
            m.group(
                "Lens",
                m.group("Extender", m.rat("Magnification", (14, 10), signed=True)),
                m.rat("FNumber", (28, 10)),
                m.rat("FocalLength", (50, 1)),
                m.rat("FocusDistance(ft)", (15, 1)),
                m.s("Make", "Lensmaker"),
            ),
            m.s("Make", "Maker"),
            m.group(
                "Orientation",
                m.rat("Azimuth(deg{mag})", (90, 1), signed=True),
                m.rat("Rotation", (-90, 1), signed=True),
            ),
        ),
        m.group(
            "Document",
            m.s("Author", "Ann"),
            m.s("Comment", "plain"),
            m.u8("Comment-de_DE", "Grüße"),
            m.el(0x29, "Comment-ja_JP", "日本".encode("utf-16-be")),
            m.el(0x38, "Contributors", b"Bob\0Cy"),
            m.s("CreateDate", "2020:01:02 03:04:05"),
            m.el(0x30, "Keywords", b"one\0two\0three"),
            m.s("OriginalDate", "2019:01:01 00:00:00"),
            m.s("Phone", "555"),
            m.el(0x2A, "Title", "Wide".encode("utf-32-be")),
            compressed=True,
        ),
        m.group(
            "Geo",
            m.s("City", "Kingston"),
            m.group(
                "GPS",
                m.rat("Altitude(ft)", (1200, 1), signed=True),
                m.s("DateTime", "2020:01:02 03:04:05Z"),
                m.num("Differential", 0x40, "B", 1),
                m.rat("Latitude", (-40, 1), (-30, 1), (0, 1), signed=True),
                m.rat("Longitude", (70, 1), (15, 1), (30, 1), signed=True),
                m.num("MeasureMode", 0x40, "B", 4),
                m.rat("Speed(mi/h)", (55, 1), signed=True),
            ),
            m.group("UTM", m.s("Easting", "500000"), m.num("Zone", 0x48, "b", -5)),
            sized=True,
        ),
        m.group(
            "Image",
            m.num("BitDepth", 0x41, "H", 8),
            m.num("BitDepth-en_US", 0x41, "H", 9),
            m.el(0x52, "Compression", struct.pack(">HH", 10, 1)),
            m.num("ImageSize", 0x41, "H", 640, 480),
            m.rat("Resolution(/cm)", (118, 1), (118, 1)),
            m.el(0x00, "data", JPEG_DATA),
        ),
        m.group(
            "MakerNotes",
            m.group("Nikon", m.s("Foo", "bar")),
        ),
        m.group(
            "Preview",
            m.num("ImageSize", 0x41, "H", 160, 120),
            m.el(0x00, "data", b"\x00\xd8\xff\xdbfixed\xff\xd9"),
        ),
        m.group("Thumbnail", m.s("0Type", "JPEG"), m.el(0x00, "data", JPEG_DATA)),
        m.group("Video", m.s("Codec", "avc1"), m.rat("Duration", (100000, 1))),
        m.group(
            "Zzz",
            m.num("Double", 0x73, "d", 0.1),
            m.num("Fixed", 0x69, "h", -384),
            m.num("Fixed32", 0x62, "I", 0x18000),
            m.num("Float", 0x72, "f", 0.1),
            m.num("Long", 0x4B, "q", -5),
            m.s("Longer", "x" * 70),
            m.num("Nums", 0x42, "I", 1, 2, 3),
            m.el(0x5A, "Ratio", struct.pack(">hh", 0, 0)),
            m.el(0x42, "Short", b"\0\1"),
            m.el(0x80, "free", b"\0" * 8),
        ),
    )
    return BASE + m.document(m.s("2MIME", "image/jpeg"), meta)


def stacked():
    m = Mie(False)
    tiff = b"II*\0\x08\0\0\0\x01\0\x3b\x01\x02\0\x04\0\0\0Ann\0\0\0\0\0"
    xmp = (
        b"<x:xmpmeta xmlns:x='adobe:ns:meta/'><rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'>"
        b"<rdf:Description rdf:about='' xmlns:dc='http://purl.org/dc/elements/1.1/'><dc:format>image/jpeg</dc:format>"
        b"</rdf:Description></rdf:RDF></x:xmpmeta>"
    )
    iptc = b"\x1c\x02\x00\x00\x02\x00\x04\x1c\x02\x19\x00\x04mine"
    first = m.document(
        m.group(
            "Meta",
            m.group("Document", m.s("Title", "first")),
            m.group("Document", m.s("Title", "again")),
            m.el(0x00, "EXIF", tiff),
            m.el(0x00, "IPTC", iptc),
            m.el(0x00, "XMP", xmp),
        ),
        last=False,
    )
    second = m.document(m.group("Meta", m.group("Document", m.s("Title", "second"))))
    return BASE + first + second


def stacked_tiff():
    """The stacked trailer after a small TIFF, for the TIFF writer."""
    tiff = (Path(__file__).parent.parent / "tests/data/tiff-irb.tif").read_bytes()
    return tiff + stacked()[len(BASE) :]


def damaged():
    m = Mie(True)
    doc = m.group(
        "Meta",
        m.group(
            "Document", m.s("Title", "x"), m.s("Author", "late"), m.s("Bad Name", "y")
        ),
        m.el(0x10 | 0x04, "Image", b"not zlib"),
        m.group("Video", m.s("Codec", "c")) + b"?broken",
    )
    return BASE + m.document(doc)


if __name__ == "__main__":
    makers = {
        "groups": groups,
        "stacked": stacked,
        "stacked-tiff": stacked_tiff,
        "damaged": damaged,
    }
    with open(sys.argv[2], "wb") as out:
        out.write(makers[sys.argv[1]]())
