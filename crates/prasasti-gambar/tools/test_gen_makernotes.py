"""Checks for the maker-note generator's Perl translators.

Run from this folder: `python -m unittest test_gen_makernotes`.
"""

from __future__ import annotations

import unittest

from gen_makernotes import arithmetic, merge_nested, printf


class TranslatorTests(unittest.TestCase):
    def test_or_binds_looser_than_and(self) -> None:
        code = arithmetic(
            "(($$self{LensMount} != 0) or ($val > 0 and $val < 32784))",
            "v",
            truth=True,
            member=lambda name: f"cx.state.{name.lower()}",
        )
        self.assertEqual(code, "cx.state.lensmount != 0.0 || v > 0.0 && v < 32784.0")
        # an `or` inside an `and` keeps its parentheses
        code = arithmetic("($val > 1 or $val < 0) and $val != 5", "v", truth=True)
        self.assertEqual(code, "(v > 1.0 || v < 0.0) && v != 5.0")

    def test_parenthesised_cast_is_not_wrapped_twice(self) -> None:
        code = arithmetic(
            "($$self{FlashFired} & 0x01) != 1",
            None,
            truth=True,
            member=lambda name: f"cx.state.{name.lower()}",
        )
        self.assertNotIn("((((", code or "")

    def test_merges_an_if_left_alone_in_another(self) -> None:
        code = """if let Some(v) = r.text(0, 4) {
if PATTERN.is_match(v.as_bytes()) {
out.add("Version", v.as_str());
}
}"""
        merged = """if let Some(v) = r.text(0, 4) && PATTERN.is_match(v.as_bytes()) {
out.add("Version", v.as_str());
}"""
        self.assertEqual(merge_nested(code), merged)
        # an inner `else` stays nested
        kept = code.replace('out.add("Version", v.as_str());', "a();\n} else {\nb();")
        self.assertEqual(merge_nested(kept), kept)

    def test_printf_signs_and_general_numbers(self) -> None:
        self.assertEqual(printf("%+.3f", "v"), ("{:+.3}", "v"))
        self.assertEqual(printf("%g", "v"), ("{}", "crate::number::general(v, 6)"))
        self.assertEqual(printf("%.7g", "v"), ("{}", "crate::number::general(v, 7)"))
        # a sign on a padded or zero-filled integer is not translated
        self.assertIsNone(printf("%+5d", "v"))
        self.assertIsNone(printf("%+.2d", "v"))


if __name__ == "__main__":
    unittest.main()
