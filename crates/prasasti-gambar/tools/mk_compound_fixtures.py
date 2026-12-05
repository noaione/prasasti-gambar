"""Builds small compound documents (CFB v3) for the FPX reader tests.

A node is (name, bytes) for a stream or (name, [children]) for a storage.
Every stream goes in the regular FAT: the mini-stream cutoff is 0.
"""

import struct
import sys

SECTOR = 512
FREE, END, FATSECT = 0xFFFFFFFF, 0xFFFFFFFE, 0xFFFFFFFD


def cfb(children, root_clsid=b"\0" * 16):
    entries = []  # [name, type, left, right, child, start, size, data]

    def add(name, node):
        index = len(entries)
        if isinstance(node, list):
            entries.append([name, 1, FREE, FREE, FREE, END, 0, None])
            link(index, node)
        else:
            entries.append([name, 2, FREE, FREE, FREE, END, len(node), node])
        return index

    def link(parent, nodes):
        previous = None
        for name, node in nodes:
            index = add(name, node)
            if previous is None:
                entries[parent][4] = index
            else:
                entries[previous][3] = index
            previous = index

    entries.append(["Root Entry", 5, FREE, FREE, FREE, END, 0, None])
    link(0, children)

    directory = b""
    data_sectors = []
    for entry in entries:
        if entry[7]:
            entry[5] = len(data_sectors)
            blob = entry[7] + b"\0" * (-len(entry[7]) % SECTOR)
            data_sectors += [blob[i : i + SECTOR] for i in range(0, len(blob), SECTOR)]
    dir_bytes = b""
    for name, kind, left, right, child, start, size, _ in entries:
        raw = name.encode("utf-16-le") + b"\0\0"
        dir_bytes += (
            raw.ljust(64, b"\0")
            + struct.pack("<HBB", len(raw), kind, 1)
            + struct.pack("<III", left, right, child)
            + (root_clsid if kind == 5 else b"\0" * 16)
            + b"\0" * 20
            + struct.pack("<III", start, size, 0)
        )
    dir_bytes += b"\0" * (-len(dir_bytes) % SECTOR)
    dir_count = len(dir_bytes) // SECTOR
    # layout: data sectors, directory sectors, FAT sector(s)
    total = len(data_sectors) + dir_count
    fat_count = 1
    while (total + fat_count) > fat_count * (SECTOR // 4):
        fat_count += 1
    fat = []
    for entry in entries:
        if entry[7]:
            count = -(-len(entry[7]) // SECTOR)
            for i in range(count):
                fat.append(entry[5] + i + 1 if i + 1 < count else END)
    dir_start = len(data_sectors)
    for i in range(dir_count):
        fat.append(dir_start + i + 1 if i + 1 < dir_count else END)
    fat += [FATSECT] * fat_count
    fat += [FREE] * (fat_count * (SECTOR // 4) - len(fat))
    fat_start = dir_start + dir_count
    header = (
        bytes.fromhex("d0cf11e0a1b11ae1")
        + b"\0" * 16
        + struct.pack("<HHHHH", 0x3E, 3, 0xFFFE, 9, 6)
        + b"\0" * 10
        + struct.pack("<I", fat_count)
        + struct.pack("<I", dir_start)
        + struct.pack("<I", 0)
        + struct.pack("<I", 0)  # mini-stream cutoff: every stream is regular
        + struct.pack("<III", END, 0, END)
        + struct.pack("<I", 0)
    )
    difat = [fat_start + i for i in range(fat_count)] + [FREE] * (109 - fat_count)
    header += struct.pack("<109I", *difat)
    assert len(header) == 512
    fat_bytes = struct.pack(f"<{len(fat)}I", *fat)
    return header + b"".join(data_sectors) + dir_bytes + fat_bytes


def summary(title):
    """A SummaryInformation property set with a code page and a title."""
    text = title.encode("cp1252") + b"\0"
    text_prop = struct.pack("<II", 30, len(text)) + text + b"\0" * (-len(text) % 4)
    page = struct.pack("<IhH", 2, 1252, 0)
    props = [(1, page), (2, text_prop)]
    offset = 8 + 8 * len(props)
    table, body = b"", b""
    for pid, prop in props:
        table += struct.pack("<II", pid, offset + len(body))
        body += prop
    section = struct.pack("<II", 8 + len(table) + len(body), len(props)) + table + body
    fmtid = bytes.fromhex("e0859ff2f94f6810ab9108002b27b3d9")
    return struct.pack("<HHI", 0xFFFE, 0, 0x20A) + b"\0" * 16 + struct.pack("<I", 1) + fmtid + struct.pack("<I", 48) + section


def compobj(user_type):
    text = user_type.encode() + b"\0"
    return b"\x01\x00\xfe\xff\x03\x0a\x00\x00\xff\xff\xff\xff" + b"\0" * 16 + struct.pack("<I", len(text)) + text + b"\0" * 8


def dttm(year, month, day, hour, minute):
    return (year - 1900) << 20 | month << 16 | day << 11 | hour << 6 | minute


def word(table1, modified, flags_extra=0):
    """A Word 97 FIB pointing at a DOP, comment authors and save history."""
    flags = (0x0200 if table1 else 0) | 0x0008 | 0x0030 | flags_extra
    base = struct.pack("<HHHHHHHHIHH", 0xA5EC, 0xC1, 0, 0x0409, 0, flags, 0xBF, 0, 0, 0x0010, 0)
    base = base.ljust(32, b"\0")
    blob = bytearray(0x5D * 8)
    dop = bytearray(64)
    struct.pack_into("<III", dop, 20, dttm(2021, 3, 4, 5, 6), dttm(2022, 7, 8, 9, 10), 0)
    struct.pack_into("<HI", dop, 32, 12, 185)
    struct.pack_into("<IIHI", dop, 38, 345, 2000, 3, 17)
    struct.pack_into("<I", dop, 56, 40)

    def xst(text):
        raw = text.encode("utf-16-le")
        return struct.pack("<H", len(raw) // 2) + raw

    comments = xst("Ann") + xst("Bob")
    saved = struct.pack("<HHH", 0xFFFF, 4, 0) + xst("Ann") + xst("C:\\a.doc") + xst("Bob") + xst("D:\\b.doc")
    table = bytes(8) + bytes(dop)
    places = []
    for part in (comments, saved):
        places.append((len(table), len(part)))
        table += part
    struct.pack_into("<II", blob, 0xF8, 8, len(dop))
    struct.pack_into("<II", blob, 0x120, *places[0])
    struct.pack_into("<II", blob, 0x238, *places[1])
    struct.pack_into("<Q", blob, 0x2B8, modified)
    fib = base + struct.pack("<H", 14) + bytes(28) + struct.pack("<H", 22) + bytes(88) + struct.pack("<H", 0x5D) + bytes(blob)
    return fib, table


def filetime(unix):
    return (unix + 11644473600) * 10_000_000


def doc():
    fib, table = word(True, filetime(1_700_000_000))
    inner_fib, inner_table = word(False, filetime(1_600_000_000))
    return cfb([
        ("\x01CompObj", compobj("Microsoft Word-Dokument")),
        ("WordDocument", fib),
        ("1Table", table),
        ("\x05SummaryInformation", summary("Main")),
        ("ObjectPool", [
            ("_1000", [
                ("\x01CompObj", compobj("Microsoft Word 97-2003 Document")),
                ("WordDocument", inner_fib),
                ("0Table", inner_table),
                ("\x05SummaryInformation", summary("First")),
            ]),
            ("_1001", [
                ("\x05SummaryInformation", summary("Second")),
                ("ObjectPool", [
                    ("_2000", [("\x05SummaryInformation", summary("Nested"))]),
                ]),
            ]),
        ]),
    ])


def utf16_xmp(fmt):
    packet = (
        "<?xpacket begin='\ufeff' id='W5M0MpCehiHzreSzNTczkc9d'?>"
        "<x:xmpmeta xmlns:x='adobe:ns:meta/'><rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'>"
        "<rdf:Description rdf:about='' xmlns:dc='http://purl.org/dc/elements/1.1/'>"
        f"<dc:format>{fmt}</dc:format></rdf:Description></rdf:RDF></x:xmpmeta>"
        "<?xpacket end='w'?>"
    )
    return packet.encode("utf-16-le")


def fla():
    contents = b"\x29\x01" + b"\0" * 0x18 + b"\xff\xff\x01\x00\x0d\x00CDocumentPage" + b"\x07" * 40
    contents += utf16_xmp("application/vnd.adobe.fla") + b"\0" * 16
    return cfb([("Contents", contents)])


def fla_by_xmp():
    # no FLA signature: the XMP format alone names the file
    return cfb([("Contents", b"\0\0\x05\0" + b"x" * 30 + utf16_xmp("application/vnd.adobe.fla"))])


def vnt():
    icc = b"ICCDATA!" * 4
    contents = b"\0\0\0\0" + b"\x0b" + b"photo.psd" + b"\x60\xa1\x3f\x22" + b"\0" * 5 + struct.pack("<II", 640, 480)
    contents += b"\x01\0\0\0\0" + struct.pack("<III", 2, 0, len(icc)) + icc
    contents += b"\x0bTargetRole1" + b"\x0d\x80" + b"\0\0\x01" + b"zzzz" + struct.pack("<IIIIII", 1, 0, 10, 20, 30, 40)
    contents += b"\x0bTargetRole1" + b"\xff\xff\x3b\0\x05\0VnMask" + b"\0\0\x01" + b"zzzz" + struct.pack("<IIIIII", 2, 0, 1, 2, 3, 4)
    contents += b"\x0bTargetRole1" + b"\x0d\x80" + b"\0\0\x01" + b"zzzz" + struct.pack("<IIIIII", 9, 0, 5, 6, 7, 8)
    contents += b"\0" * 8
    return cfb([
        ("Contents", contents),
        ("IeImg_0001", b"\xff\xd8\xff\xe0JPEG-ONE\xff\xd9"),
        ("IeImg_0002", b"\x89PNG\r\n\x1a\nPNG-TWO"),
    ])


def revit():
    info = "Worksharing: Not enabled\r\nPath: C:\\work\\house.rvt\r\n".encode("utf-16-le")
    return cfb([("BasicFileInfo", info)])


if __name__ == "__main__":
    makers = {"doc": doc, "fla": fla, "fla-xmp": fla_by_xmp, "vnt": vnt, "rvt": revit}
    open(sys.argv[2], "wb").write(makers[sys.argv[1]]())
