"""Tests for the jixelli.metadata API backed by metagambar."""

from __future__ import annotations

import io
import os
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


def make_icc_profile(description: str | None) -> bytes:
    """Builds a minimal valid ICC profile with a ``desc`` (or fallback ``cprt``) tag."""
    header = bytearray(128)
    header[12:16] = b"mntr"
    header[16:20] = b"RGB "
    header[20:24] = b"XYZ "
    header[36:40] = b"acsp"
    if description is None:
        raw = b"None\x00"
        tag_id = b"cprt"
        tag = bytearray(b"text" + b"\x00\x00\x00\x00" + raw)
    else:
        raw = description.encode("ascii") + b"\x00"
        tag_id = b"desc"
        tag = bytearray(b"desc" + b"\x00\x00\x00\x00" + struct.pack(">I", len(raw)) + raw)
    while len(tag) % 4 != 0:
        tag.append(0)
    offset = 128 + 4 + 12
    total = offset + len(tag)
    header[0:4] = struct.pack(">I", total)
    table = struct.pack(">I", 1) + tag_id + struct.pack(">II", offset, len(tag))
    return bytes(header) + table + bytes(tag)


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


def test_in_place_edit_preserves_permissions_and_noop_identity(tmp_path: Path) -> None:
    path = tmp_path / "image.jpg"
    path.write_bytes(sample_jpeg())
    path.chmod(0o640)
    before = path.stat()

    report = metadata.rewrite_path(path, path, {"XMP:Title": None})
    assert report.changed is False
    after = path.stat()
    assert (after.st_ino, after.st_mtime_ns) == (before.st_ino, before.st_mtime_ns)

    report = metadata.rewrite_path(path, path, {"IFD0:Artist": "Grace Hopper"})
    assert report.changed is True
    if os.name != "nt":
        assert path.stat().st_mode & 0o777 == 0o640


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

    mie_sidecar = metadata.create_sidecar({"MIE:Title": "Mine"}, format=metadata.SidecarFormat.MIE)
    assert mie_sidecar.changed is True
    mie_meta = metadata.read(mie_sidecar.data)
    assert mie_meta["FileType"].value == "MIE"
    assert mie_meta["Title"].value == "Mine"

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


def test_clear_all_and_clear_except(tmp_path: Path) -> None:
    srgb = make_icc_profile("sRGB IEC61966-2.1")
    seeded = metadata.rewrite(
        sample_jpeg(),
        {
            "IFD0:Artist": "Ada Lovelace",
            "IFD0:Copyright": "1843",
            "XMP:Title": "Sketch Engine",
            "IPTC:City": "London",
            "ICC_Profile": srgb,
        },
    ).data

    # Clear all strips EXIF, XMP, IPTC, ICC, and JFIF.
    cleared = metadata.rewrite(seeded, [metadata.Edit.clear_all()])
    assert cleared.changed is True
    assert cleared.outcomes == [metadata.EditOutcome.APPLIED]
    after_clear = metadata.read(cleared.data)
    assert after_clear.get("Artist") is None
    assert after_clear.get("Title") is None
    assert after_clear.get("City") is None
    assert after_clear.get("ProfileDescription") is None

    # Idempotent on already-clean JPEG.
    cleared_again = metadata.rewrite(cleared.data, [metadata.Edit.clear_all()])
    assert cleared_again.changed is False
    assert cleared_again.outcomes == [metadata.EditOutcome.ABSENT]
    assert cleared_again.data == cleared.data

    # ClearExcept(["ICC_Profile"]) keeps ICC while removing everything else.
    kept_icc = metadata.rewrite(seeded, [metadata.Edit.clear_except("ICC_Profile")])
    assert kept_icc.changed is True
    after_icc = metadata.read(kept_icc.data)
    assert after_icc.get("Artist") is None
    assert after_icc.get("Title") is None
    assert after_icc["ProfileDescription"].value == "sRGB IEC61966-2.1"

    # ClearExcept with MetadataGroup.XMP and specific tag keeps both.
    kept_mix = metadata.rewrite(
        seeded,
        [metadata.Edit.clear_except([metadata.MetadataGroup.XMP, "Artist"])],
    )
    after_mix = metadata.read(kept_mix.data)
    assert after_mix["Artist"].value == "Ada Lovelace"
    assert after_mix["Title"].value == "Sketch Engine"
    assert after_mix.get("Copyright") is None
    assert after_mix.get("ProfileDescription") is None

    # {"All": None} shorthand clears everything as well.
    shorthand = metadata.rewrite(seeded, {"All": None})
    assert shorthand.changed is True
    assert metadata.read(shorthand.data).get("Artist") is None

    assert "clear_all" in repr(metadata.Edit.clear_all())
    assert "clear_except" in repr(metadata.Edit.clear_except(["ICC_Profile"]))

    # Invalid clear_except types raise TypeError.
    with pytest.raises(TypeError):
        metadata.Edit.clear_except(123)  # type: ignore[arg-type]
    with pytest.raises(TypeError):
        metadata.Edit.clear_except(b"ICC_Profile")  # type: ignore[arg-type]


def test_has_foreign_icc_rules(tmp_path: Path) -> None:
    plain = sample_jpeg()
    assert metadata.has_foreign_icc(plain) is False
    assert jixelli.has_foreign_icc(metadata.read(plain)) is False

    for desc, expected in [
        ("sRGB IEC61966-2.1", False),
        ("srgb-v4", False),
        ("Gra_D65_Rel_SRG", False),
        ("Gra_D65_Abs_SRG", False),
        ("Gra_D65_Rel_Lin", True),
        ("Gra_0.3456_Rel_SRG", True),
        ("Display P3", True),
        ("Dot Gain 15%", True),
        (None, True),
    ]:
        jpg = metadata.rewrite(plain, {"ICC_Profile": make_icc_profile(desc)}).data
        assert metadata.has_foreign_icc(jpg) is expected
        assert metadata.has_foreign_icc(metadata.read(jpg)) is expected
        assert metadata.has_foreign_icc(io.BytesIO(jpg)) is expected

        p = tmp_path / "img.jpg"
        p.write_bytes(jpg)
        assert jixelli.has_foreign_icc_path(p) is expected

    # Foreign ICC detection works cleanly on Metadata with options rejection check.
    with pytest.raises(TypeError):
        metadata.has_foreign_icc(metadata.read(plain), unknown_option=True)  # type: ignore[call-arg]
    with pytest.raises(TypeError):
        metadata.has_foreign_icc(metadata.read(plain), options=metadata.ReadOptions(), unknown_tags=True)


def test_strip_and_strip_path(tmp_path: Path) -> None:
    srgb_jpg = metadata.rewrite(
        sample_jpeg(),
        {"IFD0:Artist": "Ada", "ICC_Profile": make_icc_profile("sRGB IEC61966-2.1")},
    ).data
    p3_jpg = metadata.rewrite(
        sample_jpeg(),
        {"IFD0:Artist": "Ada", "ICC_Profile": make_icc_profile("Display P3")},
    ).data

    # In-memory strip with keep_icc="foreign".
    res_srgb = metadata.strip(srgb_jpg, keep_icc=metadata.KeepIcc.FOREIGN)
    assert res_srgb.changed is True
    assert metadata.read(res_srgb.data).get("Artist") is None
    assert metadata.read(res_srgb.data).get("ProfileDescription") is None

    res_p3 = metadata.strip(io.BytesIO(p3_jpg), keep_icc="foreign")
    assert res_p3.changed is True
    assert metadata.read(res_p3.data).get("Artist") is None
    assert metadata.read(res_p3.data)["ProfileDescription"].value == "Display P3"

    # keep_icc=True keeps sRGB too; keep=["Artist"] retains extra tags.
    kept_both = metadata.strip(srgb_jpg, keep_icc=True, keep="Artist")
    meta_both = metadata.read(kept_both.data)
    assert meta_both["Artist"].value == "Ada"
    assert meta_both["ProfileDescription"].value == "sRGB IEC61966-2.1"

    # On-disk in-place strip with preserve_timestamps=True.
    srgb_path = tmp_path / "srgb.jpg"
    p3_path = tmp_path / "p3.jpg"
    srgb_path.write_bytes(srgb_jpg)
    p3_path.write_bytes(p3_jpg)
    old_ts = (1_600_000_000.0, 1_600_000_123.0)
    os.utime(srgb_path, old_ts)
    os.utime(p3_path, old_ts)

    report_srgb = jixelli.strip_metadata_path(
        srgb_path,
        keep_icc="foreign",
        preserve_timestamps=True,
    )
    report_p3 = metadata.strip_path(
        p3_path,
        keep_icc=metadata.KeepIcc.FOREIGN,
        preserve_timestamps=True,
    )
    assert report_srgb.changed is True
    assert report_p3.changed is True
    assert metadata.read_path(srgb_path).get("ProfileDescription") is None
    assert metadata.read_path(p3_path)["ProfileDescription"].value == "Display P3"
    assert srgb_path.stat().st_mtime == pytest.approx(old_ts[1], abs=1.0)
    assert p3_path.stat().st_mtime == pytest.approx(old_ts[1], abs=1.0)

    # rewrite_path(..., preserve_timestamps=True) also preserves mtime.
    out_path = tmp_path / "out.jpg"
    metadata.rewrite_path(
        p3_path,
        out_path,
        {"IFD0:Artist": "Babbage"},
        preserve_timestamps=True,
    )
    assert out_path.stat().st_mtime == pytest.approx(old_ts[1], abs=1.0)
    assert metadata.read_path(out_path)["Artist"].value == "Babbage"

    with pytest.raises(ValueError):
        metadata.strip(srgb_jpg, keep_icc="bogus")
    with pytest.raises(TypeError):
        metadata.strip(srgb_jpg, keep_icc=123)  # type: ignore[arg-type]
