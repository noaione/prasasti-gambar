"""Tests for the prasasti_gambar.metadata API backed by prasasti-gambar."""

from __future__ import annotations

import io
import os
import struct
import subprocess
import sys
from pathlib import Path

import pytest

import prasasti_gambar
from prasasti_gambar import metadata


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
    """8x8 grey JPEG."""
    return bytes.fromhex(
        "ffd8ffe000104a46494600010100000100010000ffdb00c5000203030504050505050506050505060606060606060706"
        "0606060607070707070707070707070808080707070809090807080a090a080a09090a0b090b09090801050b0b100f10"
        "1310101313181318131e1d20201d1e201d2220221d20332f2a1c1c2a2f3325b32c222cb3252b2c1a1a2c2b3e2336233e"
        "59515159756b759a9ac3020508080d0b0d0b0c0c0b0f0c0c0c0f0f0e0c0c0e0f100c0f0c0f0c10100c0c0d0d0c0c100f"
        "0e0e0c0e0e0f0f0d11110d0f0f100f100f0e11110e706e709191c8ffc20011080008000803011100021101031102ffc4"
        "0026000100000000000000000000000000000000100100000000000000000000000000000000ffda000c030100020003"
        "000000001fffda00080101000102007fffda00080102000102007fffda00080103000102007fffda0008010100033f02"
        "7fffda0008010200033f027fffda0008010300033f027fffda0008010100033f217fffda0008010200033f217fffda00"
        "08010300033f217fffda0008010100033f107fffda0008010200033f107fffda0008010300033f107fffd9"
    )


def sample_jxl_codestream() -> bytes:
    """4x4 grey lossless JPEG XL codestream."""
    return bytes.fromhex("ff0a1800068080e246080201005800592002000963d2b1b0380e00029244731a10003905b0")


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
            "import sys, prasasti_gambar, prasasti_gambar.metadata; assert not {'PIL', 'numpy'} & set(sys.modules)",
        ],
        check=True,
    )
    assert result.returncode == 0


def test_read_jpeg_buffers_and_streams(tmp_path: Path) -> None:
    jpeg = prasasti_gambar.rewrite(
        sample_jpeg(),
        {"IFD0:Artist": "Ada Lovelace", "XMP:Title-fr": "Bonjour"},
    ).data

    for source in (jpeg, bytearray(jpeg), memoryview(jpeg), memoryview(bytearray(jpeg))):
        meta = prasasti_gambar.read(source)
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

    path_meta = prasasti_gambar.read_path(path)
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

    in_place_report = prasasti_gambar.rewrite_path(dst, dst, {"IFD0:Artist": None})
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
    xmp = prasasti_gambar.create_sidecar(
        {"XMP:Title": "Sidecar Title", "XMP:Creator": ["Alice"]},
        format=metadata.SidecarFormat.XMP,
        xmp_toolkit="prasasti-test",
    )
    assert xmp.changed is True
    assert b"prasasti-test" in xmp.data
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

    with pytest.raises(prasasti_gambar.UnsupportedFormatError):
        metadata.read(b"not an image at all")
    with pytest.raises(prasasti_gambar.UnsupportedTagError):
        metadata.rewrite(jpg, {"NoSuchTag12345": "x"})
    with pytest.raises(prasasti_gambar.InvalidTagValueError):
        metadata.rewrite(jpg, {"ICC_Profile": b"too-short"})
    with pytest.raises(prasasti_gambar.MetadataLimitError):
        metadata.read(
            metadata.rewrite(jpg, {"IFD0:Artist": "Ada"}).data,
            max_metadata_bytes=4,
        )
    with pytest.raises(prasasti_gambar.UnsafeRewriteError):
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
    assert prasasti_gambar.has_foreign_icc(metadata.read(plain)) is False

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
        assert prasasti_gambar.has_foreign_icc_path(p) is expected

    # Foreign ICC detection works cleanly on Metadata with options rejection check.
    with pytest.raises(TypeError):
        metadata.has_foreign_icc(metadata.read(plain), unknown_option=True)  # type: ignore[call-arg]
    with pytest.raises(TypeError):
        metadata.has_foreign_icc(metadata.read(plain), options=metadata.ReadOptions(), unknown_tags=True)


def test_strip_keeps_the_jpeg_hdr_ratio_image() -> None:
    ratio = b"HDR_RI ver=11~\x00\xff\xd8\xff\xd9"
    segment = b"\xff\xeb" + struct.pack(">H", len(ratio) + 2) + ratio
    plain = sample_jpeg()
    data = plain[:2] + segment + plain[2:]

    assert ratio in metadata.strip(data).data
    assert ratio not in metadata.strip(data, remove_gain_maps=True).data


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

    report_srgb = prasasti_gambar.strip_path(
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


def _synthetic_geo_db() -> bytes:
    lat_q = int((40.4010 + 90.0) / 180.0 * 0x10_0000 + 0.5) & 0x0F_FFFF
    lon_q = int((-3.7072 + 180.0) / 360.0 * 0x10_0000 + 0.5) & 0x0F_FFFF
    coord = ((lat_q << 20) | lon_q).to_bytes(5, "big")
    code = ((4 << 20) | (3 << 16) | (6 << 12)).to_bytes(4, "big")
    return b"".join([
        b"Geolocation1.03\t1\n# synthetic test > 1000\n",
        coord,
        code,
        b"\x00\x00\x00\x01",
        b"Acacias\n",
        b"\0\0\0\0\x01\nESSpain\n",
        b"\0\0\0\0\x02\nMadrid\n",
        b"\0\0\0\0\x03\nProvincia de Madrid\n",
        b"\0\0\0\0\x04\nEurope/Madrid\n",
        b"\0\0\0\0\x05\nOther\nPPLX Section of Populated Place\n",
        b"\0\0\0\0\0\n",
    ])


def test_filesystem_pseudo_tags_and_policies(tmp_path: Path) -> None:
    jpeg = sample_jpeg()
    src = tmp_path / "photo.jpg"
    src.write_bytes(jpeg)

    with pytest.raises(prasasti_gambar.UnsupportedTagError):
        metadata.rewrite(jpeg, {"System:FileModifyDate": "now"})

    meta_fs = metadata.read_path(src, filesystem_tags=True)
    assert meta_fs["System:FileName"].value == "photo.jpg"
    assert "System:FileModifyDate" in meta_fs

    # Edit System:FileModifyDate (ISO set, shift via add_items, and "now") + permissions on Unix.
    set_time = "2020:05:01 12:00:00+00:00"
    metadata.rewrite_path(src, src, {"System:FileModifyDate": set_time})
    shifted = metadata.EditPlan([metadata.Edit.add_items("System:FileModifyDate", "1:0:0 0:0:0")])
    metadata.rewrite_path(src, src, shifted)
    # 2021-05-01 12:00:00Z = 1619870400
    assert src.stat().st_mtime == pytest.approx(1_619_870_400.0, abs=1.0)

    metadata.rewrite_path(src, src, {"System:FileModifyDate": "now"})
    assert src.stat().st_mtime > 1_700_000_000.0

    if os.name == "posix":
        metadata.rewrite_path(
            src,
            src,
            {"System:FilePermissions": "rw-r-----", "IFD0:Artist": "Ada"},
            backup=True,
        )
        assert (src.stat().st_mode & 0o777) == 0o640
    else:
        metadata.rewrite_path(src, src, {"IFD0:Artist": "Ada"}, backup=True)

    backup = tmp_path / "photo.jpg_original"
    assert backup.read_bytes() == jpeg
    metadata.rewrite_path(src, src, {"IFD0:Artist": "Grace"}, backup=True)
    assert backup.read_bytes() == jpeg

    existing = tmp_path / "existing.jpg"
    existing.write_bytes(b"keep")
    with pytest.raises(FileExistsError):
        metadata.rewrite_path(src, existing, {"IFD0:Artist": "No"}, overwrite=False)
    with pytest.raises(FileExistsError):
        metadata.strip_path(src, existing, overwrite=False)

    if hasattr(os, "symlink"):
        link = tmp_path / "link.jpg"
        link.symlink_to(src)
        with pytest.raises(prasasti_gambar.UnsafeRewriteError):
            metadata.rewrite_path(link, link, {"IFD0:Artist": "Blocked"}, follow_symlinks=False)
        with pytest.raises(prasasti_gambar.UnsafeRewriteError):
            metadata.strip_path(link, link, follow_symlinks=False)

        metadata.rewrite_path(link, link, {"IFD0:Artist": "Followed"}, follow_symlinks=True)
        assert link.is_symlink()
        assert metadata.read_path(src)["Artist"].value == "Followed"


def test_selection_helpers_and_geolocation(tmp_path: Path) -> None:
    geo_db = tmp_path / "Geolocation.dat"
    geo_db.write_bytes(_synthetic_geo_db())

    edited = metadata.rewrite(
        sample_jpeg(),
        {
            "IPTC:City": "Old Town",
            "XMP:City": "New Town",
            "IFD0:Artist": "Ada",
            "GPS:GPSLatitude": [
                metadata.Rational(40, 1),
                metadata.Rational(24, 1),
                metadata.Rational(0, 1),
            ],
            "GPS:GPSLatitudeRef": "N",
            "GPS:GPSLongitude": [
                metadata.Rational(3, 1),
                metadata.Rational(42, 1),
                metadata.Rational(0, 1),
            ],
            "GPS:GPSLongitudeRef": "W",
        },
    ).data
    meta = metadata.read(edited, geolocation_database=geo_db)
    assert meta["GeolocationCity"].value == "Acacias"
    assert meta["City"].value == "New Town"

    iptc_city = metadata.TagSelector("City", location="IPTC")
    xmp_city = metadata.TagSelector("City", location="XMP-photoshop")
    assert meta[iptc_city].value == "Old Town"
    assert meta[xmp_city].value == "New Town"
    assert iptc_city.location == "IPTC"

    main_artist = metadata.TagSelector("Artist", document_path=[])
    assert main_artist.document_path == []
    assert meta[main_artist].value == "Ada"

    ifd0_tags = meta.select_group(metadata.MetadataGroup.IFD0)
    assert any(tag.name == "Artist" for tag in ifd0_tags)

    artist_tag = meta["IFD0:Artist"]
    assert artist_tag.id is not None
    assert [t.value for t in meta.select_by_id(artist_tag.id)] == ["Ada"]
    found_by_id = meta.get_by_id(artist_tag.id)
    assert found_by_id is not None
    assert found_by_id.value == "Ada"

    unique_cities = [t for t in meta.unique_tags() if t.name == "City"]
    assert len(unique_cities) == 1
    assert unique_cities[0].value == "New Town"


def test_batch_workflows(tmp_path: Path) -> None:
    geo_db = tmp_path / "Geolocation.dat"
    geo_db.write_bytes(_synthetic_geo_db())

    gps_jpeg = metadata.rewrite(
        sample_jpeg(),
        {
            "IFD0:Artist": "Ada",
            "GPS:GPSLatitude": [
                metadata.Rational(40, 1),
                metadata.Rational(24, 1),
                metadata.Rational(0, 1),
            ],
            "GPS:GPSLatitudeRef": "N",
            "GPS:GPSLongitude": [
                metadata.Rational(3, 1),
                metadata.Rational(42, 1),
                metadata.Rational(0, 1),
            ],
            "GPS:GPSLongitudeRef": "W",
        },
    ).data
    jpg_path = tmp_path / "gps.jpg"
    bmp_path = tmp_path / "image.bmp"
    missing_path = tmp_path / "missing.jpg"
    jpg_path.write_bytes(gps_jpeg)
    bmp_path.write_bytes(make_bmp_bytes())

    reads = prasasti_gambar.read_batch(
        [jpg_path, bmp_path, missing_path],
        geolocation_database=geo_db,
    )
    assert [r.ok for r in reads] == [True, True, False]
    assert reads[0].value is not None
    assert reads[0].value["GeolocationCity"].value == "Acacias"
    assert isinstance(reads[2].error, FileNotFoundError)

    jpg_out = tmp_path / "gps_out.jpg"
    bmp_out = tmp_path / "image_out.bmp"
    missing_out = tmp_path / "missing_out.jpg"
    rewrites = metadata.rewrite_batch(
        [(jpg_path, jpg_out), (bmp_path, bmp_out), (missing_path, missing_out)],
        {"IFD0:Artist": "Batch"},
    )
    assert [r.ok for r in rewrites] == [True, False, False]
    assert rewrites[0].value is not None and rewrites[0].value.changed
    assert isinstance(rewrites[1].error, prasasti_gambar.UnsafeRewriteError)
    assert isinstance(rewrites[2].error, FileNotFoundError)
    assert metadata.read_path(jpg_out)["Artist"].value == "Batch"

    strips = prasasti_gambar.strip_batch([jpg_out, bmp_path, missing_path])
    assert [r.ok for r in strips] == [True, False, False]
    assert metadata.read_path(jpg_out).get("Artist") is None


def test_writes_xp_and_extended_exif_tags() -> None:
    edited = metadata.rewrite(
        sample_jpeg(),
        {
            "XPTitle": "Manga Cover",
            "XPAuthor": "著者",
            "XPKeywords": "manga;cover",
            "ProcessingSoftware": "nao-manga-rls",
            "ImageTitle": "Volume 1",
            "AmbientTemperature": 22.5,
        },
    )
    assert edited.report.changed
    read_back = metadata.read(edited.data)
    assert read_back["IFD0:XPTitle"].display_value == "Manga Cover"
    assert read_back["IFD0:XPAuthor"].display_value == "著者"
    assert read_back["IFD0:XPKeywords"].display_value == "manga;cover"
    assert read_back["IFD0:ProcessingSoftware"].display_value == "nao-manga-rls"
    assert read_back["ExifIFD:ImageTitle"].display_value == "Volume 1"
    assert read_back["ExifIFD:AmbientTemperature"].display_value == "22.5 C"
