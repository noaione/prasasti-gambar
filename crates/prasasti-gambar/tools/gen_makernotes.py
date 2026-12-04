"""Generates src/makernotes/tables.rs from the reference's tag tables.

    python3 crates/metagambar/tools/gen_makernotes.py [--report]

Runs tools/dump_tables.pl against the pinned ExifTool and writes the tables
as Rust data. Lookup tables, formats, counts and simple conditions translate
directly. Perl snippets do not: each one maps to a hand-written Rust function
through PORTS, and the rest become `Unported` so the reader keeps the raw
value. `--report` lists the unported snippets by how often they occur.
"""

from __future__ import annotations

import collections
import json
import re
import subprocess
import sys
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[3]
CRATE = ROOT / "crates/metagambar"
EXIFTOOL = ROOT / "sandbox/exiftool-13.64/lib"
OUTPUT = CRATE / "src/makernotes/tables.rs"
ROOTS = ["Image::ExifTool::Canon::Main"]

# snippet text, with whitespace collapsed, to its Rust port in convert.rs
PORTS = {
    "$val ? $val : undef": "nonzero",
    "sub Image::ExifTool::Exif::PrintParameter": "print_parameter",
    "Image::ExifTool::Canon::CameraISO($val)": "canon_camera_iso",
    "exp(Image::ExifTool::Canon::CanonEv($val)*log(2)/2)": "canon_aperture",
    "exp(-Image::ExifTool::Canon::CanonEv($val)*log(2))": "canon_exposure",
    "exp(-Image::ExifTool::Canon::CanonEv($val)*log(2))*1000/32": "canon_exposure_20d",
    "exp($val/32*log(2))*100": "canon_auto_iso",
    "exp($val/32*log(2))*100/32": "canon_base_iso",
    "return 'Off' unless $val; return (($val&0xfff) / 10) . ' s' . ($val & 0x4000 ? ', Custom' : '');": "canon_self_timer",
    '$val > 0 ? "+$val" : $val': "plus_sign",
    '$val == 8 ? "n/a" : $val': "canon_optical_zoom",
    'sprintf("%.2f mm",$val)': "sprintf_2f_mm",
    "($val > -1000 and ($val or $$self{Model}=~/(EOS|PowerShot|IXUS|IXY)/))? $val : undef": "canon_target_exposure",
    # shortcut: CRW keeps a zero exposure time, read FILE_TYPE when CRW is read
    '($val or $$self{FILE_TYPE} eq "CRW") ? $val : undef': "nonzero",
    "Image::ExifTool::Exif::PrintExposureTime($val)": "exposure_time",
    "Image::ExifTool::Canon::FindFirmVer($self, \\$val)": "canon_firmware",
    'sprintf("%.2g",$val)': "sprintf_2g",
    'sprintf("%.0f",$val)': "sprintf_0f",
    'sprintf("%.2f",$val)': "sprintf_2f",
    "$_=$val,s/(\\d+)(\\d{4})/$1-$2/,$_": "file_number",
    'sprintf("%.10u",$val)': "serial_10",
    'sprintf("%.6u",$val)': "serial_6",
    '$val > 655.345 ? "inf" : "$val m"': "focus_distance",
    "Image::ExifTool::DecodeBits($val, undef, 16)": "decode_bits_16",
}

FORMATS = {
    "int8u": "Int8u",
    "int8s": "Int8s",
    "int16u": "Int16u",
    "int16s": "Int16s",
    "int16uRev": "Int16uRev",
    "int32u": "Int32u",
    "int32s": "Int32s",
    "rational32u": "Rational32u",
    "rational64u": "Rational64u",
    "rational64s": "Rational64s",
    "float": "Float",
    "double": "Double",
    "string": "String",
    "undef": "Undef",
    "binary": "Undef",
}

unported: collections.Counter[str] = collections.Counter()


def text(value: str) -> str:
    """A Rust string literal."""
    hashes = "#"
    while f'"{hashes}' in value:
        hashes += "#"
    return f'r{hashes}"{value}"{hashes}'


def squash(code: str) -> str:
    return re.sub(r"\s+", " ", code).strip()


def unported_item(kind: str, code: str) -> str:
    unported[f"{kind}: {squash(code)}"] += 1
    return f"{kind}::Unported"


def const_name(table: str) -> str:
    short = table.removeprefix("Image::ExifTool::")
    snake = re.sub(r"(?<=[a-z0-9])(?=[A-Z])|::", "_", short)
    return re.sub(r"\W", "_", snake).upper()


def format_and_count(spec: str | None, count: str | None) -> tuple[str, str]:
    if spec is None:
        return "None", count_item(count)
    match = re.fullmatch(r"(\w+)(?:\[(.+)\])?", spec)
    if match is None or match[1] not in FORMATS:
        raise SystemExit(
            f"format {spec!r} has no Format variant yet, add one to table.rs"
        )
    return f"Some(Format::{FORMATS[match[1]]})", count_item(match[2] or count)


def count_item(count: str | None) -> str:
    if count is None:
        return "Count::Default"
    count = count.strip()
    if re.fullmatch(r"\d+|0x[0-9a-f]+", count):
        return f"Count::Fixed({int(count, 0)})"
    if match := re.fullmatch(r"\$val\{(\d+)\}", count):
        return f"Count::Value({match[1]})"
    if match := re.fullmatch(r"int\(\(\$val\{(\d+)\}\+15\)/16\)(?:\+(\d+))?", count):
        return f"Count::Words({match[1]}, {match[2] or 0})"
    if count == "$size":
        return "Count::Rest"
    raise SystemExit(f"count {count!r} has no Count variant yet, add one to table.rs")


def rust_regex(pattern: str) -> str | None:
    """A Perl regex as the regex crate reads it, or None when it needs more."""
    if re.search(r"\(\?[=!<]|\\[1-9]|\\[zZG]", pattern):
        return None
    pattern = re.sub(r"\\0(?![0-7])", r"\\x00", pattern)
    return re.sub(r"\\([1-7][0-7]{0,2})", lambda m: f"\\x{int(m[1], 8):02x}", pattern)


ATOM = re.compile(
    r"""\$\$self\{(?P<who>Make|Model)\}\s*(?P<op>=~|!~)\s*/(?P<re>(?:\\.|[^/])*)/(?P<flags>[a-z]*)
    |\$\$valPt\s*=~\s*/(?P<bytes>(?:\\.|[^/])*)/(?P<bflags>[a-z]*)
    |\$count\s*(?P<cmp>==|!=|<=|>=|<|>)\s*(?P<n>\d+)
    |\$\$self\{(?P<state>\w+)\}(?:\s*(?P<scmp>==|!=|<=|>=|<|>)\s*(?P<sn>-?[\d.]+))?
    |\$\$self\{(?P<remember>\w+)\}\s*=\s*\$count""",
    re.VERBOSE,
)
COMPARE = {"==": "Eq", "!=": "Ne", "<": "Lt", "<=": "Le", ">": "Gt", ">=": "Ge"}


def condition(code: str | None) -> str:
    if code is None:
        return "Cond::Always"
    return translate(squash(code)) or unported_item("Cond", code)


def split_top(code: str, words: tuple[str, ...]) -> list[str] | None:
    """Splits on a logical operator outside parentheses and regexes."""
    parts, depth, start, at = [], 0, 0, 0
    in_regex = False
    while at < len(code):
        char = code[at]
        if char == "\\":
            at += 2
            continue
        if char == "/" and (in_regex or re.search(r"[=!]~\s*$", code[:at])):
            in_regex = not in_regex
        elif not in_regex and char == "(":
            depth += 1
        elif not in_regex and char == ")":
            depth -= 1
        elif not in_regex and depth == 0:
            for word in words:
                if code.startswith(f" {word} ", at):
                    parts.append(code[start:at])
                    start = at + len(word) + 2
                    at = start - 1
                    break
        at += 1
    parts.append(code[start:])
    return parts if len(parts) > 1 else None


def translate(code: str) -> str | None:
    code = code.strip()
    while (
        code.startswith("(")
        and code.endswith(")")
        and split_top(code[1:-1], ()) is None
    ):
        inner = code[1:-1]
        if inner.count("(") != inner.count(")"):
            break
        code = inner.strip()
    for words, kind in ((("or", "||"), "Any"), (("and", "&&"), "All")):
        if parts := split_top(code, words):
            items = [translate(part) for part in parts]
            if any(item is None for item in items):
                return None
            return f"Cond::{kind}(&[{', '.join(items)}])"
    if code.startswith("not "):
        inner = translate(code[4:])
        return inner and f"Cond::Not(&{inner})"
    match = ATOM.fullmatch(code)
    if match is None:
        return None
    if match["who"]:
        pattern = rust_regex(match["re"])
        if pattern is None:
            return None
        flags = "(?i)" if "i" in match["flags"] else ""
        return f"Cond::{match['who']}({text(flags + pattern)}, {str(match['op'] == '=~').lower()})"
    if match["bytes"] is not None:
        pattern = rust_regex(match["bytes"])
        if pattern is None:
            return None
        return f"Cond::Bytes({text('(?s-u)' + pattern)})"
    if match["remember"]:
        return f"Cond::Remember({text(match['remember'])})"
    if match["state"]:
        if match["scmp"]:
            return f"Cond::StateCompare({text(match['state'])}, Compare::{COMPARE[match['scmp']]}, {float(match['sn'])!r})"
        return f"Cond::State({text(match['state'])})"
    return f"Cond::Count(Compare::{COMPARE[match['cmp']]}, {match['n']})"


NUMBER = r"(-?(?:0x[0-9a-fA-F]+|\d+(?:\.\d+)?))"
NEGATE = {"Eq": "Ne", "Ne": "Eq", "Lt": "Ge", "Ge": "Lt", "Gt": "Le", "Le": "Gt"}
# `$$self{X} = $val` stores the value; the store is recorded on the Info
STORE = re.compile(
    r"\(?\$\$self\{(\w+)\} = \$val\)?(?:; \$val)?(?P<undef> \|\| undef)?"
)


def shape(code: str) -> str | None:
    """Fixed shapes that translate to data instead of a port."""
    if match := re.fullmatch(
        rf"\$val ?(==|!=|<=|>=|<|>) ?{NUMBER} ?\? ?(undef ?: ?\$val|\$val ?: ?undef)",
        code,
    ):
        compare = COMPARE[match[1]]
        if match[3].startswith("$val"):
            compare = NEGATE[compare]
        return f"Conv::UndefIf(Compare::{compare}, {float(int(match[2], 0) if 'x' in match[2] else match[2])!r})"
    if code in ("$val || undef", "$val ? $val : undef"):
        return "Conv::UndefIf(Compare::Eq, 0.0)"
    ops = re.fullmatch(rf"\$val((?: ?[*/] ?{NUMBER})*)((?: ?[+-] ?{NUMBER})*)", code)
    if ops and (ops[1] or ops[3]):
        steps = re.findall(rf"([*/+-]) ?{NUMBER}", ops[1] + ops[3])
        items = ", ".join(
            f"('{op}', {float(int(n, 0) if 'x' in n else n)!r})" for op, n in steps
        )
        return f"Conv::Arith(&[{items}])"
    if match := re.fullmatch(r'"([^"$\\@]*)\$val([^"$\\@{\[]*)"', code):
        return f"Conv::Text({text(match[1])}, {text(match[2])})"
    return None


def conversion(value: Any, kind: str) -> str:
    if value is None:
        return "Conv::None"
    if "list" in value:
        return f"Conv::List(&[{', '.join(conversion(item, kind) for item in value['list'])}])"
    if "map" in value:
        extra = value.get("extra", {})
        entries = ", ".join(
            f"({text(key)}, {text(label)})"
            for key, label in sorted(value["map"].items())
        )
        bits = ", ".join(
            f"({int(bit)}, {text(label)})"
            for bit, label in sorted(
                extra.get("BITMASK", {}).items(), key=lambda item: int(item[0])
            )
        )
        hex_flag = "true" if extra.get("PrintHex") else "false"
        other = "None"
        if "OTHER" in extra:
            if extra["OTHER"] in PORTS:
                other = f"Some(convert::{PORTS[extra['OTHER']]})"
            else:
                unported[f"Other: {extra['OTHER']}"] += 1
        return f"Conv::Map {{ entries: &[{entries}], bits: &[{bits}], hex: {hex_flag}, other: {other} }}"
    code = squash(value["code"])
    if kind == "Raw" and (store := STORE.fullmatch(code)):
        return "Conv::UndefIf(Compare::Eq, 0.0)" if store["undef"] else "Conv::None"
    if code in PORTS:
        return f"Conv::Fn(convert::{PORTS[code]})"
    if translated := shape(code):
        return translated
    return unported_item("Conv", f"{kind} {code}")


def info(item: dict[str, Any], names: dict[str, str]) -> str:
    fmt, count = format_and_count(item.get("format"), item.get("count"))
    sub = item.get("subdirectory", {}).get("TagTable")
    sub_item = f"Some(&{names[sub]})" if sub in names else "None"
    store = item.get("datamember")
    raw = item.get("rawconv")
    if raw and "code" in raw and (match := STORE.fullmatch(squash(raw["code"]))):
        store = match[1]
    store_item = f"Some({text(store)})" if store else "None"
    return (
        f"Info {{ name: {text(item['name'])}, format: {fmt}, count: {count}, "
        f"condition: {condition(item.get('condition'))}, "
        f"raw_conv: {conversion(item.get('rawconv'), 'Raw')}, "
        f"value_conv: {conversion(item.get('valueconv'), 'Value')}, "
        f"print_conv: {conversion(item.get('printconv'), 'Print')}, "
        f"sub: {sub_item}, unknown: {'true' if item.get('unknown') else 'false'}, store: {store_item} }}"
    )


def process(table: dict[str, Any]) -> str:
    proc = table.get("process_proc")
    if proc is None:
        return "Process::Ifd"
    if proc.endswith("::ProcessBinaryData"):
        return "Process::Binary"
    if proc.endswith("Canon::ProcessSerialData"):
        return "Process::Serial"
    unported[f"Process: {proc}"] += 1
    return "Process::Unported"


def generate(tables: dict[str, Any]) -> str:
    names = {name: const_name(name) for name in tables}
    assert len(set(names.values())) == len(names), "table names collide"
    out = [
        "//! Generated by tools/gen_makernotes.py from ExifTool 13.64; do not edit.\n",
        "use super::convert;",
        "use super::table::*;\n",
    ]
    for name in sorted(tables):
        table = tables[name]
        fmt, _ = format_and_count(table.get("format", "int8u"), None)
        entries = []
        for tag_id in sorted(table["tags"], key=float):
            if not re.fullmatch(r"-?\d+", tag_id):
                continue
            infos = ", ".join(
                info(item, names)
                for item in table["tags"][tag_id]
                if isinstance(item, dict)
            )
            entries.append(f"    Entry {{ id: {tag_id}, infos: &[{infos}] }},")
        group = table.get("groups", {}).get("1", name.split("::")[2])
        out.append(
            f"pub(crate) static {names[name]}: Table = Table {{\n"
            f"    group: {text(group)},\n"
            f"    process: {process(table)},\n"
            f"    format: {fmt.removeprefix('Some(').removesuffix(')')},\n"
            f"    first_entry: {int(table.get('first_entry', 0))},\n"
            f"    tags: &[\n" + "\n".join(entries) + "\n    ],\n};\n"
        )
    listed = ", ".join(f"&{names[name]}" for name in sorted(tables))
    out.append(f"#[cfg(test)]\npub(crate) static ALL: &[&Table] = &[{listed}];")
    return "\n".join(out)


def main() -> None:
    dump = subprocess.run(
        ["perl", "-I", str(EXIFTOOL), str(CRATE / "tools/dump_tables.pl"), *ROOTS],
        check=True,
        capture_output=True,
    )
    tables = json.loads(dump.stdout)["tables"]
    OUTPUT.write_text(generate(tables))
    subprocess.run(["rustfmt", "--edition", "2024", str(OUTPUT)], check=True)
    print(
        f"{len(tables)} tables, {sum(unported.values())} unported uses of {len(unported)} snippets"
    )
    if "--report" in sys.argv:
        for snippet, uses in unported.most_common():
            print(f"{uses:5} {snippet[:150]}")


if __name__ == "__main__":
    main()
