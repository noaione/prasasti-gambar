"""Generates src/exif/reference.rs from the pinned ExifTool's EXIF and GPS tables.

    python3 crates/prasasti-gambar/tools/gen_exif_print.py

Runs tools/dump_tables.pl for Exif::Main and GPS::Main and writes the name
and flags of every unconditional tag, and each tag's print conversion: its
lookup table, bit names and fallback, or the Rust port of its Perl code. ExifTool is only the data source: CODE maps each Perl
snippet to a hand-written variant in src/exif/print.rs, and a snippet without
a port stops the generator.
"""

from __future__ import annotations

import json
import subprocess
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[3]
CRATE = ROOT / "crates/prasasti-gambar"
EXIFTOOL = ROOT / "sandbox/exiftool-13.64/lib"
OUTPUT = CRATE / "src/exif/reference.rs"
UNKNOWN, BINARY = 1, 2
# the TIFF type ID of each format a tag can force on its value
FORMATS = {
    "int8u": 1,
    "string": 2,
    "int16u": 3,
    "int32u": 4,
    "undef": 7,
    "rational64s": 10,
}
TABLES = {
    "EXIF": "Image::ExifTool::Exif::Main",
    "GPS": "Image::ExifTool::GPS::Main",
    "KODAK": "Image::ExifTool::Kodak::IFD",
}
CODE = {
    "$self->ConvertDateTime($val)": "Same",
    "length($val) <= 64 ? $val : \\$val": "Same",
    "$self->Printable($val, 0)": "Printable",
    "$val =~ tr/ /./; $val": "Version",
    "Image::ExifTool::Exif::PrintExposureTime($val)": "Exposure",
    "Image::ExifTool::Exif::PrintFNumber($val)": "FNumber",
    "$val=~s/\\s+/, /g; $val": "CommaList",
    "Image::ExifTool::Exif::PrintFraction($val)": "Fraction",
    '$val =~ /^(inf|undef)$/ ? $val : "${val} m"': "MetersOrInf",
    '$val =~ /^(inf|undef)$/ ? $val : "$val m"': "MetersOrInf",
    '"$val m"': "Meters",
    'sprintf("%.1f",$val)': "Fixed1",
    'sprintf("%.1f mm",$val)': "Fixed1Mm",
    '"$val C"': "Celsius",
    '"$val mm"': "Millimeters",
    "sub Image::ExifTool::Exif::PrintLensInfo": "LensInfo",
    "Image::ExifTool::Exif::PrintSFR($val)": "Sfr",
    "Image::ExifTool::Exif::PrintCFAPattern($val)": "CfaPattern",
    "int($val * 1000 + 0.5) / 1000": "Thousandths",
    'join("-", map { sprintf("%.2f",$_) } split " ", $val)': "TStop",
    "Image::ExifTool::GPS::PrintTimeStamp($val)": "GpsTimeStamp",
    "Image::ExifTool::GPS::ToDMS($self, $val, 1)": "Dms",
}
# anonymous subs and multi-line code, by tag name
NAMED = {
    "LearningOptOutIn": "LearningOptOut",
    "CompositeImageExposureTimes": "CompositeExposureTimes",
    "CFAPlaneColor": "CfaPlaneColor",
    "TimeCodes": "TimeCodes",
}
# OTHER subs of lookup tables, by name
OTHER = {
    "sub Image::ExifTool::GPS::__ANON__": "Unknown",
    "sub Image::ExifTool::Exif::PrintOpcode": "Opcodes",
}
# Flash's OTHER only translates "On" and "Off" when writing
OTHER_NAMED = {"ComponentsConfiguration": "Components", "Flash": "Unknown"}


def rust_str(text: str) -> str:
    out = []
    for char in text:
        if char in '"\\':
            out.append("\\" + char)
        elif char == "\n":
            out.append("\\n")
        elif ord(char) < 0x20:
            out.append(f"\\x{ord(char):02x}")
        else:
            out.append(char)
    return '"' + "".join(out) + '"'


def rust_bytes(text: str) -> str:
    out = []
    for byte in text.encode("latin-1"):
        if byte in b'"\\':
            out.append("\\" + chr(byte))
        elif 0x20 <= byte < 0x7F:
            out.append(chr(byte))
        else:
            out.append(f"\\x{byte:02x}")
    return 'b"' + "".join(out) + '"'


def lookup(mapping: dict[str, str]) -> str:
    def key(item: tuple[str, str]) -> tuple[int, Any]:
        try:
            return (0, float(item[0]))
        except ValueError:
            return (1, item[0])

    pairs = sorted(mapping.items(), key=key)
    return "&[" + " ".join(f"({rust_bytes(k)}, {rust_str(v)})," for k, v in pairs) + "]"


def print_conv(name: str, info: dict[str, Any]) -> str | None:
    conv = info.get("printconv")
    if conv is None:
        return None
    if "list" in conv:
        # one conversion per value of the list
        items = [print_conv(name, {**info, "printconv": item}) for item in conv["list"]]
        return "List(&[" + " ".join(f"{item}," for item in items) + "])"
    if "code" in conv:
        code = conv["code"]
        variant = NAMED.get(name) or CODE.get(code)
        if variant is None:
            raise SystemExit(f"no port of the print conversion of {name}: {code!r}")
        return variant
    hex_flag = "PrintHex" in (info.get("flags") or []) or bool(info.get("printhex"))
    extra = conv.get("extra") or {}
    if "BITMASK" in extra:
        bits = sorted((int(k), v) for k, v in extra["BITMASK"].items())
        other = "Bits(&[" + " ".join(f"({k}, {rust_str(v)})," for k, v in bits) + "])"
    elif "OTHER" in extra:
        other = OTHER_NAMED.get(name) or OTHER.get(extra["OTHER"])
        if other is None:
            raise SystemExit(
                f"no port of the OTHER conversion of {name}: {extra['OTHER']!r}"
            )
        if other == "Unknown" and hex_flag:
            other = "Hex"
    else:
        other = "Hex" if hex_flag else "Unknown"
    return f"Lookup({lookup(conv.get('map', {}))}, {other})"


def main() -> None:
    dump = json.loads(
        subprocess.run(
            [
                "perl",
                "-I",
                str(EXIFTOOL),
                str(CRATE / "tools/dump_tables.pl"),
                *TABLES.values(),
            ],
            check=True,
            capture_output=True,
            text=True,
        ).stdout
    )
    out = [
        "//! The names, flags and print conversions of ExifTool 13.64's EXIF, GPS and Kodak",
        "//! tables. Generated by tools/gen_exif_print.py; data only.",
        "",
        "use super::print::{Other::*, Print, Print::*};",
        "",
    ]
    count = 0
    for label, table in TABLES.items():
        names = []
        for tag_id, infos in dump["tables"][table]["tags"].items():
            info = infos[0]
            # conditional entries and subdirectories are named by the reader
            if len(infos) > 1 or info.get("condition") or info.get("subdirectory"):
                continue
            flags = (UNKNOWN if info.get("unknown") else 0) | (
                BINARY if info.get("binary") else 0
            )
            names.append(
                (int(tag_id), info["name"], flags, FORMATS.get(info.get("format"), 0))
            )
        names.sort()
        out += [
            f"/// (tag ID, name, flags, forced TIFF type or 0) of the unconditional {label}",
            "/// tags, sorted. Flags: 1 shown only with unknown tags, 2 binary data.",
            f"pub(super) static {label}_NAMES: &[(u16, &str, u8, u16)] = &[",
            *(
                f"(0x{tag_id:04x}, {rust_str(name)}, {flags}, {kind}),"
                for tag_id, name, flags, kind in names
            ),
            "];",
            "",
        ]
        entries = []
        for tag_id, infos in dump["tables"][table]["tags"].items():
            for info in infos:
                variant = print_conv(info["name"], info)
                if variant is not None:
                    entries.append((int(tag_id), info["name"], variant))
        entries.sort(key=lambda entry: (entry[0], entry[1]))
        count += len(entries)
        out += [
            f"/// (tag ID, name, print conversion) of the {label} tags, sorted.",
            f"pub(super) static {label}: &[(u16, &str, Print)] = &[",
            *(
                f"(0x{tag_id:04x}, {rust_str(name)}, {variant}),"
                for tag_id, name, variant in entries
            ),
            "];",
            "",
        ]
    OUTPUT.write_text("\n".join(out))
    subprocess.run(["rustfmt", "--edition", "2024", str(OUTPUT)], check=True)
    print(f"{count} print conversions -> {OUTPUT.relative_to(ROOT)}")


if __name__ == "__main__":
    main()
