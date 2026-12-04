from __future__ import annotations

import platform
import re
from html.parser import HTMLParser
from pathlib import Path
from typing import TYPE_CHECKING
from xml.etree import ElementTree  # ruff: ignore[suspicious-xml-etree-import]

from oracle import VERSION, ReferenceError, diagnostics, digest, write_json

if TYPE_CHECKING:
    from oracle import Oracle

API_OPTIONS = """
for my $entry (@{Image::ExifTool::AvailableOptions()}) {
    print join("\t", $entry->[0], $entry->[3] ? 0 : 1), "\n";
}
"""
CREATE_EXTENSIONS = """
print "$_\n" for grep { Image::ExifTool::CanCreate($_) } Image::ExifTool::GetFileType();
"""
MODULE_VERSIONS = """
for my $module (@ARGV) {
    my $file = $module;
    $file =~ s{::}{/}g;
    $file .= ".pm";
    my $available = eval { require $file; 1 };
    my $version = $available ? eval { $module->VERSION } : undef;
    print join("\t", $module, $available ? 1 : 0, $version // ""), "\n";
}
"""


class OptionEntries(HTMLParser):
    """Collect anchors and labels in the reference CLI's option details."""

    def __init__(self) -> None:
        super().__init__()
        self.in_options = False
        self.anchor: str | None = None
        self.label: list[str] = []
        self.options: list[dict[str, str]] = []

    def handle_starttag(self, tag: str, attrs: list[tuple[str, str | None]]) -> None:
        anchor = dict(attrs).get("id")
        if tag == "h2" and anchor == "Option-Details":
            self.in_options = True
        elif tag == "h1":
            self.in_options = False
        if self.in_options and tag == "dt":
            self.anchor = anchor
            self.label = []

    def handle_data(self, data: str) -> None:
        if self.anchor is not None:
            self.label.append(data)

    def handle_endtag(self, tag: str) -> None:
        if tag == "dt" and self.anchor is not None:
            self.options.append(
                {"anchor": self.anchor, "label": " ".join("".join(self.label).split())}
            )
            self.anchor = None


def required_output(oracle: Oracle, *args: str, perl: bool = False) -> bytes:
    result = oracle.run(args, oracle.root) if perl else oracle.cli(args, oracle.root)
    if result.returncode != 0:
        raise ReferenceError(
            f"inventory command failed ({result.returncode}): {diagnostics(result)}"
        )
    return result.stdout


def format_counts(oracle: Oracle, formats: list[dict[str, str]]) -> dict[str, int]:
    read = required_output(oracle, "-listf").decode("utf-8")
    write = required_output(oracle, "-listwf").decode("utf-8")
    create = required_output(
        oracle, "-MImage::ExifTool", "-e", CREATE_EXTENSIONS, perl=True
    ).decode("utf-8")
    extensions = {
        "read": read.split("\n", 1)[1].split(),
        "write": write.split("\n", 1)[1].split(),
        "create": create.split(),
    }
    for operation, observed in extensions.items():
        pinned = {row["extension"] for row in formats if row[operation] == "1"}
        if set(observed) != pinned:
            raise ReferenceError(
                f"the reference {operation} capability list differs from the pinned baseline"
            )
    return {operation: len(observed) for operation, observed in extensions.items()}


def documented_modules(oracle: Oracle) -> list[dict[str, object]]:
    readme = (oracle.root / "README").read_text(encoding="utf-8")
    section = readme.split("\nDEPENDENCIES\n", 1)[1].split(
        "\nCOPYRIGHT AND LICENSE\n", 1
    )[0]
    uses = dict(
        re.findall(r"^\s+(\w+(?:::\w+)+)\s+\(([^\n]+)\)", section, re.MULTILINE)
    )
    output = required_output(oracle, "-e", MODULE_VERSIONS, *uses, perl=True)
    rows = []
    for line in output.decode("utf-8").splitlines():
        module, available, version = line.split("\t")
        rows.append(
            {
                "module": module,
                "available": available == "1",
                "version": version or None,
                "use": uses[module],
            }
        )
    return rows


def tag_tables(path: Path) -> list[dict[str, object]]:
    tables = []
    # The pinned reference generated this XML in the same invocation.
    for _, element in ElementTree.iterparse(path):  # ruff: ignore[suspicious-xml-element-tree-usage]
        if element.tag == "table":
            tags = element.findall("tag")
            tables.append(
                {
                    **element.attrib,
                    "tags": len(tags),
                    "writable": sum(tag.get("writable") != "false" for tag in tags),
                }
            )
            element.clear()
    return tables


def files(root: Path, pattern: str) -> dict[str, dict[str, int | str]]:
    return {
        path.relative_to(root).as_posix(): digest(path)
        for path in sorted(root.glob(pattern))
        if path.is_file()
    }


def reference_environment(oracle: Oracle) -> dict[str, object]:
    geolocation = oracle.root / "lib/Image/ExifTool/Geolocation.dat"
    return {
        "platform": platform.platform(),
        "perl": required_output(oracle, "-e", "print $^V", perl=True).decode("utf-8"),
        "locale": oracle.env["LC_ALL"],
        "timezone": oracle.env["TZ"],
        "executable": digest(oracle.executable),
        "optional_modules": documented_modules(oracle),
        "optional_data": {
            geolocation.name: digest(geolocation) if geolocation.is_file() else None
        },
    }


def build_inventory(
    oracle: Oracle, output: Path, formats: list[dict[str, str]]
) -> None:
    output.mkdir(parents=True, exist_ok=True)
    format_summary = format_counts(oracle, formats)
    tag_xml = output / "tags.xml"
    tag_xml.write_bytes(required_output(oracle, "-listx"))
    table_list = tag_tables(tag_xml)
    if not table_list:
        raise ReferenceError("ExifTool returned an empty tag inventory")
    write_json(output / "tag-tables.json", table_list)

    cli_options = OptionEntries()
    cli_options.feed(
        (oracle.root / "html/exiftool_pod.html").read_text(encoding="utf-8")
    )
    api_options = required_output(
        oracle, "-MImage::ExifTool", "-e", API_OPTIONS, perl=True
    )
    api_entries = [
        line.split("\t") for line in api_options.decode("utf-8").splitlines()
    ]
    if not cli_options.options or not api_entries:
        raise ReferenceError("ExifTool returned an empty option inventory")
    write_json(
        output / "inventory.json",
        {
            "oracle_version": VERSION,
            "environment": reference_environment(oracle),
            "extensions": format_summary,
            "tag_tables": len(table_list),
            "tag_xml": digest(tag_xml),
            "options": {
                "cli": cli_options.options,
                "api": [
                    {"name": name, "documented": documented == "1"}
                    for name, documented in api_entries
                ],
            },
            "upstream_tests": {
                "scripts": files(oracle.root, "t/*.t"),
                "expected_outputs": files(oracle.root, "t/*.out"),
                "fixtures": files(oracle.root, "t/images/[!.]*"),
            },
        },
    )
