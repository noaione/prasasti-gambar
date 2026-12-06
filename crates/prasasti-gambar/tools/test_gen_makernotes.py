"""Checks for the maker-note generator's Perl translators.

Run from this folder: `python -m unittest test_gen_makernotes`.
"""

from __future__ import annotations

import unittest

from gen_makernotes import Generator, arithmetic, merge_nested, printf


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

    def test_print_hex_key_prints_unknown_values_in_hex(self) -> None:
        lookup = {"printconv": {"map": {"13": "C"}}}
        table = {
            "groups": {"0": "MakerNotes", "1": "Test"},
            "process_proc": "sub Image::ExifTool::ProcessBinaryData",
            "tags": {
                "0": [{"name": "Units", "printhex": "1", **lookup}],
                "1": [{"name": "Plain", **lookup}],
            },
        }
        # any vendor folder serves: the generator only reads its ports
        code = Generator(
            "ge",
            {"Image::ExifTool::Test::Main": table},
            ["Image::ExifTool::Test::Main"],
        ).generate()
        printed = [line.strip() for line in code.splitlines() if "let printed" in line]
        self.assertEqual(
            printed,
            [
                "let printed = label_hex(units(v), v);",
                "let printed = label(units(v), v);",
            ],
        )

    def test_counts_from_the_block_size_and_stored_members(self) -> None:
        table = {"groups": {"0": "MakerNotes", "1": "Test"}, "tags": {}}
        root = "Image::ExifTool::Test::Main"
        generator = Generator("ge", {root: table}, [root])
        # the reference's `$size` is the whole block, not what is left
        self.assertEqual(
            generator.count("$size-0x20", "32"), "r.len().saturating_sub(32)"
        )
        self.assertEqual(
            generator.count("3*$$self{PaletteColors}", "112"),
            "3 * cx.state.palette_colors as usize",
        )

    def test_canon_lens_counters_and_member_defaults(self) -> None:
        table = {
            "groups": {"0": "MakerNotes", "1": "Test"},
            "process_proc": "sub Image::ExifTool::ProcessBinaryData",
            "tags": {
                "0": [
                    {
                        "name": "Counter",
                        "format": "undef[3]",
                        "rawconv": {
                            "code": r'$val eq "\0\0\0" || $val eq "\xff\xff\xff" ? undef : $val'
                        },
                        "valueconv": {"code": r'unpack("N","\0$val")'},
                    }
                ],
                "3": [
                    {
                        "name": "Pupil",
                        "condition": "($$self{LensType} || 0) == 61182",
                    }
                ],
            },
        }
        root = "Image::ExifTool::Test::Main"
        code = Generator("ge", {root: table}, [root]).generate()
        self.assertIn("&& v != [0u8; 3]", code)
        self.assertIn("&& v != [0xffu8; 3]", code)
        self.assertIn(
            "let value = i64::from(u32::from_be_bytes([0, v[0], v[1], v[2]]));", code
        )
        # a missing member reads as 0, as the state's default does
        self.assertIn("cx.state.lens_type == 61182.0", code)


if __name__ == "__main__":
    unittest.main()
