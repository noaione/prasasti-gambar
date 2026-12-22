"""Files with stacked JPEG trailers for tests/all/jpeg_trailers.rs.

The trailers are copied from ExifTool's own test images, so the reference
recognizes them. Run from the repository root:

    python3 crates/prasasti-gambar/tools/mk_trailer_fixtures.py <kind> <output>

`soft-tiff` appends PhotoMechanic and Vivo trailers to the AFCP and
FotoStation trailers of tests/data/tiff-trailers.tif. `soft-jpeg` puts the
same trailers after a small JPEG. `boundary` puts unknown bytes between two
trailers, which stop the reference's scan.
"""

from __future__ import annotations

import struct
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
IMAGES = ROOT / "sandbox/exiftool-13.70/t/images"
DATA = Path(__file__).resolve().parent.parent / "tests/data"
BASE = bytes.fromhex("ffd8ffc0000b080008001001011100ffda0008010100003f002142ffd9")


def photo_mechanic():
    data = (IMAGES / "PhotoMechanic.jpg").read_bytes()
    size = struct.unpack(">I", data[-12:-8])[0]
    return data[-12 - size :]


def vivo():
    # the last trailer of ExifTool.jpg: 340 bytes at 0x64a6
    data = (IMAGES / "ExifTool.jpg").read_bytes()
    return data[0x64A6 : 0x64A6 + 340]


def jpeg_trailers():
    """The AFCP and FotoStation trailers of the TIFF fixture."""
    tiff = (DATA / "tiff-trailers.tif").read_bytes()
    afcp = (IMAGES / "AFCP.jpg").read_bytes()
    start = tiff.index(afcp[afcp.rindex(b"\xff\xd9") + 2 :][:4])
    return tiff[:start], tiff[start:]


def soft_tiff():
    tiff, trailers = jpeg_trailers()
    return tiff + trailers + photo_mechanic() + vivo()


def soft_jpeg():
    _, trailers = jpeg_trailers()
    return BASE + trailers + photo_mechanic() + vivo()


def boundary():
    return BASE + photo_mechanic() + b"unknown data" + photo_mechanic()


if __name__ == "__main__":
    makers = {"soft-tiff": soft_tiff, "soft-jpeg": soft_jpeg, "boundary": boundary}
    Path(sys.argv[2]).write_bytes(makers[sys.argv[1]]())
