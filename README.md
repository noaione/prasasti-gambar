# prasasti-gambar

exiftool-like image metadata reader and writer in pure Rust, with a typed Python
package on top. behaviour follows ExifTool 13.64.

- `crates/prasasti-gambar`: the Rust library, see [its readme](crates/prasasti-gambar/README.md).
- `crates/prasasti-gambar-python`: the Python bindings, imported as `prasasti_gambar`.

## installation

```bash
pip install --index-url https://pypi.serik.at/simple/ prasasti-gambar
```

CPython 3.12+ (including free-threaded 3.14t and 3.15t).

## quickstart

```python
import prasasti_gambar

meta = prasasti_gambar.read_path("photo.jpg")
prasasti_gambar.rewrite_path("photo.jpg", "tagged.jpg", {"IFD0:Artist": "me"})
prasasti_gambar.strip_path("tagged.jpg", keep_icc="foreign")
```

more in [docs/metadata.md](docs/metadata.md).

## building from source

**prerequisites:** Rust 1.95+ and Python 3.12+.

```bash
uv venv .venv --python 3.12
uv pip install --python .venv maturin pytest

cd crates/prasasti-gambar-python
uv run --no-project --python ../../.venv maturin develop
uv run --no-project --python ../../.venv python -m pytest -q
```

the Rust tests read ExifTool's sample files:

```bash
git clone --depth 1 --branch 13.64 https://github.com/exiftool/exiftool sandbox/exiftool-13.64
cargo test -p prasasti-gambar
```

## license

MPL-2.0, see `LICENSE`.
