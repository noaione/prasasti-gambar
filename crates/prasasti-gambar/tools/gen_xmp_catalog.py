"""Generates src/xmp/catalog.rs from the pinned ExifTool's XMP tag tables.

    python3 crates/metagambar/tools/gen_xmp_catalog.py

Runs tools/dump_xmp.pl, which loads every namespace table under XMP::Main and
flattens its structures as ExifTool does, then writes the catalog and formats
it with rustfmt. ExifTool is only the data source: its Perl conversions map to
the hand-written Rust variants in VALUE_CONV and PRINT_CONV, and a conversion
without a port is marked Unported or NotPorted.
"""

from __future__ import annotations

import json
import subprocess
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[3]
CRATE = ROOT / "crates/metagambar"
EXIFTOOL = ROOT / "sandbox/exiftool-13.64/lib"
OUTPUT = CRATE / "src/xmp/catalog.rs"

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
}
# the CameraRaw preferences print conversion, matched by its start
PREFS = "\n            $val =~ s[\\s*(\\d+):\\s*(\\d+):\\s*(\\d+):\\s*(\\S*)]"
# PLUS MediaSummaryCode prints through its hash and a custom formatter
MEDIA_SUMMARY = ("plus", "MediaSummaryCode")
AVOID, NOT_WRITABLE, FLAT, RESOURCE = 1, 2, 4, 8


def rust(text: str) -> str:
    escaped = text.replace("\\", "\\\\").replace('"', '\\"').replace("\n", "\\n")
    return f'"{escaped}"'


def print_conv(key: tuple[str, str], tag: dict[str, Any]) -> str:
    code = tag["print_conv"]
    if key == MEDIA_SUMMARY:
        return "MediaSummary"
    if isinstance(code, dict):
        return "Same"
    if isinstance(code, str) and code.startswith(PREFS):
        return "Prefs"
    return PRINT_CONV.get(code, "NotPorted")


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
        value = (
            "Binary" if tag["binary"] else VALUE_CONV.get(tag["value_conv"], "Unported")
        )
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
        "/// (namespace, tag ID, name, list, avoided, structure name) of the structure",
        "/// tags.",
        "pub(super) const STRUCTS: &[(&str, &str, &str, bool, bool, &str)] = &[",
        *(
            f"({rust(group)}, {rust(id)}, {rust(name)}, {str(is_list).lower()}, "
            f"{str(avoided).lower()}, {rust(struct_name)}),"
            for group, id, name, is_list, avoided, struct_name in structs
        ),
        "];",
    ]
    OUTPUT.write_text("\n".join(out) + "\n")
    subprocess.run(["rustfmt", "--edition", "2024", str(OUTPUT)], check=True)
    print(
        f"{len(entries)} tags, {len(structs)} structures -> {OUTPUT.relative_to(ROOT)}"
    )


if __name__ == "__main__":
    main()
