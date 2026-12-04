from __future__ import annotations

import argparse
import csv
import json
import shutil
import sys
from pathlib import Path
from tempfile import TemporaryDirectory
from typing import TYPE_CHECKING, NotRequired, TypedDict

from inventory import build_inventory, reference_environment
from oracle import (
    CORPUS,
    DOCS,
    REFERENCE,
    REPO,
    VERSION,
    Oracle,
    ReferenceError,
    diagnostics,
    digest,
    output_digest,
    write_json,
    write_outcome,
)

if TYPE_CHECKING:
    from collections.abc import Sequence

SCHEMA_VERSION = 1
CASES = Path(__file__).with_name("cases.json")
RESULTS = REPO / "sandbox/metagambar-conformance"
CAPABILITY_KEYS = ("extension", "format", "variant", "metadata", "operation", "profile")
POSITIVE_OUTCOMES = {"read", "updated", "created"}


class Case(TypedDict):
    id: str
    extension: str
    format: str
    variant: NotRequired[str]
    metadata: str
    operation: str
    profile: str
    fixtures: list[str]
    args: list[str]
    target: NotRequired[str]
    readback_profile: NotRequired[str]
    # reference arguments that prepare the target before the operation under test
    setup: NotRequired[list[str]]
    expected: str


def tsv(name: str) -> list[dict[str, str]]:
    with (DOCS / name).open(encoding="utf-8", newline="") as source:
        return list(csv.DictReader(source, delimiter="\t"))


def native_cases(rows: list[dict[str, str]]) -> list[Case]:
    cases: list[Case] = []
    for row in rows:
        path = Path(row["path"])
        cases.append(
            {
                "id": f"native-{path.stem}",
                "extension": path.suffix[1:].upper(),
                "format": row["file_type"],
                "variant": f"{row['camera']} ({row['variant']})",
                "metadata": "all",
                "operation": "read",
                "profile": "grouped-display",
                "fixtures": [row["path"]],
                "args": [path.name],
                "expected": "read",
            }
        )
    return cases


def observe(
    case: Case, oracle: Oracle, scratch: Path
) -> tuple[dict[str, object], list[dict[str, object]]]:
    if case["operation"] == "read":
        observation, evidence = oracle.read(case["profile"], case["args"], scratch)
        tags = observation.get("tags")
        if observation["outcome"] == "read" and isinstance(tags, list):
            file_types = [
                value for key, value in tags if key.rsplit(":", 1)[-1] == "FileType"
            ]
            if file_types[:1] != [case["format"]]:
                raise ReferenceError(
                    f"expected detected format {case['format']}, got {file_types}"
                )
        return observation, [evidence]

    result = oracle.cli(case["args"], scratch)
    outcome = write_outcome(result)
    outputs = {
        path.name: output_digest(path)
        for path in sorted(scratch.iterdir())
        if path.is_file()
    }
    target = case["target"]
    if outcome == "rejected" and target not in outputs:
        readback, read_command = None, None
    elif target not in outputs:
        raise ReferenceError(
            f"the reference did not leave the expected target {target}"
        )
    else:
        profile = case.get("readback_profile", "grouped-numeric")
        readback, read_command = oracle.read(profile, (target,), scratch)
    observation = {
        "outcome": outcome,
        "diagnostics": diagnostics(result),
        "outputs": outputs,
        "readback": readback,
    }
    write_command = {
        "args": case["args"],
        "exit_code": result.returncode,
        "stdout": result.stdout.decode("utf-8").splitlines(),
    }
    return observation, [write_command] if read_command is None else [
        write_command,
        read_command,
    ]


def prepare(case: Case, oracle: Oracle, scratch: Path) -> dict[str, object]:
    """Runs the case's setup on the scratch target and returns the prepared digest."""
    target = case.get("target", Path(case["fixtures"][0]).name)
    result = oracle.cli(["-overwrite_original", *case["setup"], target], scratch)
    if write_outcome(result) != "updated":
        raise ReferenceError(f"setup did not update {target}")
    return digest(scratch / target)


def capture_case(
    case: Case, oracle: Oracle, fixture_root: Path, pins: dict[str, dict[str, str]]
) -> dict[str, object]:
    capability = {key: case.get(key, "default") for key in CAPABILITY_KEYS}
    record: dict[str, object] = {"id": case["id"], "capability": capability}
    with TemporaryDirectory(prefix="metagambar-") as directory:
        scratch = Path(directory)
        inputs = {}
        for filename in case["fixtures"]:
            source = fixture_root / filename
            destination = scratch / source.name
            if destination.exists():
                raise ValueError(
                    f"duplicate fixture basename in {case['id']}: {source.name}"
                )
            try:
                shutil.copyfile(source, destination)
            except FileNotFoundError:
                return {**record, "status": "missing_fixture", "detail": filename}
            fingerprint = digest(destination)
            pin = pins[filename]
            if fingerprint != {"sha256": pin["sha256"], "bytes": int(pin["bytes"])}:
                return {**record, "status": "invalid_fixture", "detail": filename}
            inputs[filename] = fingerprint

        prepared = None
        if "setup" in case:
            try:
                prepared = prepare(case, oracle, scratch)
            except ReferenceError as exc:
                return {**record, "status": "reference_error", "detail": str(exc)}
        try:
            observation, evidence = observe(case, oracle, scratch)
            outcome = observation["outcome"]
            if outcome != case["expected"]:
                raise ReferenceError(f"expected {case['expected']}, got {outcome}")
        except (ReferenceError, json.JSONDecodeError, UnicodeError) as exc:
            return {**record, "status": "reference_error", "detail": str(exc)}

    if prepared is not None:
        record["prepared"] = prepared
    return {
        **record,
        "inputs": inputs,
        "status": "captured",
        "observation": observation,
        "evidence": evidence,
    }


def uncovered(
    cases: list[Case], records: Sequence[dict[str, object]]
) -> dict[str, list[str]]:
    covered = {
        (case["extension"], case["operation"])
        for case, record in zip(cases, records, strict=True)
        if record["status"] == "captured" and case["expected"] in POSITIVE_OUTCOMES
    }
    formats = tsv("exiftool-13.64-formats.tsv")
    return {
        operation: [
            row["extension"]
            for row in formats
            if row[operation] == "1" and (row["extension"], operation) not in covered
        ]
        for operation in ("read", "write", "create")
    }


def capture(
    oracle: Oracle, corpus: Path, suite: str, selected: list[str], output: Path
) -> int:
    if suite == "upstream":
        pins = tsv("upstream-fixtures.tsv")
        cases: list[Case] = json.loads(CASES.read_text(encoding="utf-8"))
        fixture_root = oracle.root
    else:
        pins = tsv("native-raw.tsv")
        cases = native_cases(pins)
        fixture_root = corpus

    unknown = set(selected) - {case["id"] for case in cases}
    if unknown:
        raise ValueError(f"unknown case IDs for {suite}: {', '.join(sorted(unknown))}")
    if selected:
        cases = [case for case in cases if case["id"] in selected]

    pins_by_path = {row["path"]: row for row in pins}
    records = [capture_case(case, oracle, fixture_root, pins_by_path) for case in cases]
    coverage = uncovered(cases, records)
    write_json(
        output,
        {
            "schema_version": SCHEMA_VERSION,
            "oracle_version": VERSION,
            "environment": reference_environment(oracle),
            "suite": suite,
            "cases": records,
            "advertised_without_positive_capture": coverage,
        },
    )
    failed = 0
    for record in records:
        if record["status"] != "captured":
            failed += 1
            print(
                f"{record['id']}: {record['status']} ({record['detail']})",
                file=sys.stderr,
            )
    omissions = ", ".join(
        f"{len(extensions)} {operation}" for operation, extensions in coverage.items()
    )
    print(
        f"{len(records) - failed}/{len(records)} reference cases captured in {output}"
    )
    print(f"Advertised extensions without a positive capture in this run: {omissions}")
    return int(failed != 0)


def load_records(path: Path) -> dict[str, dict[str, object]]:
    document = json.loads(path.read_text(encoding="utf-8"))
    if (
        not isinstance(document, dict)
        or document.get("schema_version") != SCHEMA_VERSION
    ):
        raise ValueError(f"{path}: expected comparison schema {SCHEMA_VERSION}")
    records = {record["id"]: record for record in document["cases"]}
    if not records or len(records) != len(document["cases"]):
        raise ValueError(f"{path}: expected a non-empty list of unique case IDs")
    return records


def compare(reference: Path, candidate: Path) -> int:
    expected = load_records(reference)
    actual = load_records(candidate)
    counts: dict[str, int] = {}
    for case_id, record in expected.items():
        other = actual.get(case_id)
        if record["status"] != "captured":
            status, detail = "reference_unavailable", str(record["status"])
        elif other is None:
            status, detail = "missing_candidate", ""
        elif other["status"] != "captured":
            status, detail = "candidate_unavailable", str(other["status"])
        else:
            fields = [
                field
                for field in ("capability", "inputs", "observation")
                if json.dumps(record[field], sort_keys=True)
                != json.dumps(other[field], sort_keys=True)
            ]
            status, detail = (
                ("mismatched", ", ".join(fields)) if fields else ("matched", "")
            )
        counts[status] = counts.get(status, 0) + 1
        if status != "matched":
            print(f"{case_id}: {status} {detail}".rstrip(), file=sys.stderr)
    unexpected = sorted(actual.keys() - expected.keys())
    if unexpected:
        counts["unexpected_candidate"] = len(unexpected)
        print(f"Unexpected case IDs: {', '.join(unexpected)}", file=sys.stderr)
    print(", ".join(f"{count} {status}" for status, count in sorted(counts.items())))
    return int(counts.get("matched") != len(expected) or bool(unexpected))


def main() -> int:
    parser = argparse.ArgumentParser(
        description="metagambar's pinned ExifTool conformance harness"
    )
    subcommands = parser.add_subparsers(dest="command", required=True)
    inventory = subcommands.add_parser(
        "inventory", help="inventory the pinned ExifTool distribution"
    )
    inventory.add_argument("--reference", type=Path, default=REFERENCE)
    inventory.add_argument("--output", type=Path, default=RESULTS / "inventory")

    snapshot = subcommands.add_parser(
        "capture", help="capture reference observations on scratch copies"
    )
    snapshot.add_argument("--reference", type=Path, default=REFERENCE)
    snapshot.add_argument("--corpus", type=Path, default=CORPUS)
    snapshot.add_argument(
        "--suite", choices=("upstream", "native-raw"), default="upstream"
    )
    snapshot.add_argument(
        "--case", action="append", default=[], help="select a case ID, repeat for more"
    )
    snapshot.add_argument("--output", type=Path)

    diff = subcommands.add_parser(
        "compare", help="compare a capture against a candidate JSON document"
    )
    diff.add_argument("reference", type=Path)
    diff.add_argument("candidate", type=Path)

    options = parser.parse_args()
    try:
        if options.command == "compare":
            return compare(options.reference, options.candidate)
        oracle = Oracle(options.reference)
        if options.command == "inventory":
            build_inventory(oracle, options.output, tsv("exiftool-13.64-formats.tsv"))
            print(f"Inventory written to {options.output}")
            return 0
        output = options.output or RESULTS / f"{options.suite}.json"
        return capture(oracle, options.corpus, options.suite, options.case, output)
    except (ReferenceError, OSError, ValueError, KeyError, TypeError) as exc:
        print(exc, file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
