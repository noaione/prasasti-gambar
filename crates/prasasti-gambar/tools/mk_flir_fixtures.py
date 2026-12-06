"""Writes the synthetic FLIR fixtures in tests/data.

thermal.fff is a little-endian FFF image with one record of each kind the
reader handles; thermal.seq is an AFF sequence of two frames, of which only
the first is read.
"""

from __future__ import annotations

import struct
from pathlib import Path

DATA = Path(__file__).resolve().parents[1] / "tests/data"


def put(buffer: bytearray, at: int, data: bytes) -> None:
    buffer[at : at + len(data)] = data


def fff(kind: bytes, records: list[tuple[int, bytes]]) -> bytes:
    """A FLIR file: the 0x40-byte header, the directory, then the records."""
    header = bytearray(0x40)
    put(header, 0, kind + b"\0")
    put(header, 4, b"metagambar")
    put(header, 0x14, struct.pack("<III", 100, 0x40, len(records)))
    offset = 0x40 + 0x20 * len(records)
    directory = bytearray()
    for index, (record, data) in enumerate(records):
        directory += struct.pack(
            "<HHIIIIIII", record, 1, 100, index + 1, offset, len(data), 0, 0, 0
        )
        offset += len(data)
    return bytes(header + directory + b"".join(data for _, data in records))


def words(size: int, values: dict[int, int]) -> bytearray:
    buffer = bytearray(size)
    for index, value in values.items():
        put(buffer, index * 2, struct.pack("<H", value))
    return buffer


def raw_data() -> bytes:
    # a 4x2 image of 16-bit samples, which gets a TIFF header
    return bytes(words(0x20, {0: 2, 1: 4, 2: 2})) + struct.pack(
        "<8H", *range(1000, 1008)
    )


def camera_info() -> bytes:
    info = words(0x470, {0: 2})
    floats = {
        0x20: 0.95,
        0x24: 1.5,
        0x28: 293.15,
        0x2C: 290.15,
        0x30: 295.15,
        0x34: 1.0,
        0x3C: 45.0,
        0x58: 14906.216,
        0x5C: 1396.6,
        0x60: 1.0,
        0x70: 0.006569,
        0x74: 0.01262,
        0x78: -0.002276,
        0x7C: -0.00667,
        0x80: 1.9,
        0x90: 393.15,
        0x94: 253.15,
        0x1B4: 25.0,
        0x30C: 0.0125,
        0x45C: 2.25,
    }
    for at, value in floats.items():
        put(info, at, struct.pack("<f", value))
    for at, size, text in (
        (0xD4, 32, b"Thermal Test"),
        (0xF4, 16, b"T0000"),
        (0x104, 16, b"1234567"),
        (0x114, 16, b"1.0"),
        (0x170, 32, b"FOL 9"),
    ):
        put(info, at, text.ljust(size, b"\0"))
    put(info, 0x308, struct.pack("<i", -7000))
    put(info, 0x310, struct.pack("<HH", 1000, 20000))
    # 2013-04-03 12:00:00 local, 250 ms, two hours east of UTC
    put(info, 0x384, struct.pack("<IIh", 1364990400 - 7200, 250, -120))
    put(info, 0x390, struct.pack("<H", 1234))
    put(info, 0x464, struct.pack("<H", 30))
    return bytes(info)


def palette_info() -> bytes:
    info = bytearray(0x70)
    info[0] = 4
    put(info, 0x06, bytes(range(1, 19)))
    info[0x1A], info[0x1B] = 1, 2
    put(info, 0x30, b"iron.pal")
    # too short for a name, so the reference drops it
    put(info, 0x50, b"ab")
    return bytes(info + bytes(range(12)))


def text_record(text: str) -> bytes:
    return bytes(12) + text.encode() + b"\0trailing"


def measurements() -> bytes:
    record = bytearray(0x30)
    put(record, 0, struct.pack("<HHH", 0x30, 0, 4))
    put(record, 0x0A, struct.pack("<H", 1))
    put(record, 0x24, struct.pack("<HH", 10, 20))
    put(record, 0x28, "Sp1".encode("utf-16-le"))
    area = bytearray(0x34)
    put(area, 0, struct.pack("<HHH", 0x34, 0, 8))
    put(area, 0x0A, struct.pack("<H", 2))
    put(area, 0x24, struct.pack("<4H", 1, 2, 30, 40))
    return bytes(struct.pack("<H", 1) + bytes(10) + record + area)


def gps_info() -> bytes:
    info = bytearray(0x68)
    put(info, 0, struct.pack("<I", 1))
    put(info, 4, b"2200")
    put(info, 8, b"S\0W\0")
    put(info, 0x10, struct.pack("<ddf", -12.5, -45.25, 100.5))
    put(info, 0x40, struct.pack("<f", 1.5))
    put(info, 0x44, b"K\0T\0\0\0")
    put(info, 0x4C, struct.pack("<fff", 10.0, 90.0, -1.0))
    put(info, 0x58, b"WGS-84")
    return bytes(info)


def pip() -> bytes:
    return struct.pack("<fhh4h", 1.5, -3, 5, 0, 319, 0, 239)


def meter_link() -> bytes:
    info = bytearray(0x194)
    info[26], info[28] = 0x0D, 8
    put(info, 32, b"MO297")
    put(info, 96, struct.pack("<d", 300.15))
    info[126], info[128] = 0x24, 7
    put(info, 132, b"MO297")
    put(info, 196, struct.pack("<d", 0.0125))
    return bytes(info)


def embedded_image() -> bytes:
    return bytes(words(0x20, {0: 2, 1: 2, 2: 2})) + b"\x89PNG\r\n\x1a\nnot really"


def paint_data() -> bytes:
    # three bytes cannot be a 2x2 16-bit image: the reference warns
    return bytes(words(0x28, {1: 2, 5: 2, 6: 2})) + b"abc"


def aff_frame(width: int) -> bytes:
    sensor = words(6, {0: 2, 1: width, 2: 240})
    later = words(0x2A, {0x12: 2, 0x13: width, 0x14: 240})
    return fff(b"AFF", [(1, bytes(sensor)), (5, bytes(later))])


def main() -> None:
    records = [
        (1, raw_data()),
        (0x0E, embedded_image()),
        (0x20, camera_info()),
        (0x21, measurements()),
        (0x22, palette_info()),
        (
            0x23,
            text_record(
                '.0.label text "Note"\n.0.value unicode "Caf\\00e9 \\"hot\\""\n'
            ),
        ),
        (0x24, b"\0" * 8 + b"RIFF\x04\0\0\0WAVE"),
        (0x28, paint_data()),
        (0x2A, pip()),
        (0x2B, gps_info()),
        (0x2C, meter_link()),
        (
            0x2E,
            text_record('# Generated at 2013-04-03 12:00:00\r\n.0.param text "Gain"\n'),
        ),
    ]
    (DATA / "thermal.fff").write_bytes(fff(b"FFF", records))
    (DATA / "thermal.seq").write_bytes(aff_frame(320) + aff_frame(640))


if __name__ == "__main__":
    main()
