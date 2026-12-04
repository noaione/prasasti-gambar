from __future__ import annotations

import unittest
import zlib
from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import Mock

from oracle import Oracle, _inflated, decode_tags, write_json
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

    def test_output_digest_ignores_deflate_choices(self) -> None:
        text = b"profile data " * 40

        def png(level: int) -> bytes:
            body = b"icc\0\0" + zlib.compress(text, level)
            return (
                b"\x89PNG\r\n\x1a\n"
                + len(body).to_bytes(4, "big")
                + b"iCCP"
                + body
                + b"crc!"
            )

        def flif(level: int) -> bytes:
            packer = zlib.compressobj(level, zlib.DEFLATED, -15)
            body = packer.compress(text) + packer.flush()
            return (
                b"FLIF\x31\x01\x0f\x0feXmp"
                + bytes([0x80 | len(body) >> 7, len(body) & 127])
                + body
                + b"\0rest"
            )

        self.assertNotEqual(png(1), png(9))
        self.assertEqual(_inflated(png(1)), _inflated(png(9)))
        self.assertIn(text, _inflated(png(1)))
        self.assertEqual(_inflated(flif(1)), _inflated(flif(9)))
        self.assertIn(text, _inflated(flif(1)))


if __name__ == "__main__":
    unittest.main()
