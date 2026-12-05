"""Tests for the jixelli.metadata API backed by metagambar."""

from __future__ import annotations

import io
import struct
import subprocess
import sys
from pathlib import Path

import pytest

import jixelli
from jixelli import metadata


def make_bmp_bytes(width: int = 2, height: int = 2) -> bytes:
    row_stride = ((width * 3 + 3) // 4) * 4
    pixel_size = row_stride * height
    file_size = 14 + 40 + pixel_size
    file_header = struct.pack("<2sIHHI", b"BM", file_size, 0, 0, 54)
    dib_header = struct.pack(
        "<IiiHHIIiiII",
        40,
        width,
        height,
        1,
        24,
        0,
        pixel_size,
        2835,
        2835,
        0,
        0,
    )
    return file_header + dib_header + (b"\x00" * pixel_size)


def sample_jpeg() -> bytes:
    pixels = bytes([128] * (8 * 8 * 3))
    return jixelli.encode_jpeg(pixels, 8, 8, quality=90)


def sample_jxl_codestream() -> bytes:
    pixels = bytes([128] * (4 * 4 * 3))
    return jixelli.encode_jxl(pixels, 4, 4, lossless=True)


def test_metadata_does_not_import_pillow_or_numpy() -> None:
    result = subprocess.run(
        [
            sys.executable,
            "-c",
            "import sys, jixelli, jixelli.metadata; assert 'PIL' not in sys.modules and 'numpy' not in sys.modules",
        ],
        check=True,
    )
    assert result.returncode == 0


def test_read_jpeg_buffers_and_streams(tmp_path: Path) -> None:
    jpeg = jixelli.rewrite_metadata(
        sample_jpeg(),
        {"IFD0:Artist": "Ada Lovelace", "XMP:Title-fr": "Bonjour"},
    ).data

    for source in (jpeg, bytearray(jpeg), memoryview(jpeg), memoryview(bytearray(jpeg))):
        meta = jixelli.read_metadata(source)
        artist = meta.get("IFD0:Artist")
        assert artist is not None
        assert artist.value == "Ada Lovelace"
        assert artist.display_value == "Ada Lovelace"
        assert artist.group == metadata.MetadataGroup.IFD0
        assert artist.family == "EXIF"
        assert artist.id_kind == "tiff"
        assert artist.id == 0x013B

    bio = io.BytesIO(jpeg)
    stream_meta = metadata.read(bio)
    assert stream_meta["Artist"].value == "Ada Lovelace"
    assert "XMP:Title-fr" in stream_meta
    assert stream_meta["XMP:Title-fr"].location == "XMP-dc"

    path = tmp_path / "sample.jpg"
    path.write_bytes(jpeg)
    with path.open("rb") as handle:
        handle_meta = metadata.read(handle)
    assert handle_meta.get(metadata.TagSelector.qualified("IFD0", "Artist")) is not None

    path_meta = jixelli.read_metadata_path(path)
    assert len(path_meta) == len(list(path_meta))
    assert path_meta["FileType"].value == "JPEG"
    assert next(tag.value for tag in path_meta.select("Artist")) == "Ada Lovelace"


def test_edit_builders_lists_copy_and_remove() -> None:
    src = sample_jpeg()
    res = metadata.rewrite(
        src,
        [
            metadata.Edit.set("IFD0:Artist", "Ada"),
            metadata.Edit.set("IPTC:Keywords", ["rust", "python"]),
            metadata.Edit.set("XMP:Rating", 5),
        ],
    )
    assert res.changed is True
    assert res.report.changed is True
    assert res.outcomes == [
        metadata.EditOutcome.APPLIED,
        metadata.EditOutcome.APPLIED,
        metadata.EditOutcome.APPLIED,
    ]
    assert bytes(res) == res.data
    assert len(res) == len(res.data)

    updated = metadata.rewrite(
        res.data,
        [
            metadata.Edit.add_items("IPTC:Keywords", ["exif"]),
            metadata.Edit.remove_items("IPTC:Keywords", ["rust"]),
            metadata.Edit.remove("Artist"),
        ],
    )
    meta = metadata.read(updated.data)
    assert meta.get("IFD0:Artist") is None
    keywords = meta.get("IPTC:Keywords")
    assert keywords is not None
    assert sorted(keywords.value) == ["exif", "python"]
    assert keywords.is_list is True

    # Edit.copy + EditPlan + Edit.clear_exif
    title_src = metadata.read(metadata.rewrite(src, {"IFD0:ImageDescription": "Copied text"}).data)["ImageDescription"]
    plan = metadata.EditPlan()
    plan.push(metadata.Edit.copy(title_src, "XMP:Description"))
    copied = metadata.rewrite(updated.data, plan)
    assert metadata.read(copied.data)["XMP:Description"].value == "Copied text"

    cleared = metadata.rewrite(copied.data, metadata.Edit.clear_exif())
    cleared_meta = metadata.read(cleared.data)
    assert cleared_meta.get("IFD0:ImageDescription") is None
    assert cleared_meta["XMP:Description"].value == "Copied text"


def test_rewrite_path_and_in_place_atomic(tmp_path: Path) -> None:
    src = tmp_path / "in.jpg"
    dst = tmp_path / "out.jpg"
    src.write_bytes(sample_jpeg())

    report = metadata.rewrite_path(src, dst, {"IFD0:Artist": "Grace Hopper"})
    assert report.changed is True
    assert metadata.read_path(dst)["Artist"].value == "Grace Hopper"

    in_place_report = jixelli.rewrite_metadata_path(dst, dst, {"IFD0:Artist": None})
    assert in_place_report.changed is True
    assert metadata.read_path(dst).get("IFD0:Artist") is None


def test_write_options_and_sidecars() -> None:
    xmp = jixelli.create_sidecar(
        {"XMP:Title": "Sidecar Title", "XMP:Creator": ["Alice"]},
        format=metadata.SidecarFormat.XMP,
        xmp_toolkit="jixelli-test",
    )
    assert xmp.changed is True
    assert b"jixelli-test" in xmp.data
    assert metadata.read(xmp.data)["Title"].value == "Sidecar Title"

    exif_sidecar = metadata.create_sidecar(
        {"IFD0:Artist": "Bob"},
        format="exif",
        new_exif_byte_order=metadata.MetadataByteOrder.LITTLE,
    )
    exif_meta = metadata.read(exif_sidecar.data)
    assert exif_meta["Artist"].value == "Bob"
    assert exif_meta["ExifByteOrder"].display_value.startswith("Little-endian")

    empty_sidecar = metadata.create_sidecar({"ICC_Profile": None}, format="icc")
    assert empty_sidecar.changed is False
    assert empty_sidecar.data == b""

    jxl_res = metadata.rewrite(
        sample_jxl_codestream(),
        {"IFD0:Artist": "JXL Author"},
        wrap_jxl_codestream=True,
    )
    assert jxl_res.changed is True
    assert metadata.read(jxl_res.data)["Artist"].value == "JXL Author"


def test_rational_and_selectors() -> None:
    r1 = metadata.Rational(1, 4)
    r2 = metadata.Rational(1, 4)
    assert r1 == r2
    assert hash(r1) == hash(r2)
    assert float(r1) == pytest.approx(0.25)
    assert r1.as_float() == pytest.approx(0.25)

    res = metadata.rewrite(sample_jpeg(), [("IFD0:XResolution", r1)])
    tag = metadata.read(res.data)["IFD0:XResolution"]
    assert tag.raw_value == r1

    sel = metadata.TagSelector.parse("IFD0:Artist")
    assert sel == metadata.TagSelector("Artist", "IFD0")
    assert sel.group == "IFD0"
    assert sel.name == "Artist"


def test_error_mapping_and_validation(tmp_path: Path) -> None:
    jpg = sample_jpeg()

    with pytest.raises(TypeError):
        metadata.read(jpg, unknown_option=True)  # type: ignore[call-arg]
    with pytest.raises(TypeError):
        metadata.read(jpg, options=metadata.ReadOptions(), unknown_tags=True)
    with pytest.raises(TypeError):
        metadata.read(tmp_path / "a.jpg")  # type: ignore[arg-type]
    with pytest.raises(TypeError):
        metadata.rewrite(jpg, {"Artist": True})

    txt_path = tmp_path / "text.txt"
    txt_path.write_text("hello")
    with txt_path.open("r", encoding="utf-8") as text_handle:
        with pytest.raises(TypeError):
            metadata.read(text_handle)  # type: ignore[arg-type]

    with pytest.raises(ValueError, match="IFD0"):
        metadata.TagSelector.parse("EXIF:Artist")
    with pytest.raises(ValueError):
        metadata.WriteOptions(iptc_time_offset_minutes=2000).rewrite(jpg, {"Artist": "Ada"})
    with pytest.raises(ValueError):
        metadata.ReadOptions(max_metadata_bytes=-1).read(jpg)
    with pytest.raises(FileNotFoundError):
        metadata.read_path(tmp_path / "missing.jpg")

    with pytest.raises(jixelli.UnsupportedFormatError):
        metadata.read(b"not an image at all")
    with pytest.raises(jixelli.UnsupportedTagError):
        metadata.rewrite(jpg, {"NoSuchTag12345": "x"})
    with pytest.raises(jixelli.InvalidTagValueError):
        metadata.rewrite(jpg, {"ICC_Profile": b"too-short"})
    with pytest.raises(jixelli.MetadataLimitError):
        metadata.read(
            metadata.rewrite(jpg, {"IFD0:Artist": "Ada"}).data,
            max_metadata_bytes=4,
        )
    with pytest.raises(jixelli.UnsafeRewriteError):
        metadata.rewrite(make_bmp_bytes(), {"Artist": "Ada"})
