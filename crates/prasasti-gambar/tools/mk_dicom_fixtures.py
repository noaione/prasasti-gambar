"""Build small synthetic datasets exercising DICOM transfer syntaxes and ACR-NEMA."""

from __future__ import annotations

import struct
import zlib
from pathlib import Path

DATA = Path(__file__).resolve().parents[1] / "tests" / "data"
ROOT_UID = b"1.2.840.10008.1.2"


def element(
    group: int, tag: int, vr: bytes, value: bytes, *, order: str, implicit: bool
) -> bytes:
    head = struct.pack(f"{order}HH", group, tag)
    if implicit:
        return head + struct.pack(f"{order}I", len(value)) + value
    if vr in (b"OB", b"SQ"):
        return head + vr + b"\0\0" + struct.pack(f"{order}I", len(value)) + value
    return head + vr + struct.pack(f"{order}H", len(value)) + value


def dataset(order: str = "<", *, implicit: bool = False, acr: bool = False) -> bytes:
    tags = [
        (0x0008, 0x0020, b"DA", b"20261206"),
        (0x0010, 0x0020, b"LO", b"SYNTHETIC "),
        (0x0028, 0x0010, b"US", struct.pack(f"{order}H", 2)),
        (0x0028, 0x0011, b"US", struct.pack(f"{order}H", 2)),
    ]
    if acr:
        tags.insert(0, (0x0008, 0x0010, b"SH", b"ACR-NEMA 2.0  "))
        tags.append((0xFFFC, 0xFFFC, b"OB", bytes(128)))
    else:
        tags.append((0x7FE0, 0x0010, b"OB", bytes([11, 22, 33, 44])))
    return b"".join(element(*tag, order=order, implicit=implicit) for tag in tags)


def part10(uid: bytes, body: bytes) -> bytes:
    if len(uid) % 2:
        uid += b"\0"
    meta = element(2, 0x0010, b"UI", uid, order="<", implicit=False)
    length = element(
        2, 0, b"UL", struct.pack("<I", len(meta)), order="<", implicit=False
    )
    return bytes(128) + b"DICM" + length + meta + body


def main() -> None:
    (DATA / "synthetic.acr").write_bytes(dataset(implicit=True, acr=True))
    (DATA / "implicit-le.dcm").write_bytes(part10(ROOT_UID, dataset(implicit=True)))
    (DATA / "explicit-be.dcm").write_bytes(part10(ROOT_UID + b".2", dataset(">")))
    # An empty-value sequence header with undefined length, one undefined-length
    # item and separate item and sequence delimiters.
    sequence = struct.pack("<HH2s2xI", 8, 0x1140, b"SQ", 0xFFFFFFFF)
    sequence += struct.pack("<HHI", 0xFFFE, 0xE000, 0xFFFFFFFF)
    sequence += element(8, 0x1155, b"UI", b"1.2.3\0", order="<", implicit=False)
    sequence += struct.pack("<HHIHHI", 0xFFFE, 0xE00D, 0, 0xFFFE, 0xE0DD, 0)
    compressed = zlib.compress(sequence + dataset(), wbits=-15)
    (DATA / "deflated.dcm").write_bytes(part10(ROOT_UID + b".1.99", compressed))


if __name__ == "__main__":
    main()
