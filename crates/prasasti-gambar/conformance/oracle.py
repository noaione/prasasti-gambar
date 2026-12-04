from __future__ import annotations

import hashlib
import json
import os
import re
import shutil
import subprocess
import zlib
from pathlib import Path
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from collections.abc import Sequence

VERSION = "13.64"
REPO = Path(__file__).resolve().parents[3]
DOCS = REPO / "crates/metagambar/docs"
REFERENCE = REPO / f"sandbox/exiftool-{VERSION}"
CORPUS = REPO / "sandbox/exiftool-raw-collection"
PROFILES = {
    "default": (),
    "grouped-display": ("-a", "-G0:1:2:3:4:5:6:7:8:9", "-s"),
    "grouped-numeric": ("-a", "-G0:1:2:3:4:5:6:7:8:9", "-s", "-n"),
    "jpeg-duplicates-display": ("-a", "-G0:1:4", "-s"),
    "jpeg-duplicates-numeric": ("-a", "-G0:1:4", "-s", "-n"),
    "jpeg-grouped-display": ("-a", "-G0:1", "-s"),
    "jpeg-unstructured-display": ("-a", "-G0:1", "-s"),
    "jpeg-unstructured-numeric": ("-a", "-G0:1", "-s", "-n"),
    "jpeg-flat-numeric": ("-a", "-G0:1", "-s", "-n"),
    "jpeg-grouped-numeric": ("-a", "-G0:1", "-s", "-n"),
    "xisf-structured-display": ("-a", "-G0:1", "-s"),
    "xisf-structured-numeric": ("-a", "-G0:1", "-s", "-n"),
}


class ReferenceError(Exception):
    """The reference could not produce a usable observation."""


class JsonObject(list[tuple[str, object]]):
    """JSON object pairs, including order and duplicate keys."""


def digest(path: Path) -> dict[str, int | str]:
    with path.open("rb") as stream:
        checksum = hashlib.file_digest(stream, "sha256").hexdigest()
    return {"bytes": path.stat().st_size, "sha256": checksum}


def _flif_int(data: bytes, at: int) -> tuple[int, int]:
    value = 0
    while True:
        byte = data[at]
        at += 1
        value = value * 128 | byte & 127
        if byte < 128:
            return value, at


def _inflated(data: bytes) -> bytes:
    """PNG and FLIF with their deflated metadata inflated, else unchanged.

    metagambar's pure-Rust deflate does not give the reference's zlib bytes;
    the maintainer accepts that drift, so outputs compare the inflated content.
    """
    if data.startswith(b"\x89PNG\r\n\x1a\n"):
        out, at = bytearray(data[:8]), 8
        while at + 8 <= len(data):
            size = int.from_bytes(data[at : at + 4], "big")
            kind, body = data[at + 4 : at + 8], data[at + 8 : at + 8 + size]
            try:
                if kind in (b"iCCP", b"zTXt"):
                    split = body.index(b"\0") + 2
                    body = body[:split] + zlib.decompress(body[split:])
                elif kind == b"iTXt" and body[body.index(b"\0") + 1] == 1:
                    split = (
                        body.index(b"\0", body.index(b"\0", body.index(b"\0") + 3) + 1)
                        + 1
                    )
                    body = body[:split] + zlib.decompress(body[split:])
            except (ValueError, IndexError, zlib.error):
                pass
            out += kind + len(body).to_bytes(4, "big") + body
            at += 12 + size
        return bytes(out + data[at:])
    if data.startswith(b"FLIF") and len(data) > 6:
        try:
            at = _flif_int(data, _flif_int(data, 6)[1])[1]
            if data[4] > ord("H"):
                at = _flif_int(data, at)[1]
            out = bytearray(data[:at])
            while data[at] >= 32:
                kind = data[at : at + 4]
                size, start = _flif_int(data, at + 4)
                body = zlib.decompress(data[start : start + size], -15)
                out += kind + len(body).to_bytes(8, "big") + body
                at = start + size
            return bytes(out + data[at:])
        except (IndexError, zlib.error):
            return data
    return data


def output_digest(path: Path) -> dict[str, int | str]:
    data = _inflated(path.read_bytes())
    return {"bytes": len(data), "sha256": hashlib.sha256(data).hexdigest()}


def write_json(path: Path, value: object) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(
        json.dumps(value, ensure_ascii=False, indent=2) + "\n", encoding="utf-8"
    )


def decode_tags(payload: bytes) -> list[list[object]]:
    documents = json.loads(payload, object_pairs_hook=JsonObject)
    if (
        not isinstance(documents, list)
        or len(documents) != 1
        or not isinstance(documents[0], JsonObject)
    ):
        raise ReferenceError("expected one JSON document from ExifTool")
    return [
        [key, encode_value(value)] for key, value in documents[0] if key != "SourceFile"
    ]


def encode_value(value: object) -> object:
    if isinstance(value, JsonObject):
        return {"fields": [[key, encode_value(item)] for key, item in value]}
    if isinstance(value, list):
        return [encode_value(item) for item in value]
    return value


def diagnostics(result: subprocess.CompletedProcess[bytes]) -> list[str]:
    return result.stderr.decode("utf-8").splitlines()


def write_outcome(result: subprocess.CompletedProcess[bytes]) -> str:
    summary = result.stdout.decode("utf-8")
    if result.returncode == 0:
        outcomes = re.findall(
            r"^\s*1 image files (created|updated|unchanged)$", summary, re.MULTILINE
        )
        if len(outcomes) == 1:
            return outcomes[0]
    if result.returncode == 1 and "files weren't updated due to errors" in summary:
        return "rejected"
    raise ReferenceError(
        f"unexpected ExifTool write result ({result.returncode}): {summary.strip()}"
    )


class Oracle:
    def __init__(self, root: Path, *, timezone: str = "UTC") -> None:
        self.root = root.resolve()
        perl = shutil.which("perl")
        self.executable = self.root / "exiftool"
        if perl is None or not self.executable.is_file():
            raise ReferenceError(f"reference requires Perl and {self.executable}")
        self.perl = perl
        self.env = {**os.environ, "LC_ALL": "C", "TZ": timezone}
        self.env.pop("PERL5OPT", None)
        local_perl = REPO / "sandbox/metagambar-perl/lib/perl5"
        if local_perl.is_dir():
            self.env.setdefault("PERL5LIB", str(local_perl))
        result = self.cli(("-ver",), self.root)
        version = result.stdout.decode("utf-8").strip()
        if result.returncode != 0 or version != VERSION:
            raise ReferenceError(
                f"expected ExifTool {VERSION}, got {version or diagnostics(result)}"
            )

    def run(
        self, args: Sequence[str | Path], cwd: Path, *, stable_hash: bool = False
    ) -> subprocess.CompletedProcess[bytes]:
        env = self.env
        if stable_hash:
            env = {**env, "PERL_HASH_SEED": "0", "PERL_PERTURB_KEYS": "0"}
        try:
            return subprocess.run(
                [self.perl, "-I", self.root / "lib", *args],
                cwd=cwd,
                env=env,
                capture_output=True,
                timeout=120,
                check=False,
            )
        except (OSError, subprocess.TimeoutExpired) as exc:
            raise ReferenceError(str(exc)) from exc

    def cli(
        self, args: Sequence[str], cwd: Path, *, stable_hash: bool = False
    ) -> subprocess.CompletedProcess[bytes]:
        return self.run(
            (self.executable, "-config", "", *args), cwd, stable_hash=stable_hash
        )

    def read(
        self, profile: str, args: Sequence[str], cwd: Path
    ) -> tuple[dict[str, object], dict[str, object]]:
        xisf = profile.startswith("xisf-structured-")
        if profile == "binary":
            command = ("-b", *args)
        else:
            if profile == "jpeg-flat-numeric":
                struct = ()
            elif profile.startswith("jpeg-unstructured-"):
                struct = ("-api", "StructFormat=JSONQ")
            elif xisf:
                # XISF image data is both a scalar and an attribute container.
                struct = ("-api", "Struct=2", "-api", "StructFormat=JSONQ")
            else:
                struct = ("-struct", "-api", "StructFormat=JSONQ")
            command = ("-j", *struct, "--System:all", *PROFILES[profile], *args)
        result = self.cli(command, cwd, stable_hash=xisf)
        evidence = {"args": command, "exit_code": result.returncode}
        observation: dict[str, object] = {"diagnostics": diagnostics(result)}
        if profile == "binary":
            if result.returncode != 0:
                raise ReferenceError(f"binary capture failed: {diagnostics(result)}")
            observation["outcome"] = "read"
            observation["binary"] = {
                "bytes": len(result.stdout),
                "sha256": hashlib.sha256(result.stdout).hexdigest(),
            }
        else:
            tags = decode_tags(result.stdout)
            if result.returncode == 0:
                observation["outcome"] = "read"
            elif result.returncode == 1 and any(
                isinstance(key, str) and key.rsplit(":", 1)[-1] == "Error"
                for key, _ in tags
            ):
                observation["outcome"] = "rejected"
            else:
                raise ReferenceError(
                    f"unexpected ExifTool read result ({result.returncode}): {diagnostics(result)}"
                )
            observation["tags"] = tags
        return observation, evidence
