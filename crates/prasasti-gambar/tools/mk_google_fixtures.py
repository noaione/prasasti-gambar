"""JPEGs with Google container directories and trailer payloads for tests/all/jpeg_google.rs.

Run: python3 tools/mk_google_fixtures.py <names|shifted|skipped|device|mixed> <output.jpg>
"""

import struct
import sys


def seg(m, d):
    return bytes([0xFF, m]) + struct.pack(">H", len(d) + 2) + d


BASE = bytes.fromhex("ffc0000b080008001001011100ffda0008010100003f002142ffd9")


def jpeg(xmp, trailer):
    x = b"http://ns.adobe.com/xap/1.0/\0" + xmp.encode()
    return bytes.fromhex("ffd8") + seg(0xE1, x) + BASE + trailer


def gcontainer(items):
    lis = ""
    for it in items:
        attrs = " ".join(f"Item:{k}='{v}'" for k, v in it.items())
        lis += f"<rdf:li rdf:parseType='Resource'><Container:Item {attrs}/></rdf:li>"
    return (
        "<x:xmpmeta xmlns:x='adobe:ns:meta/'><rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'>"
        "<rdf:Description rdf:about='' xmlns:Container='http://ns.google.com/photos/1.0/container/' "
        "xmlns:Item='http://ns.google.com/photos/1.0/container/item/'>"
        f"<Container:Directory><rdf:Seq>{lis}</rdf:Seq></Container:Directory>"
        "</rdf:Description></rdf:RDF></x:xmpmeta>"
    )


def device(items):
    lis = ""
    for it in items:
        attrs = " ".join(f"Item:{k}='{v}'" for k, v in it.items())
        lis += f"<rdf:li rdf:parseType='Resource'><Container:Item {attrs}/></rdf:li>"
    return (
        "<x:xmpmeta xmlns:x='adobe:ns:meta/'><rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'>"
        "<rdf:Description rdf:about='' xmlns:Device='http://ns.google.com/photos/dd/1.0/device/' "
        "xmlns:Container='http://ns.google.com/photos/dd/1.0/container/' "
        "xmlns:Item='http://ns.google.com/photos/dd/1.0/item/'>"
        f"<Device:Container rdf:parseType='Resource'><Container:Directory><rdf:Seq>{lis}</rdf:Seq></Container:Directory></Device:Container>"
        "</rdf:Description></rdf:RDF></x:xmpmeta>"
    )


J = lambda tag: b"\xff\xd8\xff\xe0" + tag + b"\xff\xd9"
MP4 = b"\0\0\0\x18ftypisom" + b"\0" * 12 + b"MOOVDATA"
PNG = b"\x89PNG\r\n\x1a\n" + b"P" * 12


def names():
    # every name rule; a PNG item is warned about and skipped without moving
    parts = [
        J(b"gain-map-data"),
        J(b"depth-data"),
        J(b"conf-data"),
        J(b"android-depth"),
        MP4,
        J(b"odd-name"),
        J(b"pad"),
    ]
    items = [
        {"Semantic": "Primary", "Mime": "image/jpeg"},
        {
            "Semantic": "GainMap",
            "Mime": "image/jpeg",
            "Length": len(parts[0]),
            "Padding": 3,
        },
        {
            "Semantic": "Depth",
            "Mime": "image/jpeg",
            "Length": len(parts[1]),
            "Padding": 0,
        },
        {
            "Semantic": "Confidence",
            "Mime": "image/jpeg",
            "Length": len(parts[2]),
            "Padding": 0,
        },
        {
            "Semantic": "android/depthmap",
            "Mime": "image/jpeg",
            "Length": len(parts[3]),
            "Padding": 0,
        },
        {
            "Semantic": "MotionPhoto",
            "Mime": "video/mp4",
            "Length": len(parts[4]),
            "Padding": 0,
        },
        {"Semantic": "x-sticker", "Mime": "image/png", "Length": 20, "Padding": 0},
        {
            "Semantic": "1-odd name",
            "Mime": "image/jpeg",
            "Length": len(parts[5]),
            "Padding": 0,
        },
        {"Semantic": "zero", "Mime": "image/png", "Length": 0, "Padding": 0},
    ]
    trailer = parts[0] + b"\0\0\0" + b"".join(parts[1:6])
    return jpeg(gcontainer(items), trailer)


def shifted():
    # the primary item has no Length: lengths are aligned from the end, and
    # a second item without Length shifts every earlier one
    a, b = J(b"first-image"), J(b"second-img")
    items = [
        {"Semantic": "Primary", "Mime": "image/jpeg"},
        {"Semantic": "GainMap", "Mime": "image/jpeg"},
        {"Semantic": "Depth", "Mime": "image/jpeg", "Length": len(a), "Padding": 0},
    ]
    return jpeg(gcontainer(items), a + b)


def skipped():
    # junk before the first payload is skipped once
    a = J(b"after-junk")
    items = [
        {"Semantic": "Primary", "Mime": "image/jpeg"},
        {"Semantic": "GainMap", "Mime": "image/jpeg", "Length": len(a), "Padding": 0},
        {"Semantic": "Depth", "Mime": "image/jpeg", "Length": 40, "Padding": 0},
    ]
    return jpeg(gcontainer(items), b"JUNKJUNK" + a + b"no-jpeg-here-at-all-xx" * 2)


def dev():
    a, m = J(b"device-depth"), MP4
    items = [
        {"Mime": "image/jpeg", "DataURI": "primary_image"},
        {
            "Mime": "image/jpeg",
            "DataURI": "android/confidencemap",
            "Length": len(a),
            "Padding": 99,
        },
        {"Mime": "video/mp4", "DataURI": "clip", "Length": len(m)},
    ]
    return jpeg(device(items), a + m)


def mixed():
    # every item padded, so padding lines up; a PNG item is skipped in place
    g, m, o = J(b"gain"), MP4, J(b"odd-one")
    items = [
        {"Semantic": "Primary", "Mime": "image/jpeg", "Padding": 0},
        {"Semantic": "GainMap", "Mime": "image/jpeg", "Length": len(g), "Padding": 2},
        {"Semantic": "x-sticker", "Mime": "image/png", "Length": 20, "Padding": 0},
        {
            "Semantic": "MotionPhoto",
            "Mime": "video/mp4",
            "Length": len(m),
            "Padding": 0,
        },
        {
            "Semantic": "1-odd name!",
            "Mime": "image/jpeg",
            "Length": len(o),
            "Padding": 0,
        },
        {"Semantic": "Depth", "Mime": "image/jpeg", "Length": 30, "Padding": 0},
    ]
    return jpeg(gcontainer(items), g + b"\0\0" + m + o + b"tail-without-depth")


if __name__ == "__main__":
    makers = {
        "names": names,
        "shifted": shifted,
        "skipped": skipped,
        "device": dev,
        "mixed": mixed,
    }
    with open(sys.argv[2], "wb") as out:
        out.write(makers[sys.argv[1]]())
