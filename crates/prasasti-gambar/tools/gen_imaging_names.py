"""Generate XML field-name substitutions from pinned ExifTool CZI and LIF tables."""

from __future__ import annotations

import json
import re
import sys
from pathlib import Path


def main() -> None:
    root = Path(sys.argv[1])
    print("// Generated from ExifTool 13.64 by tools/gen_imaging_names.py.")
    for kind, module in (("CZI", "ZISRAW"), ("LIF", "LIF")):
        source = (root / f"{module}.pm").read_text()
        body = source.split("sub ShortenTagNames", 1)[1].split("return $_;", 1)[0]
        print(
            f"\n#[rustfmt::skip]\npub(super) const {kind}: &[(&str, &str, bool)] = &["
        )
        for line in body.splitlines():
            if not line.lstrip().startswith("s/"):
                continue
            match = re.fullmatch(r"\s*s/([^/]*)/([^/]*)/(g?);", line)
            assert match, line
            pattern, replacement, flags = match.groups()
            replacement = re.sub(r"\$(\d+)", r"${\1}", replacement)
            print(
                f"    ({json.dumps(pattern)}, {json.dumps(replacement)}, {'true' if flags else 'false'}),"
            )
        print("];")


if __name__ == "__main__":
    main()
