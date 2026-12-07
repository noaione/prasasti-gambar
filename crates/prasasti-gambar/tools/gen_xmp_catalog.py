"""Generates src/xmp/catalog.rs from the pinned ExifTool's XMP tag tables.

    python3 crates/prasasti-gambar/tools/gen_xmp_catalog.py

Runs tools/dump_xmp.pl, which loads every namespace table under XMP::Main and
flattens its structures as ExifTool does, then writes the catalog and formats
it with rustfmt. ExifTool is only the data source: its Perl conversions map to
the hand-written Rust variants in VALUE_CONV and PRINT_CONV, and a conversion
without a port stops the generator.
"""

from __future__ import annotations

import json
import re
import subprocess
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[3]
CRATE = ROOT / "crates/prasasti-gambar"
EXIFTOOL = ROOT / "sandbox/exiftool-13.64/lib"
OUTPUT = CRATE / "src/xmp/catalog.rs"
TAG_LOOKUP = EXIFTOOL / "Image/ExifTool/TagLookup.pm"

KIND = {
    None: "Str",
    "string": "Str",
    "date": "Date",
    "rational": "Rational",
    "integer": "Integer",
    "real": "Real",
    "boolean": "Boolean",
    "lang-alt": "LangAlt",
}
LIST = {None: "Single", "0": "Single", "1": "Bag", "Bag": "Bag", "Seq": "Seq"}
VALUE_CONV = {
    None: "Plain",
    "sqrt(2) ** $val": "Aperture",
    "Image::ExifTool::XMP::DecodeBase64($val)": "Base64",
    "Image::ExifTool::Exif::ExifTime($val)": "ExifTime",
    "$val=~s{^/}{}; $val": "NoSlash",
    "sub Image::ExifTool::XMP::ConvertRationalList": "RationalList",
    "abs($val)<100 ? 1/(2**$val) : 0": "Shutter",
    "$val =~ s{http://ns.useplus.org/ldf/vocab/}{}; $val": "Vocabulary",
    "Image::ExifTool::XMP::ConvertXMPDate($val)": "XmpDate",
    "ConvertUnixTime($val)": "UnixTime",
    "ConvertUnixTime($val / 1000, 1, 3)": "UnixMillis",
    "Image::ExifTool::GPS::ToDegrees($val, 1)": "Degrees",
    (
        "require Image::ExifTool::PDF; $val = Image::ExifTool::PDF::ConvertPDFDate($val)"
    ): "PdfDate",
    "$val == 0xffffffff ? 0xffff : $val": "ColorSpace",
    (
        "\n        my $val=Image::ExifTool::XMP::DecodeBase64($val);"
        "\n        my $saveOrder = GetByteOrder();"
        "\n        SetByteOrder('II');"
        "\n        $val = GetDouble($val,0);"
        "\n        SetByteOrder($saveOrder);"
        "\n        return $val;\n    "
    ): "Base64Double",
    (
        "\n        my $val=Image::ExifTool::XMP::DecodeBase64($val);"
        "\n        my $saveOrder = GetByteOrder();"
        "\n        SetByteOrder('II');"
        "\n        $val = GetDouble($val,0) + GetDouble($val,8)/60 + GetDouble($val,16)/3600;"
        "\n        SetByteOrder($saveOrder);"
        "\n        return $val;\n    "
    ): "Base64Degrees",
    'my $val=Image::ExifTool::XMP::DecodeBase64($val); join(".",unpack("C*",$$val))': (
        "Base64Bytes"
    ),
    'my $val=Image::ExifTool::XMP::DecodeBase64($val); unpack("V",$$val)': "Base64Long",
}
PRINT_CONV = {
    None: "Same",
    # the date print conversion is applied by the reader for every date
    "$self->ConvertDateTime($val)": "Same",
    '"$val m"': "Meters",
    '$val =~ /^(inf|undef)$/ ? $val : "$val m"': "MetersOrInf",
    'sprintf("%.1f",$val)': "Fixed1",
    'sprintf("%.2f", $val)': "Fixed2",
    '"$val mm"': "Millimeters",
    'sprintf("%.1f mm",$val)': "Fixed1Mm",
    "Image::ExifTool::Exif::PrintExposureTime($val)": "ExposureTime",
    "sub Image::ExifTool::Exif::PrintLensInfo": "LensInfo",
    'Image::ExifTool::GPS::ToDMS($self, $val, 1, "N")': "DmsNorth",
    'Image::ExifTool::GPS::ToDMS($self, $val, 1, "E")': "DmsEast",
    "Image::ExifTool::GPS::ToDMS($self, $val, 1)": "Dms",
    "Image::ExifTool::Exif::PrintFraction($val)": "Fraction",
    "Image::ExifTool::Exif::PrintFNumber($val)": "FNumber",
    (
        "\n            return $val unless IsInt($val);"
        '\n            my $tmp = pack("N", $val);'
        "\n            $tmp =~ /^\\w{4}$/ ? $tmp : $val;\n        "
    ): "FourCc",
    'IsInt($val) ? join(".",unpack("C*", pack "N", $val)) : $val': "PackedVersion",
}
# the CameraRaw preferences print conversion, matched by its start
PREFS = "\n            $val =~ s[\\s*(\\d+):\\s*(\\d+):\\s*(\\d+):\\s*(\\S*)]"
# PLUS MediaSummaryCode prints through its hash and a custom formatter
MEDIA_SUMMARY = ("plus", "MediaSummaryCode")
# lookups whose OTHER sub returns the value itself when reading (boolConv's
# and ApproximateFocusDistance's); GPSAltitudeRef's only converts when
# writing, so its unlisted values print as unknown
OTHER_PASS = {("aux", "ApproximateFocusDistance")}
OTHER_UNKNOWN = {
    "GPSAltitudeRef",
    "LocationCreatedGPSAltitudeRef",
    "LocationShownGPSAltitudeRef",
    "RatingRegionGPSAltitudeRef",
}
AVOID, NOT_WRITABLE, FLAT, RESOURCE = 1, 2, 4, 8


def rust(text: str) -> str:
    escaped = text.replace("\\", "\\\\").replace('"', '\\"').replace("\n", "\\n")
    return f'"{escaped}"'


def print_conv(key: tuple[str, str], tag: dict[str, Any]) -> str:
    code = tag["print_conv"]
    if key == MEDIA_SUMMARY:
        return "MediaSummary"
    if isinstance(code, dict):
        other = tag.get("print_other")
        if other is None or tag["name"] in OTHER_UNKNOWN:
            return "Same"
        if key in OTHER_PASS or tag["writable"] == "boolean":
            return "PassOther"
        raise SystemExit(f"no port of the OTHER print conversion of {key}: {other!r}")
    if isinstance(code, str) and code.startswith(PREFS):
        return "Prefs"
    if code not in PRINT_CONV:
        raise SystemExit(f"no port of the print conversion of {key}: {code!r}")
    return PRINT_CONV[code]


def flags(table: dict[str, Any], tag: dict[str, Any]) -> int:
    not_writable = (
        tag["protected"]
        or tag["not_writable"]
        or (not table["writable"] and not tag["has_writable"])
    )
    return (
        (AVOID if tag["avoid"] else 0)
        | (NOT_WRITABLE if not_writable else 0)
        | (FLAT if tag["flat"] is not None else 0)
        | (RESOURCE if tag["resource"] else 0)
    )


def lookup_order(dump: dict[str, Any]) -> list[str]:
    """The namespaces of the dumped tables in TagLookup's @tableList order;
    tables missing from that list are not found by name."""
    text = TAG_LOOKUP.read_text(encoding="latin-1")
    start = text.index("my @tableList = (")
    names = re.findall(
        r"'(Image::ExifTool::[^']+)'", text[start : text.index(");", start)]
    )
    position = {name: at for at, name in reversed(list(enumerate(names)))}
    order: list[str] = []
    for table in sorted(
        (t for t in dump["tables"] if t["table"] in position),
        key=lambda t: position[t["table"]],
    ):
        group = table["group1"].removeprefix("XMP-")
        if group not in order:
            order.append(group)
    return order


def main() -> None:
    dump = json.loads(
        subprocess.run(
            ["perl", "-I", str(EXIFTOOL), str(CRATE / "tools/dump_xmp.pl")],
            check=True,
            capture_output=True,
            text=True,
        ).stdout
    )
    tags = sorted(
        ((table["group1"].removeprefix("XMP-"), tag["id"]), table, tag)
        for table in dump["tables"]
        for tag in table["tags"]
        if not tag["struct"]
    )
    structs = sorted(
        (
            table["group1"].removeprefix("XMP-"),
            tag["id"],
            tag["name"],
            tag["list"] not in (None, "0"),
            bool(tag["avoid"]),
            tag["struct_name"],
            tag["struct_namespace"] or "",
        )
        for table in dump["tables"]
        for tag in table["tags"]
        if tag["struct"]
    )
    paths = sorted(
        (table["group1"].removeprefix("XMP-"), tag["id"], tag["path"])
        for table in dump["tables"]
        for tag in table["tags"]
        # with the few fields a table defines itself, such as crs:LookName
        if tag["struct"]
        or tag["flat"] is not None
        or "/" in (tag["path"] or "").split("/rdf:")[0]
    )
    prefixes = sorted(
        (table["group1"].removeprefix("XMP-"), table["namespace"])
        for table in dump["tables"]
        if table["namespace"]
        and table["group1"].removeprefix("XMP-") != table["namespace"]
    )

    conversions: list[tuple[tuple[str, str], ...]] = []
    index: dict[tuple[tuple[str, str], ...], int] = {}
    entries = []
    for key, table, tag in tags:
        conv = 0
        if isinstance(tag["print_conv"], dict):
            lookup = tuple(sorted(tag["print_conv"].items()))
            if lookup not in index:
                conversions.append(lookup)
                index[lookup] = len(conversions)
            conv = index[lookup]
        if not tag["binary"] and tag["value_conv"] not in VALUE_CONV:
            raise SystemExit(
                f"no port of the value conversion of {key}: {tag['value_conv']!r}"
            )
        value = "Binary" if tag["binary"] else VALUE_CONV[tag["value_conv"]]
        entries.append(
            f"({rust(key[0])}, {rust(key[1])}, {rust(tag['name'])}, "
            f"{KIND[tag['writable']]}, {LIST[tag['list']]}, {conv}, {value}, "
            f"{print_conv(key, tag)}, {flags(table, tag)}),"
        )

    out = [
        "//! XMP namespaces and tags as ExifTool 13.64 defines them, with structure",
        "//! fields flattened. Generated from its tag tables; data only.",
        "",
        "use super::{Convert::*, Entry, Kind::*, List::*, Print::*};",
        "",
        "/// (prefix, URI) of every namespace the reference knows.",
        "pub(super) const NAMESPACES: &[(&str, &str)] = &[",
        *(
            f"({rust(prefix)}, {rust(uri)}),"
            for prefix, uri in sorted(dump["namespaces"].items())
        ),
        "];",
        "",
        "/// (prefix, URI) of the namespaces structures register as they load,",
        "/// which the writer needs and the reader does not know.",
        "pub(super) const STRUCT_NAMESPACES: &[(&str, &str)] = &[",
        *(
            f"({rust(prefix)}, {rust(uri)}),"
            for prefix, uri in sorted(dump["loaded_namespaces"].items())
            if prefix not in dump["namespaces"]
        ),
        "];",
        "",
        (
            "/// (namespace, tag ID, name, kind, list, print table index, value conversion,"
            " print conversion, flags)"
        ),
        "pub(super) static TAGS: &[Entry] = &[",
        *entries,
        "];",
        "",
        "/// Print conversions, referenced by 1-based index from TAGS.",
        "pub(super) const CONVERSIONS: &[&[(&str, &str)]] = &[",
        *(
            "&[" + " ".join(f"({rust(k)}, {rust(v)})," for k, v in lookup) + "],"
            for lookup in conversions
        ),
        "];",
        "",
        "/// The XML prefix each namespace table writes with, where it differs.",
        "pub(super) const TABLE_PREFIXES: &[(&str, &str)] = &[",
        *(f"({rust(group)}, {rust(prefix)})," for group, prefix in prefixes),
        "];",
        "",
        "/// (namespace, tag ID, property path) of the structure tags and their",
        "/// flattened fields, as the reference writes them.",
        "pub(super) const PATHS: &[(&str, &str, &str)] = &[",
        *(f"({rust(group)}, {rust(id)}, {rust(path)})," for group, id, path in paths),
        "];",
        "",
        "/// (namespace, tag ID, name, list, avoided, structure name, structure",
        '/// namespace or "" when its fields may come from any namespace) of the',
        "/// structure tags.",
        "pub(super) const STRUCTS: &[(&str, &str, &str, bool, bool, &str, &str)] = &[",
        *(
            f"({rust(group)}, {rust(id)}, {rust(name)}, {str(is_list).lower()}, "
            f"{str(avoided).lower()}, {rust(struct_name)}, {rust(struct_ns)}),"
            for group, id, name, is_list, avoided, struct_name, struct_ns in structs
        ),
        "];",
        "",
        "/// The namespaces in the order the reference's tag lookup lists their",
        "/// tables, which decides between tags of the same name.",
        "pub(super) const LOOKUP_ORDER: &[&str] = &[",
        *(f"{rust(group)}," for group in lookup_order(dump)),
        "];",
    ]
    OUTPUT.write_text("\n".join(out) + "\n")
    subprocess.run(["rustfmt", "--edition", "2024", str(OUTPUT)], check=True)
    print(
        f"{len(entries)} tags, {len(structs)} structures -> {OUTPUT.relative_to(ROOT)}"
    )


if __name__ == "__main__":
    main()
