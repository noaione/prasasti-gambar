from __future__ import annotations

import unittest
from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import Mock

from oracle import Oracle, decode_tags, write_json
from run import SCHEMA_VERSION, Case, capture_case, compare


class HarnessTests(unittest.TestCase):
    def test_decode_keeps_occurrences_and_distinguishes_structures_from_lists(
        self,
    ) -> None:
        payload = (
            b'[{"SourceFile":"test.jpg","A":"001","B":{"n":"1","n":"2"},"A":["001"]}]'
        )
        self.assertEqual(
            decode_tags(payload),
            [["A", "001"], ["B", {"fields": [["n", "1"], ["n", "2"]]}], ["A", ["001"]]],
        )

    def test_missing_or_changed_fixture_never_reaches_oracle(self) -> None:
        case: Case = {
            "id": "fixture-policy",
            "extension": "JPG",
            "format": "JPEG",
            "metadata": "all",
            "operation": "read",
            "profile": "default",
            "fixtures": ["test.jpg"],
            "args": ["test.jpg"],
            "expected": "read",
        }
        pins = {"test.jpg": {"bytes": "0", "sha256": "baseline-hash"}}
        oracle = Mock(spec=Oracle)
        with TemporaryDirectory() as directory:
            root = Path(directory)
            self.assertEqual(
                capture_case(case, oracle, root, pins)["status"], "missing_fixture"
            )
            (root / "test.jpg").write_bytes(b"changed")
            self.assertEqual(
                capture_case(case, oracle, root, pins)["status"], "invalid_fixture"
            )
        self.assertEqual(oracle.mock_calls, [])

    def test_compare_requires_ordered_observations_and_every_case(self) -> None:
        case = {
            "id": "order",
            "status": "captured",
            "capability": {},
            "inputs": {},
            "observation": {"tags": [["A", "1"], ["A", "2"]]},
        }
        other_case = {**case, "id": "other"}
        with (
            TemporaryDirectory() as directory,
            redirect_stdout(StringIO()),
            redirect_stderr(StringIO()) as stderr,
        ):
            reference = Path(directory) / "reference.json"
            candidate = Path(directory) / "candidate.json"
            write_json(
                reference,
                {"schema_version": SCHEMA_VERSION, "cases": [case, other_case]},
            )
            write_json(
                candidate,
                {"schema_version": SCHEMA_VERSION, "cases": [other_case, case]},
            )
            self.assertEqual(compare(reference, candidate), 0)

            reordered = {**case, "observation": {"tags": [["A", "2"], ["A", "1"]]}}
            write_json(
                candidate, {"schema_version": SCHEMA_VERSION, "cases": [reordered]}
            )
            self.assertEqual(compare(reference, candidate), 1)
            self.assertIn("order: mismatched observation", stderr.getvalue())
            self.assertIn("other: missing_candidate", stderr.getvalue())

    def test_compare_does_not_count_matching_unavailable_cases_as_passes(self) -> None:
        document = {
            "schema_version": SCHEMA_VERSION,
            "cases": [{"id": "missing", "status": "missing_fixture"}],
        }
        with (
            TemporaryDirectory() as directory,
            redirect_stdout(StringIO()),
            redirect_stderr(StringIO()) as stderr,
        ):
            path = Path(directory) / "missing.json"
            write_json(path, document)
            self.assertEqual(compare(path, path), 1)
            self.assertIn(
                "missing: reference_unavailable missing_fixture", stderr.getvalue()
            )


if __name__ == "__main__":
    unittest.main()
