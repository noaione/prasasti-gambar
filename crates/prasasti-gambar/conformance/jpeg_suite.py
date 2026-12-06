from __future__ import annotations

import argparse
import hashlib
import json
import os
import shutil
import subprocess
import sys
from dataclasses import dataclass
from pathlib import Path
from tempfile import TemporaryDirectory
from typing import TYPE_CHECKING, Any

from inventory import reference_environment
from oracle import (
    CORPUS,
    REFERENCE,
    REPO,
    VERSION,
    Oracle,
    ReferenceError,
    digest,
    output_digest,
    write_json,
)
from run import RESULTS, SCHEMA_VERSION, Case, capture_case, compare, prepare, tsv

if TYPE_CHECKING:
    from collections.abc import Iterator, Sequence

GROUPED = ("File:", "EXIF:", "JFIF:", "Composite:")
TEST_DATA = "crates/metagambar/tests/data"
LOCAL_FIXTURES = {
    f"{TEST_DATA}/adjustments.onp": {
        "sha256": "66140e59ab03ed1321c8a646fdcaa061687ea623b3b25676f0ccc54a69c9e0bd",
        "bytes": "345",
    },
    f"{TEST_DATA}/settings.cos": {
        "sha256": "95ad870b5352dfb8a34effd4afae3269bda304ffcb8dfeefd312ae9867355cff",
        "bytes": "3280",
    },
    f"{TEST_DATA}/settings.newer": {
        "sha256": "95ad870b5352dfb8a34effd4afae3269bda304ffcb8dfeefd312ae9867355cff",
        "bytes": "3280",
    },
    f"{TEST_DATA}/adjustments.nka": {
        "sha256": "a3392d9329f263d5f4f20cd5550267d82a97e4201dc70f17c8a50fdab46adc3c",
        "bytes": "127",
    },
    f"{TEST_DATA}/microscopy.lif": {
        "sha256": "5875ed2be2eaebe4077017eb940b60db8a762766a8a02512548a1f468d349c2e",
        "bytes": "565",
    },
    f"{TEST_DATA}/picture-sequence.msf3": {
        "sha256": "68922faec1045426f7928d22a702c759da855710df285bb2e619579e726c5432",
        "bytes": "1068",
    },
    f"{TEST_DATA}/thermal.fff": {
        "sha256": "2a6731b1e7836bca8a183be613b18c797c18765f2d458d296913c8968217300f",
        "bytes": "2661",
    },
    f"{TEST_DATA}/thermal.seq": {
        "sha256": "b61172a0910cff489b7dda001e4d63626878fd311d8694c66d8cc6b24010c6d0",
        "bytes": "352",
    },
    f"{TEST_DATA}/synthetic.acr": {
        "sha256": "8821cba1ad38b3c79852a1dd646b90f92d35e97bc803bdfae66430ee3fa4717c",
        "bytes": "212",
    },
    f"{TEST_DATA}/implicit-le.dcm": {
        "sha256": "52e608f0b68e97cdaf596db266104e2bd10d0481cbb74f9de369123a98c725a4",
        "bytes": "236",
    },
    f"{TEST_DATA}/explicit-be.dcm": {
        "sha256": "dda6d6419a82ec8cb3a38876ae522da0a7dc8e2747b22a5ae765bb696a849f35",
        "bytes": "242",
    },
    f"{TEST_DATA}/deflated.dcm": {
        "sha256": "747b4627fa71dcec466c352a112fe3332fe0e90f89d08f1bd4082d6382d227fb",
        "bytes": "281",
    },
}
DEFERRED: tuple[str, ...] = ()
# the IFD0 thumbnail the reference rebuilds as a TIFF, and the maker-note
# and lens composites, are not built yet
DNG_DEFERRED = (
    "Composite:FocalLength35efl",
    *(
        f"Composite:{name}"
        for name in (
            "AdvancedSceneMode",
            "BlueBalance",
            "CFAPattern",
            "CircleOfConfusion",
            "ConditionalFEC",
            "DOF",
            "DriveMode",
            "FOV",
            "Flash",
            "FlashType",
            "HyperfocalDistance",
            "ISO",
            "Lens",
            "Lens35efl",
            "LensID",
            "LightValue",
            "RedBalance",
            "RedEyeReduction",
            "ScaleFactor35efl",
            "ShootingMode",
            "ShutterCurtainHack",
            "WB_RGGBLevels",
        )
    ),
)
# CR3 movie structure stays with the paused camera work: the movie header,
# timed track metadata, the PRVW preview, mdat and the QuickTime composites
CR3_DEFERRED = (
    *DNG_DEFERRED,
    *(f"{group}:Track{number}:" for group in ("QuickTime", "MakerNotes", "File") for number in range(1, 5)),
    "Composite:AvgBitrate",
    "Composite:Rotation",
    # Canon maker-note coverage for newer bodies (EOS M50): AFInfo2, the
    # creative filters, CanonCustom2 functions, string trims and prints;
    # not the CR3 container, see deferred work
    "EXIF:ExifIFD:LensInfo",
    "MakerNotes:Canon:AFAreaHeights",
    "MakerNotes:Canon:AFAreaMode",
    "MakerNotes:Canon:AFAreaWidths",
    "MakerNotes:Canon:AFAreaXPositions",
    "MakerNotes:Canon:AFAreaYPositions",
    "MakerNotes:Canon:AFImageHeight",
    "MakerNotes:Canon:AFImageWidth",
    "MakerNotes:Canon:AFPointsInFocus",
    "MakerNotes:Canon:AFPointsSelected",
    "MakerNotes:Canon:AmbienceSelection",
    "MakerNotes:Canon:BatteryType",
    "MakerNotes:Canon:CanonImageHeight",
    "MakerNotes:Canon:CanonImageWidth",
    "MakerNotes:Canon:FisheyeFilter",
    "MakerNotes:Canon:GrainyBWFilter",
    "MakerNotes:Canon:ImageUniqueID",
    "MakerNotes:Canon:MiniatureFilter",
    "MakerNotes:Canon:MiniatureFilterOrientation",
    "MakerNotes:Canon:MiniatureFilterParameter",
    "MakerNotes:Canon:MiniatureFilterPosition",
    "MakerNotes:Canon:NumAFPoints",
    "MakerNotes:Canon:PaintingFilter",
    "MakerNotes:Canon:PictureStylePC",
    "MakerNotes:Canon:PictureStyleUserDef",
    "MakerNotes:Canon:SoftFocusFilter",
    "MakerNotes:Canon:TimeZone",
    "MakerNotes:Canon:ToyCameraFilter",
    "MakerNotes:Canon:ValidAFPoints",
    "MakerNotes:Canon:WatercolorFilter",
    "MakerNotes:CanonCustom:CustomControls",
    "MakerNotes:CanonCustom:ISOExpansion",
    "MakerNotes:CanonCustom:RetractLensOnPowerOff",
    "MakerNotes:CanonCustom:SafetyShift",
    "MakerNotes:CanonCustom:ShutterReleaseWithoutLens",
    *(
        f"QuickTime:{name}"
        for name in (
            "MovieHeaderVersion",
            "CreateDate",
            "ModifyDate",
            "TimeScale",
            "Duration",
            "PreferredRate",
            "PreferredVolume",
            "MatrixStructure",
            "PreviewTime",
            "PreviewDuration",
            "PosterTime",
            "SelectionTime",
            "SelectionDuration",
            "CurrentTime",
            "NextTrackID",
            "PreviewImage",
            "MediaDataSize",
            "MediaDataOffset",
        )
    ),
)
# camera RAW files with upstream fixtures
RAW_FIXTURES = (
    "CanonRaw.cr2",
    "Nikon.nef",
    "PhaseOne.iiq",
    "Panasonic.rw2",
    "FujiFilm.raf",
    "Minolta.mrw",
    "KyoceraRaw.raw",
    "CanonRaw.crw",
)
# Most MakerNote composites are not built yet, so IPTC cases compare only
# the composites derived from IPTC, plus EXIF's SubSec ones on readback
IRB = (
    "File:",
    "IPTC:",
    "Photoshop:",
    "ExifTool:Warning",
    "Composite:DateTimeCreated",
    "Composite:DigitalCreationDateTime",
    "Composite:DateTimeOriginal",
)
# ExifTool.jpg's second comment and its IPTC2 come from segments that are
# not read yet, and its IPTC3 sits in trailers behind a Vivo trailer that the
# reference finds by scanning
TRAILER_IPTC = (*DEFERRED, "IPTC:IPTC2:", "IPTC:IPTC3:")
IRB_READBACK = (*IRB, "EXIF:", "JFIF:", "Composite:SubSec")
IRB_DEFAULT = (
    "Keywords",
    "Urgency",
    "DateCreated",
    "XResolution",
    "ResolutionUnit",
    "IPTCDigest",
    "CurrentIPTCDigest",
    "PhotoshopQuality",
    "Warning",
)
# one sample per vendor folder in src/makernotes
MAKER_NOTE_SAMPLES = (
    "Canon.jpg",
    "Casio.jpg",
    "Casio2.jpg",
    "JVC.jpg",
    "FujiFilm.jpg",
    "Sanyo.jpg",
    "Ricoh.jpg",
    "Motorola.jpg",
    "GE.jpg",
    "FLIR.jpg",
    "Apple.jpg",
    "Panasonic.jpg",
    "Olympus.jpg",
    "Olympus2.jpg",
    "OlympusE1.jpg",
    "Sigma.jpg",
    "Kodak.jpg",
    "Minolta.jpg",
    "Pentax.jpg",
    "Nikon.jpg",
    "NikonD2Hs.jpg",
    "NikonD70.jpg",
    "Sony.jpg",
)
BARE = "Writer.jpg"
GPS = "GPS.jpg"
COMBINED = "ExifTool.jpg"
GPS_DEFAULT = (
    "FileType",
    "FileTypeExtension",
    "MIMEType",
    "ExifByteOrder",
    "ImageDescription",
    "Orientation",
    "Artist",
    "ExifVersion",
    "DateTimeOriginal",
    "FNumber",
    "ColorSpace",
    "GPSVersionID",
    "GPSLatitudeRef",
    "GPSLongitudeRef",
    "GPSTimeStamp",
    "ThumbnailOffset",
    "ThumbnailLength",
    "ThumbnailImage",
    "ImageWidth",
    "ImageHeight",
    "EncodingProcess",
    "BitsPerSample",
    "YCbCrSubSampling",
    "Aperture",
    "ImageSize",
    "Megapixels",
    "ShutterSpeed",
    "GPSLatitude",
    "GPSLongitude",
    "GPSPosition",
)
COMBINED_DEFAULT = (
    "FileType",
    "ExifByteOrder",
    "Orientation",
    "Software",
    "Artist",
    "FNumber",
    "ExifVersion",
    "CreateDate",
    "ComponentsConfiguration",
    "MeteringMode",
    "FocalLength",
    "ExifImageWidth",
    "ExifImageHeight",
    "ThumbnailImage",
    "ImageWidth",
    "ImageHeight",
    "EncodingProcess",
    "BitsPerSample",
    "YCbCrSubSampling",
    "ImageSize",
)


@dataclass
class Scenario:
    case: Case
    include: tuple[str, ...] = GROUPED
    exclude: tuple[str, ...] = DEFERRED
    edits: Sequence[dict[str, Any]] = ()
    binary: dict[str, str] | None = None
    deferred_diagnostics: tuple[str, ...] = ()
    backup: bool = False
    timezone: str = "UTC"


def raw_id(filename: str) -> str:
    """A RAW fixture's case name: its stem, with the extension when another
    fixture shares the stem."""
    stem = Path(filename).stem
    shared = [raw for raw in RAW_FIXTURES if Path(raw).stem == stem]
    suffix = f"-{Path(filename).suffix[1:]}" if shared.index(filename) else ""
    return f"{stem}{suffix}".lower()


def file_kind(filename: str) -> tuple[str, str]:
    """The extension and detected file type of a fixture."""
    if filename == "JXL.jxl":
        return ("JXL", "JXL Codestream")
    if filename == "XMP.xml":
        return ("XML", "XMP")
    suffix = filename.rsplit(".", 1)[-1].lower()
    return {
        "xmp": ("XMP", "XMP"),
        "svg": ("SVG", "SVG"),
        "inx": ("INX", "INX"),
        "xml": ("XML", "XML"),
        "tif": ("TIF", "TIFF"),
        "dng": ("DNG", "DNG"),
        "cr2": ("CR2", "CR2"),
        "nef": ("NEF", "NEF"),
        "rw2": ("RW2", "RW2"),
        "raf": ("RAF", "RAF"),
        "mrw": ("MRW", "MRW"),
        "raw": ("RAW", "RAW"),
        "x3f": ("X3F", "X3F"),
        "crw": ("CRW", "CRW"),
        "cr3": ("CR3", "CR3"),
        "iiq": ("IIQ", "IIQ"),
        "btf": ("BTF", "BTF"),
        "webp": ("WEBP", "Extended WEBP"),
        "png": ("PNG", "PNG"),
        "gif": ("GIF", "GIF"),
        "ppm": ("PPM", "PPM"),
        "flif": ("FLIF", "FLIF"),
        "psd": ("PSD", "PSD"),
        "mie": ("MIE", "MIE"),
        "indd": ("INDD", "INDD"),
        "eps": ("EPS", "EPS"),
        "pdf": ("PDF", "PDF"),
        "bmp": ("BMP", "BMP"),
        "ico": ("ICO", "ICO"),
        "pcx": ("PCX", "PCX"),
        "bpg": ("BPG", "BPG"),
        "pgf": ("PGF", "PGF"),
        "hdr": ("HDR", "HDR"),
        "exr": ("EXR", "EXR"),
        "xcf": ("XCF", "XCF"),
        "dpx": ("DPX", "DPX"),
        "miff": ("MIFF", "MIFF"),
        "xisf": ("XISF", "XISF"),
        "wpg": ("WPG", "WPG"),
        "psp": ("PSP", "PSP"),
        "pcd": ("PCD", "PCD"),
        "pmp": ("PMP", "PMP"),
        "pict": ("PICT", "PICT"),
        "ppt": ("PPT", "PPT"),
        "jp2": ("JP2", "JP2"),
        "j2c": ("J2C", "J2C"),
        "jxl": ("JXL", "JXL"),
        "heic": ("HEIC", "HEIF"),
        "avif": ("AVIF", "MIF3"),
        "msf3": ("MSF3", "AVIF"),
        "acr": ("ACR", "ACR"),
        "dcm": ("DCM", "DICOM"),
        "fits": ("FITS", "FITS"),
        "itc": ("ITC", "ITC"),
        "czi": ("CZI", "CZI"),
        "lif": ("LIF", "LIF"),
        "nka": ("NKA", "NKA"),
        "mrc": ("MRC", "MRC"),
        "cos": ("COS", "COS"),
        "newer": ("NEWER", "XML"),
        "onp": ("ONP", "ONP"),
        "pfm": ("PFM", "PFM"),
        "fpf": ("FPF", "FPF"),
        "vrd": ("VRD", "VRD"),
        "seq": ("SEQ", "SEQ"),
        "dr4": ("DR4", "DR4"),
        "lfp": ("LFP", "LFP"),
    }.get(suffix, ("JPG", "JPEG"))


def scenario_read(
    case_id: str,
    filename: str,
    profile: str,
    *,
    include: tuple[str, ...] = GROUPED,
    exclude: tuple[str, ...] = DEFERRED,
    selector: dict[str, str] | None = None,
    deferred_diagnostics: tuple[str, ...] = (),
    metadata: str = "JPEG/EXIF",
    unknown_tags: bool = False,
) -> Scenario:
    args = [filename]
    if unknown_tags:
        args.insert(0, "-u")
    if selector is not None:
        tag = selector["name"]
        group = selector.get("group")
        if group == "IFD1":
            tag = f"{group}:{tag}"
        args.insert(0, f"-{tag}")
        if tag == "XML":
            args.insert(0, "-a")
    extension, kind = file_kind(filename)
    case: Case = {
        "id": case_id,
        "extension": extension,
        "format": kind,
        "metadata": metadata,
        "operation": "read",
        "profile": profile,
        "expected": "read",
        "fixtures": [f"t/images/{filename}"],
        "args": args,
    }
    if unknown_tags:
        case["unknown_tags"] = True
    return Scenario(
        case,
        include,
        exclude,
        binary=selector,
        deferred_diagnostics=deferred_diagnostics,
    )


def scenario_edit(
    case_id: str,
    filename: str,
    reference_args: Sequence[str],
    edits: Sequence[dict[str, Any]],
    *,
    expected: str = "updated",
    source: str | None = None,
    metadata: str = "JPEG/EXIF",
    extra: Sequence[str] = (),
    include: tuple[str, ...] | None = None,
    exclude: tuple[str, ...] = DEFERRED,
    readback_profile: str = "jpeg-grouped-numeric",
    setup: Sequence[str] = (),
    timezone: str = "UTC",
) -> Scenario:
    fixtures = [f"t/images/{filename}", *(f"t/images/{name}" for name in extra)]
    args = ["-overwrite_original"]
    if source is not None:
        fixtures.append(f"t/images/{source}")
        args = ["-tagsFromFile", source]
    return Scenario(
        {
            "id": case_id,
            "extension": file_kind(filename)[0],
            "format": file_kind(filename)[1],
            "metadata": metadata,
            "operation": "write",
            "profile": case_id,
            "expected": expected,
            "fixtures": fixtures,
            "args": [*args, *reference_args, filename],
            "target": filename,
            "readback_profile": readback_profile,
            **({"setup": list(setup)} if setup else {}),
        },
        include=include or (IRB_READBACK if metadata != "JPEG/EXIF" else GROUPED),
        exclude=exclude,
        edits=edits,
        backup=source is not None,
        timezone=timezone,
    )


def iptc_edit(
    case_id: str,
    filename: str,
    reference_args: Sequence[str],
    edits: Sequence[dict[str, Any]],
    **kwargs: Any,
) -> Scenario:
    return scenario_edit(case_id, filename, reference_args, edits, metadata="Photoshop/IPTC", **kwargs)


def icc_edit(
    case_id: str,
    filename: str,
    reference_args: Sequence[str],
    edits: Sequence[dict[str, Any]],
    **kwargs: Any,
) -> Scenario:
    readback = ("File:", "ICC_Profile:", "ExifTool:Warning")
    return scenario_edit(
        case_id,
        filename,
        reference_args,
        edits,
        metadata="ICC_Profile",
        include=readback,
        **kwargs,
    )


def trailer_edit(
    case_id: str,
    filename: str,
    reference_args: Sequence[str],
    edits: Sequence[dict[str, Any]],
    **kwargs: Any,
) -> Scenario:
    readback = (
        "File:",
        "EXIF:",
        "XMP:",
        "IPTC:",
        "AFCP:",
        "FotoStation:",
        "PhotoMechanic:",
        "ExifTool:Warning",
    )
    return scenario_edit(
        case_id,
        filename,
        reference_args,
        edits,
        metadata="JPEG trailers",
        include=readback,
        **kwargs,
    )


def tiff_edit(
    case_id: str,
    filename: str,
    reference_args: Sequence[str],
    edits: Sequence[dict[str, Any]],
    **kwargs: Any,
) -> Scenario:
    return scenario_edit(
        case_id,
        filename,
        reference_args,
        edits,
        metadata="TIFF",
        include=TIFF_READ,
        **kwargs,
    )


WEBP_READ = (
    "File:",
    "RIFF:",
    "EXIF:",
    "XMP:",
    "ICC_Profile:",
    "Composite:",
    "ExifTool:Warning",
)


PNG_READ = (
    "File:",
    "PNG:",
    "EXIF:",
    "XMP:",
    "IPTC:",
    "ICC_Profile:",
    "Photoshop:",
    "Composite:",
    "ExifTool:Warning",
)


GIF_READ = ("File:", "GIF:", "XMP:", "ICC_Profile:", "Composite:", "ExifTool:Warning")


NETPBM_READ = ("File:", "Composite:", "ExifTool:Warning")


RASTER_READ = (
    "File:",
    "ICC_Profile:",
    "EXIF:",
    "XMP:",
    "PNG:",
    "Radiance:",
    "OpenEXR:",
    "GIMP:",
    "MIFF:",
    "PSP:",
    "PhotoCD:",
    "FlashPix:",
    "MakerNotes:Sony:",
    "ExifTool:Make",
    "ExifTool:Model",
    "XML:",
    "IPTC:",
    "Photoshop:",
    "Composite:",
    "ExifTool:Warning",
)
RASTER_FIXTURES = (
    "BMP.bmp",
    "ICO.ico",
    "PCX.pcx",
    "BPG.bpg",
    "PGF.pgf",
    "Radiance.hdr",
    "OpenEXR.exr",
    "GIMP.xcf",
    "DPX.dpx",
    "MIFF.miff",
    "XISF.xisf",
    "WPG.wpg",
    "PSP.psp",
    "PhotoCD.pcd",
    "Sony.pmp",
    "PICT.pict",
    "FlashPix.ppt",
)
FLIF_READ = ("File:", "EXIF:", "XMP:", "ICC_Profile:", "Composite:", "ExifTool:Warning")
PSD_READ = (
    "File:",
    "Photoshop:",
    "EXIF:",
    "XMP:",
    "IPTC:",
    "ICC_Profile:",
    "PhotoMechanic:",
    "Composite:",
    "ExifTool:Warning",
)


JP2_READ = (
    "File:",
    "Jpeg2000:",
    "EXIF:",
    "IPTC:",
    "XMP:",
    "ICC_Profile:",
    "Composite:",
    "ExifTool:Warning",
)


HEIF_READ = (
    "File:",
    "QuickTime:",
    "EXIF:",
    "XMP:",
    "ICC_Profile:",
    "Composite:",
    "ExifTool:Warning",
)


def heif_edit(
    case_id: str,
    filename: str,
    reference_args: Sequence[str],
    edits: Sequence[dict[str, Any]],
    **kwargs: Any,
) -> Scenario:
    return scenario_edit(
        case_id,
        filename,
        reference_args,
        edits,
        metadata="HEIF",
        include=HEIF_READ,
        **kwargs,
    )


def jp2_edit(
    case_id: str,
    reference_args: Sequence[str],
    edits: Sequence[dict[str, Any]],
    **kwargs: Any,
) -> Scenario:
    return scenario_edit(
        case_id,
        "Jpeg2000.jp2",
        reference_args,
        edits,
        metadata="JP2",
        include=JP2_READ,
        **kwargs,
    )


def gif_edit(
    case_id: str,
    reference_args: Sequence[str],
    edits: Sequence[dict[str, Any]],
    **kwargs: Any,
) -> Scenario:
    return scenario_edit(
        case_id,
        "GIF.gif",
        reference_args,
        edits,
        metadata="GIF",
        include=GIF_READ,
        **kwargs,
    )


def png_edit(
    case_id: str,
    reference_args: Sequence[str],
    edits: Sequence[dict[str, Any]],
    **kwargs: Any,
) -> Scenario:
    return scenario_edit(
        case_id,
        "PNG.png",
        reference_args,
        edits,
        metadata="PNG",
        include=PNG_READ,
        **kwargs,
    )


def webp_edit(
    case_id: str,
    reference_args: Sequence[str],
    edits: Sequence[dict[str, Any]],
    **kwargs: Any,
) -> Scenario:
    scenario = scenario_edit(
        case_id,
        "RIFF.webp",
        reference_args,
        edits,
        metadata="WebP",
        include=WEBP_READ,
        **kwargs,
    )
    scenario.exclude = DEFERRED
    return scenario


def xmp_edit(
    case_id: str,
    filename: str,
    reference_args: Sequence[str],
    edits: Sequence[dict[str, Any]],
    **kwargs: Any,
) -> Scenario:
    readback = ("File:", "XMP:", "ExifTool:Warning")
    return scenario_edit(
        case_id,
        filename,
        reference_args,
        edits,
        metadata="XMP",
        include=readback,
        **kwargs,
    )


# the PLUS print conversions need reader coverage that is still open (see the
# handoff)
SIDECARS = tuple(
    (stem, mode)
    for stem in ("XMP", "XMP2", "XMP3", "XMP4", "XMP5", "XMP6", "XMP7", "XMP8", "XMP9")
    for mode in ("numeric", "display")
)
SIDECARS += (("PLUS", "numeric"), ("PLUS", "display"))

TIFF_READ = (
    "File:",
    "EXIF:",
    "GeoTiff:",
    "IPTC:",
    "ICC_Profile:",
    "XMP:",
    "Photoshop:",
    "Composite:ImageSize",
    "Composite:Megapixels",
    "ExifTool:Warning",
)

# longer than one JPEG segment, so the reference moves it to extended XMP
LONG_TEXT = "extended " * 8000

ICC_FILE = "ICC_Profile.icc"


def set_tag(name: str, value: Any, group: str | None = None) -> dict[str, Any]:
    return {"edit": "set", "name": name, "value": value, "group": group}


def remove_tag(name: str, group: str | None = None) -> dict[str, Any]:
    return {"edit": "remove", "name": name, "group": group}


def add_items(name: str, value: Any, group: str | None = None) -> dict[str, Any]:
    return {"edit": "add", "name": name, "value": value, "group": group}


def remove_items(name: str, value: Any, group: str | None = None) -> dict[str, Any]:
    return {"edit": "delete", "name": name, "value": value, "group": group}


def structure(fields: dict[str, Any]) -> dict[str, Any]:
    """An XMP structure value, fields in order."""
    return {"fields": [[key, value] for key, value in fields.items()]}


EMBED_ICC = (
    [f"-ICC_Profile<={ICC_FILE}"],
    [set_tag("ICC_Profile", {"file": ICC_FILE})],
)


# writable still-image carriers: fixture, metadata label, readback tags, exclusions,
# the families the reference writes there, and those the fixture already holds
CARRIERS: tuple[
    tuple[
        str,
        str,
        str,
        tuple[str, ...],
        tuple[str, ...],
        tuple[str, ...],
        tuple[str, ...],
    ],
    ...,
] = (
    (
        "png",
        "PNG.png",
        "PNG",
        PNG_READ,
        DEFERRED,
        ("exif", "xmp", "iptc", "icc"),
        ("xmp",),
    ),
    (
        "webp",
        "RIFF.webp",
        "WebP",
        WEBP_READ,
        DEFERRED,
        ("exif", "xmp", "icc"),
        ("exif", "xmp"),
    ),
    ("gif", "GIF.gif", "GIF", GIF_READ, DEFERRED, ("xmp", "icc"), ("xmp", "icc")),
    (
        "jp2",
        "Jpeg2000.jp2",
        "JP2",
        JP2_READ,
        DEFERRED,
        ("exif", "xmp", "iptc", "icc"),
        ("exif",),
    ),
    ("heic", "QuickTime.heic", "HEIF", HEIF_READ, DEFERRED, ("exif", "xmp"), ()),
    (
        "avif",
        "Mini.avif",
        "HEIF",
        HEIF_READ,
        DEFERRED,
        ("exif", "xmp", "icc"),
        ("exif", "xmp", "icc"),
    ),
    (
        "flif",
        "FLIF.flif",
        "FLIF",
        FLIF_READ,
        DEFERRED,
        ("exif", "xmp", "icc"),
        ("exif", "xmp", "icc"),
    ),
    (
        "psd",
        "Photoshop.psd",
        "PSD",
        PSD_READ,
        DEFERRED,
        ("exif", "xmp", "iptc", "icc"),
        ("exif", "xmp", "iptc", "icc"),
    ),
    (
        "dng",
        "DNG.dng",
        "DNG",
        ("File:", "EXIF:IFD0:Artist", "XMP:", "IPTC:", "ICC_Profile:"),
        (),
        ("exif", "xmp", "iptc", "icc"),
        ("exif", "xmp"),
    ),
    (
        "cr2",
        "CanonRaw.cr2",
        "CR2",
        ("File:", "EXIF:IFD0:Artist", "XMP:", "IPTC:", "ICC_Profile:"),
        (),
        ("exif", "xmp", "iptc", "icc"),
        (),
    ),
    (
        "mrw",
        "Minolta.mrw",
        "MRW",
        ("File:", "EXIF:IFD0:Artist", "XMP:", "IPTC:", "ICC_Profile:"),
        (),
        ("exif", "xmp", "iptc", "icc"),
        (),
    ),
)

# per family: arguments that add it, remove all of it, set it, and delete what the setup added
Step = tuple[list[str], list[dict[str, Any]]]
FAMILIES: dict[str, tuple[list[str], list[str], Step, Step]] = {
    "exif": (
        ["-IFD0:Artist=Setup"],
        ["-EXIF:All="],
        (["-IFD0:Artist=Matrix"], [set_tag("Artist", "Matrix", "IFD0")]),
        (["-EXIF:All="], [{"edit": "clear"}]),
    ),
    "xmp": (
        ["-XMP:Title=Setup"],
        ["-XMP:All="],
        (["-XMP:Title=Matrix"], [set_tag("Title", "Matrix", "XMP")]),
        (["-XMP:Title="], [remove_tag("Title", "XMP")]),
    ),
    "iptc": (
        ["-IPTC:City=Setup"],
        ["-IPTC:All="],
        (["-IPTC:City=Matrix"], [set_tag("City", "Matrix", "IPTC")]),
        (["-IPTC:City="], [remove_tag("City", "IPTC")]),
    ),
    "icc": (
        [f"-ICC_Profile<={ICC_FILE}"],
        ["-ICC_Profile="],
        EMBED_ICC,
        (["-ICC_Profile="], [remove_tag("ICC_Profile")]),
    ),
}


# the reference embeds a JP2 colour profile but never removes one, and keeps a
# SlimHEIF profile unless it is deleted
MATRIX_EXPECTED = {
    "matrix-jp2-icc-delete": "unchanged",
    "matrix-avif-icc-replace": "unchanged",
}

# the XMP property each fixture already holds, for deletes without setup
HELD_XMP = {
    "PNG.png": "Creator",
    "RIFF.webp": "Subject",
    "GIF.gif": "Title",
    "Mini.avif": "Subject",
    "FLIF.flif": "Creator",
    "Photoshop.psd": "Title",
    "DNG.dng": "Firmware",
}


# the IPTC dataset each fixture already holds, for deletes without setup
HELD_IPTC = {"Photoshop.psd": "ObjectName"}


def carrier_matrix() -> list[Scenario]:
    """Create, replace and delete each family on each writable carrier, plus a no-op."""
    cases = []
    for name, fixture, label, include, exclude, families, present in CARRIERS:
        for family in families:
            add, strip, change, delete = FAMILIES[family]
            if name in ("dng", "cr2", "mrw") and family == "exif":
                # The image IFDs are mandatory. Exercise the writable Artist field.
                strip = ["-IFD0:Artist="]
                delete = (strip, [remove_tag("Artist", "IFD0")])
            held = family in present
            if held and family == "xmp":
                tag = HELD_XMP[fixture]
                delete = ([f"-XMP:{tag}="], [remove_tag(tag, "XMP")])
            if held and family == "iptc":
                tag = HELD_IPTC[fixture]
                delete = ([f"-IPTC:{tag}="], [remove_tag(tag, "IPTC")])
            for operation, setup, (args, edits) in (
                ("create", strip if held else [], change),
                ("replace", [] if held else add, change),
                ("delete", [] if held else add, delete),
            ):
                case_id = f"matrix-{name}-{family}-{operation}"
                scenario = scenario_edit(
                    case_id,
                    fixture,
                    args,
                    edits,
                    expected=MATRIX_EXPECTED.get(case_id, "updated"),
                    metadata=label,
                    include=include,
                    extra=[ICC_FILE] if family == "icc" else (),
                    setup=setup,
                )
                scenario.exclude = exclude
                cases.append(scenario)
        if name == "heic":
            scenario = scenario_edit(
                "matrix-heic-icc-create",
                fixture,
                *EMBED_ICC,
                metadata=label,
                include=include,
                extra=[ICC_FILE],
                expected="unchanged",
            )
            scenario.exclude = exclude
            cases.append(scenario)
        # none of the fixtures holds IPTC, so deleting a City is a no-op everywhere
        scenario = scenario_edit(
            f"matrix-{name}-noop",
            fixture,
            ["-IPTC:City="],
            [remove_tag("City", "IPTC")],
            metadata=label,
            include=include,
            expected="unchanged",
        )
        scenario.exclude = exclude
        cases.append(scenario)
    cases.extend(jxl_matrix())
    return cases


def jxl_matrix() -> list[Scenario]:
    """Boxed JXL: the setup wraps the bare upstream codestream with the other family first."""
    wrap = {"exif": ["-m", "-XMP:Title=Setup"], "xmp": ["-m", "-IFD0:Artist=Setup"]}
    cases = []
    for family in ("exif", "xmp"):
        add, _, change, delete = FAMILIES[family]
        for operation, setup, (args, edits) in (
            ("create", wrap[family], change),
            ("replace", ["-m", *add], change),
            ("delete", ["-m", *add], delete),
        ):
            cases.append(
                scenario_edit(
                    f"matrix-jxl-{family}-{operation}",
                    "JXL.jxl",
                    args,
                    edits,
                    metadata="JXL",
                    include=JP2_READ,
                    setup=setup,
                )
            )
    cases.append(
        scenario_edit(
            "matrix-jxl-icc-create",
            "JXL.jxl",
            *EMBED_ICC,
            metadata="JXL",
            include=JP2_READ,
            extra=[ICC_FILE],
            setup=wrap["exif"],
            expected="unchanged",
        )
    )
    return cases


def scenarios() -> list[Scenario]:
    latitude = [37, 25, {"rational": [96, 5]}]
    longitude = [122, 5, {"rational": [12, 5]}]
    date = "2026:01:02 03:04:05"
    return [
        *msf3_cases(),
        *dicom_cases(),
        *flir_cases(),
        *imaging_xml_cases(),
        *onp_cases(),
        *[
            scenario_read(
                f"fpf-{mode}",
                "FLIR.fpf",
                f"jpeg-grouped-{mode}",
                include=("File:", "FLIR:", "Composite:"),
                exclude=(),
                metadata="FPF",
            )
            for mode in ("numeric", "display")
        ],
        *[
            scenario_read(
                f"canon-{kind}-{mode}",
                f"CanonVRD.{kind}",
                f"jpeg-grouped-{mode}",
                include=("File:", "CanonVRD:", "XMP"),
                exclude=(),
                metadata=kind.upper(),
            )
            for kind in ("vrd", "dr4")
            for mode in ("numeric", "display")
        ],
        # FLIR FFF records joined from APP1 segments
        *[
            scenario_read(
                f"flir-app1-{mode}",
                "FLIR.jpg",
                f"jpeg-grouped-{mode}",
                include=("File:", "APP1:", "Composite:"),
                exclude=(),
            )
            for mode in ("numeric", "display")
        ],
        scenario_read(
            "flir-app1-raw-thermal-image",
            "FLIR.jpg",
            "binary",
            selector={"name": "RawThermalImage", "group": "FLIR"},
        ),
        scenario_read(
            "flir-app1-embedded-image",
            "FLIR.jpg",
            "binary",
            selector={"name": "EmbeddedImage", "group": "FLIR"},
        ),
        scenario_edit(
            "fpf-write-refused",
            "FLIR.fpf",
            ["-XMP:Title=Thermal"],
            [set_tag("Title", "Thermal", "XMP")],
            expected="rejected",
            metadata="FPF",
        ),
        *[
            scenario_read(
                f"lfp-{mode}",
                "Lytro.lfp",
                f"jpeg-grouped-{mode}",
                include=("File:", "Lytro:", "Composite:"),
                exclude=(),
                metadata="LFP",
            )
            for mode in ("numeric", "display")
        ],
        scenario_read(
            "lfp-json",
            "Lytro.lfp",
            "binary",
            selector={"name": "JSONMetadata", "group": "Lytro"},
            metadata="LFP",
        ),
        scenario_edit(
            "lfp-write-refused",
            "Lytro.lfp",
            ["-XMP:Title=Light Field"],
            [set_tag("Title", "Light Field", "XMP")],
            expected="rejected",
            metadata="LFP",
        ),
        scenario_read(
            "itc-artwork",
            "ITC.itc",
            "binary",
            selector={"name": "ImageData", "group": "ITC"},
            metadata="ITC",
        ),
        *[
            scenario_read(
                f"{name}-{mode}",
                filename,
                f"jpeg-duplicates-{mode}" if name == "fits" else f"jpeg-grouped-{mode}",
                include=("File:", "FITS:", "ITC:", "Composite:"),
                exclude=(),
                metadata=name.upper(),
            )
            for name, filename in (("fits", "FITS.fits"), ("pfm", "PFM.pfm"), ("itc", "ITC.itc"), ("mrc", "MRC.mrc"))
            for mode in ("numeric", "display")
        ],
        *[
            scenario_edit(
                f"{name}-write-refused",
                filename,
                ["-XMP:Title=Image"],
                [set_tag("Title", "Image", "XMP")],
                expected="rejected",
                metadata=name.upper(),
            )
            for name, filename in (("fits", "FITS.fits"), ("pfm", "PFM.pfm"), ("itc", "ITC.itc"), ("mrc", "MRC.mrc"))
        ],
        scenario_read(
            "jpeg-bare-default",
            BARE,
            "default",
            include=(),
            exclude=("ExifToolVersion",),
        ),
        scenario_read(
            "jpeg-exiftool-default-selected",
            COMBINED,
            "default",
            include=COMBINED_DEFAULT,
        ),
        scenario_read("jpeg-gps-default-selected", GPS, "default", include=GPS_DEFAULT),
        scenario_read("jpeg-gps-numeric", GPS, "jpeg-grouped-numeric"),
        scenario_read("jpeg-gps-display", GPS, "jpeg-grouped-display"),
        *[
            scenario_read(
                f"dng-{mode}",
                "DNG.dng",
                f"jpeg-grouped-{mode}",
                include=(*GROUPED, "MakerNotes:"),
                exclude=DNG_DEFERRED,
            )
            for mode in ("numeric", "display")
        ],
        *[
            scenario_read(
                f"raw-{raw_id(raw)}-{mode}",
                raw,
                f"jpeg-grouped-{mode}",
                include=(*GROUPED, "MakerNotes:"),
                exclude=DNG_DEFERRED,
            )
            for raw in RAW_FIXTURES
            for mode in ("numeric", "display")
        ],
        scenario_edit(
            "cr2-artist",
            "CanonRaw.cr2",
            ["-IFD0:Artist=Ada"],
            [set_tag("Artist", "Ada", "IFD0")],
            include=("EXIF:IFD0:Artist",),
        ),
        scenario_edit(
            "dng-artist",
            "DNG.dng",
            ["-IFD0:Artist=Ada"],
            [set_tag("Artist", "Ada", "IFD0")],
            include=("EXIF:IFD0:Artist",),
        ),
        scenario_read(
            "jpeg-canon-numeric",
            "Canon.jpg",
            "jpeg-grouped-numeric",
            include=("File:", "EXIF:"),
        ),
        *[
            scenario_read(
                f"makernotes-{Path(sample).stem.lower()}-{mode}",
                sample,
                f"jpeg-grouped-{mode}",
                include=("MakerNotes:",),
            )
            for sample in MAKER_NOTE_SAMPLES
            for mode in ("numeric", "display")
        ],
        scenario_read(
            "makernotes-olympuse1-preview",
            "OlympusE1.jpg",
            "binary",
            selector={"name": "PreviewImage", "group": "MakerNotes"},
        ),
        *[
            scenario_read(
                f"raw-{Path(sample).stem.lower()}-thumbnail-tiff",
                sample,
                "binary",
                selector={"name": "ThumbnailTIFF"},
            )
            for sample in ("DNG.dng", "PhaseOne.iiq")
        ],
        *[
            scenario_read(
                f"raw-canonraw-cr3-{mode}",
                "CanonRaw.cr3",
                f"jpeg-grouped-{mode}",
                include=(*GROUPED, "MakerNotes:", "QuickTime:", "XMP:"),
                exclude=CR3_DEFERRED,
            )
            for mode in ("numeric", "display")
        ],
        *[
            scenario_read(
                f"raw-{Path(sample).stem.lower()}-x3f-{mode}",
                sample,
                f"jpeg-grouped-{mode}",
                include=(*GROUPED, "SigmaRaw:", "MakerNotes:"),
                exclude=DNG_DEFERRED,
            )
            for sample in ("Sigma.x3f", "SigmaDP2.x3f")
            for mode in ("numeric", "display")
        ],
        *[
            scenario_read(
                f"raw-sigmadp2-x3f-{tag.lower()}",
                "SigmaDP2.x3f",
                "binary",
                selector={"name": tag, "group": "SigmaRaw"},
                # The name also requests the dummy preview in the Sigma MakerNote.
                deferred_diagnostics=("Warning: [minor] PreviewImage is not a valid JPEG image - SigmaDP2.x3f",)
                if tag == "PreviewImage"
                else (),
            )
            for tag in ("JpgFromRaw", "PreviewImage")
        ],
        scenario_read(
            "raw-canonraw-crw-xmp",
            "CanonRaw.crw",
            "jpeg-grouped-display",
            include=("XMP:",),
        ),
        scenario_read(
            "raw-fujifilm-preview",
            "FujiFilm.raf",
            "binary",
            selector={"name": "PreviewImage", "group": "File"},
        ),
        scenario_read(
            "raw-nikon-preview",
            "Nikon.nef",
            "binary",
            selector={"name": "PreviewImage", "group": "MakerNotes"},
        ),
        scenario_read(
            "makernotes-nikond70-preview",
            "NikonD70.jpg",
            "binary",
            selector={"name": "PreviewImage", "group": "MakerNotes"},
        ),
        scenario_read(
            "jpeg-app0-thumbnail",
            COMBINED,
            "binary",
            selector={"name": "ThumbnailImage", "group": "JFXX"},
            deferred_diagnostics=("Warning: IPTCDigest is not current. XMP may be out of sync - ExifTool.jpg",),
        ),
        *[
            scenario_read(
                f"sidecar-{name.lower()}-{mode}",
                f"XMP.{name}",
                f"jpeg-grouped-{mode}",
                include=include,
                metadata=f"{name.upper()} carrier",
            )
            for name, include in (
                (
                    "svg",
                    (
                        "File:",
                        "SVG:",
                        "XMP:",
                        "JUMBF:SVG-c2pa:JUMBF",
                        "JUMBF:JSON:",
                        "ExifTool:Warning",
                    ),
                ),
                ("inx", ("File:", "XMP:", "ExifTool:Warning")),
                ("xml", ("File:", "XMP:XMP-rdf:", "Composite:", "ExifTool:Warning")),
            )
            for mode in ("numeric", "display")
        ],
        *(
            scenario_read(
                f"jpeg-irb-{stem.lower()}-{mode}",
                f"{stem}.jpg",
                f"jpeg-grouped-{mode}",
                include=IRB,
                exclude=TRAILER_IPTC,
                metadata="Photoshop/IPTC",
            )
            for stem in ("IPTC", "GPS", "ExifTool", "MWG", "PhotoMechanic")
            for mode in ("numeric", "display")
        ),
        *(
            scenario_read(
                f"jpeg-xmp-{stem.lower()}-{mode}",
                f"{stem}.jpg",
                f"jpeg-grouped-{mode}",
                include=("XMP:", "ExifTool:Warning"),
                exclude=DEFERRED,
                metadata="XMP",
            )
            for stem in (
                "XMP",
                "ExifTool",
                "ExtendedXMP",
                "MWG",
                "PhotoMechanic",
            )
            for mode in ("numeric", "display")
        ),
        *(
            scenario_read(
                f"jpeg-xmp-google-{mode}",
                "Google.jpg",
                f"jpeg-grouped-{mode}",
                include=("XMP:", "Composite:", "ExifTool:Warning"),
                exclude=(*DEFERRED, "ExifTool:Warning"),
                metadata="XMP",
            )
            for mode in ("numeric", "display")
        ),
        *(
            scenario_read(
                f"jpeg-trailer-{stem.lower()}-{mode}",
                f"{stem}.jpg",
                f"jpeg-grouped-{mode}",
                include=(
                    "IPTC:",
                    "AFCP:",
                    "FotoStation:",
                    "PhotoMechanic:",
                    "ExifTool:Warning",
                ),
                metadata="JPEG trailers",
            )
            for stem in ("AFCP", "FotoStation", "PhotoMechanic")
            for mode in ("numeric", "display")
        ),
        scenario_read(
            "jpeg-trailer-google",
            "Google.jpg",
            "jpeg-flat-numeric",
            include=("Trailer:Google:", "ExifTool:Warning"),
            metadata="JPEG Google trailer",
        ),
        scenario_read(
            "jpeg-trailer-vivo",
            "ExifTool.jpg",
            "jpeg-grouped-numeric",
            include=("Trailer:Vivo:",),
            metadata="JPEG Vivo trailer",
        ),
        scenario_read(
            "jpeg-trailer-compound",
            "ExifTool.jpg",
            "jpeg-grouped-numeric",
            include=(
                "MakerNotes:Samsung:",
                "PhotoMechanic:",
                "FotoStation:",
                "AFCP:",
                "IPTC:IPTC2:",
                "IPTC:IPTC3:",
            ),
            metadata="JPEG compound trailers",
        ),
        *(
            scenario_read(
                f"tiff-{Path(name).stem.lower()}-{mode}",
                name,
                f"jpeg-grouped-{mode}",
                include=TIFF_READ,
                metadata="TIFF",
            )
            for name in ("ExifTool.tif", "GeoTiff.tif", "BigTIFF.btf")
            for mode in ("numeric", "display")
        ),
        *(
            scenario_read(
                f"jpeg-mpf-exiftool-{mode}",
                "ExifTool.jpg",
                f"jpeg-grouped-{mode}",
                include=("MPF:", "ExifTool:Warning"),
                # the fixture is cut short before its MPF images
                exclude=("MPF:MPImage2:PreviewImage",),
                metadata="MPF",
            )
            for mode in ("numeric", "display")
        ),
        # the IPTC segment comes after the MPF index, so growing it moves the
        # MPF images; these offsets point past the file and stay as they are.
        # The reference adds the IPTC to the MIE trailer's Meta group too
        iptc_edit(
            "jpeg-mpf-exiftool-iptc",
            "ExifTool.jpg",
            ["-IPTC:Keywords=grown and longer"],
            [set_tag("Keywords", "grown and longer", "IPTC")],
            include=("MPF:", "IPTC:", "Trailer:", "ExifTool:Warning"),
            exclude=(*DEFERRED, "MPF:MPImage2:PreviewImage"),
        ),
        # EXIF, ICC and XMP edits reach the MIE trailer's Meta group too: the
        # reference creates the blocks it lacks there
        scenario_edit(
            "jpeg-mie-meta-blocks",
            "ExifTool.jpg",
            ["-IFD0:Artist=x", "-XMP:Title=y", *EMBED_ICC[0]],
            [
                set_tag("Artist", "x", "IFD0"),
                set_tag("Title", "y", "XMP"),
                *EMBED_ICC[1],
            ],
            include=("MPF:", "Trailer:", "ExifTool:Warning"),
            exclude=(*DEFERRED, "MPF:MPImage2:PreviewImage"),
            extra=[ICC_FILE],
        ),
        # a directory left with only mandatory tags at their defaults goes,
        # and IFD0 with it once nothing else is left
        scenario_edit(
            "exif-delete-leaves-mandatory",
            BARE,
            ["-ExposureTime=", "-GPSLatitude=", "-GPSLatitudeRef="],
            [
                remove_tag("ExposureTime"),
                remove_tag("GPSLatitude"),
                remove_tag("GPSLatitudeRef"),
            ],
            include=("EXIF:",),
            setup=[
                "-Artist=a",
                "-ExposureTime=0.01",
                "-GPSLatitude=1",
                "-GPSLatitudeRef=N",
            ],
        ),
        scenario_edit(
            "exif-delete-leaves-nothing",
            BARE,
            ["-Artist=", "-ExposureTime="],
            [remove_tag("Artist"), remove_tag("ExposureTime")],
            include=("EXIF:",),
            setup=["-Artist=a", "-ExposureTime=0.01"],
        ),
        # a name without a group reaches every writable copy: EXIF or IPTC
        # create it, an existing XMP tag is edited too
        scenario_edit(
            "shared-name-edits-xmp",
            BARE,
            ["-Artist=new", "-Orientation#=3"],
            [set_tag("Artist", "new"), set_tag("Orientation", 3)],
            include=("EXIF:", "XMP:"),
            setup=["-XMP-tiff:Artist=old", "-XMP-tiff:Orientation#=6"],
        ),
        iptc_edit(
            "shared-name-deletes-xmp",
            BARE,
            ["-City=", "-Keywords=new"],
            [remove_tag("City"), set_tag("Keywords", "new")],
            include=("IPTC:", "XMP:"),
            setup=["-IPTC:City=i", "-XMP-photoshop:City=x", "-XMP-pdf:Keywords=old"],
        ),
        # `+=` keeps the existing items, `-=` removes matching ones and a set
        # then takes the place of the first removed item
        iptc_edit(
            "iptc-list-items-add-remove",
            BARE,
            ["-IPTC:Keywords+=c", "-IPTC:Keywords-=a", "-IPTC:City-=old"],
            [
                add_items("Keywords", "c", "IPTC"),
                remove_items("Keywords", "a", "IPTC"),
                remove_items("City", "old", "IPTC"),
            ],
            setup=["-IPTC:Keywords=a", "-IPTC:Keywords=b", "-IPTC:City=old"],
        ),
        iptc_edit(
            "iptc-list-items-replace",
            BARE,
            [
                "-IPTC:Keywords-=b",
                "-IPTC:Keywords=new",
                "-IPTC:City-=other",
                "-IPTC:City=x",
            ],
            [
                remove_items("Keywords", "b", "IPTC"),
                set_tag("Keywords", "new", "IPTC"),
                remove_items("City", "other", "IPTC"),
                set_tag("City", "x", "IPTC"),
            ],
            setup=[
                "-IPTC:Keywords=a",
                "-IPTC:Keywords=b",
                "-IPTC:Keywords=c",
                "-IPTC:City=old",
            ],
        ),
        iptc_edit(
            "iptc-list-items-latin1",
            BARE,
            ["-IPTC:Keywords-=caf\u00e9", "-IPTC:Keywords+=th\u00e9"],
            [
                remove_items("Keywords", "caf\u00e9", "IPTC"),
                add_items("Keywords", "th\u00e9", "IPTC"),
            ],
            setup=["-IPTC:Keywords=caf\u00e9", "-IPTC:Keywords=b"],
        ),
        iptc_edit(
            "iptc-shift-single-values",
            BARE,
            [
                "-IPTC:Urgency+=-2",
                "-IPTC:FileVersion+=3",
                "-IPTC:DateCreated+=1:0",
                "-IPTC:TimeCreated+=0:0:20-8:00",
                "-IPTC:ReleaseDate-=1",
                "-IPTC:ExpirationTime-=0+1:45",
                "-IPTC:ReferenceDate-=2024:01:31",
            ],
            [
                add_items("Urgency", -2, "IPTC"),
                add_items("FileVersion", 3, "IPTC"),
                add_items("DateCreated", "1:0", "IPTC"),
                add_items("TimeCreated", "0:0:20-8:00", "IPTC"),
                remove_items("ReleaseDate", "1", "IPTC"),
                remove_items("ExpirationTime", "0+1:45", "IPTC"),
                remove_items("ReferenceDate", "2024:01:31", "IPTC"),
            ],
            setup=[
                "-IPTC:Urgency=5",
                "-IPTC:FileVersion=4",
                "-IPTC:DateCreated=2024:01:31",
                "-IPTC:TimeCreated=23:59:50+05:30",
                "-IPTC:ReleaseDate=2024:03:01",
                "-IPTC:ExpirationTime=12:00:00+02:00",
                "-IPTC:ReferenceDate=2024:01:31",
                "-IPTC:ReferenceDate=2024:03:01",
            ],
        ),
        iptc_edit(
            "iptc-shift-noop",
            BARE,
            ["-IPTC:Urgency+=1.5", "-IPTC:ReleaseTime-=1"],
            [
                add_items("Urgency", "1.5", "IPTC"),
                remove_items("ReleaseTime", "1", "IPTC"),
            ],
            setup=["-IPTC:Urgency=5"],
            expected="unchanged",
        ),
        iptc_edit(
            "iptc-shift-nonnumeric-value",
            BARE,
            ["-IPTC:City+=2"],
            [add_items("City", 2, "IPTC")],
            setup=["-IPTC:City=Oslo"],
            expected="unchanged",
        ),
        iptc_edit(
            "iptc-shift-year-wrap",
            BARE,
            ["-IPTC:DateCreated+=1"],
            [add_items("DateCreated", "1", "IPTC")],
            setup=["-IPTC:DateCreated=9999:12:31"],
        ),
        # Rating is Avoid in EXIF: XMP is created, EXIF only edited
        scenario_edit(
            "shared-name-rating-prefers-xmp",
            BARE,
            ["-Rating=3", "-RatingPercent=40"],
            [set_tag("Rating", 3), set_tag("RatingPercent", 40)],
            include=("EXIF:", "XMP:"),
            setup=["-EXIF:Rating=1"],
        ),
        *(
            scenario_read(
                f"xmp-sidecar-{stem.lower()}-{mode}",
                f"{stem}.xmp",
                f"jpeg-grouped-{mode}",
                include=("File:", "XMP:", "Composite:", "ExifTool:Warning"),
                metadata="XMP",
            )
            for stem, mode in SIDECARS
        ),
        *(
            scenario_read(
                f"jpeg-icc-{stem.lower()}-{mode}",
                f"{stem}.jpg",
                f"jpeg-grouped-{mode}",
                include=("ICC_Profile:", "ExifTool:Warning"),
                metadata="ICC_Profile",
            )
            for stem in ("XMP", "ExifTool")
            for mode in ("numeric", "display")
        ),
        scenario_read(
            "jpeg-irb-default-selected",
            "IPTC.jpg",
            "default",
            include=IRB_DEFAULT,
            metadata="Photoshop/IPTC",
        ),
        scenario_read(
            "jpeg-ifd1-thumbnail",
            GPS,
            "binary",
            selector={"name": "ThumbnailImage", "group": "IFD1"},
        ),
        # the maker note moves when the EXIF before it grows
        scenario_edit(
            "makernotes-canon-relocate",
            "Canon.jpg",
            ["-Artist=Someone Long Name Here"],
            [set_tag("Artist", "Someone Long Name Here")],
            include=("EXIF:", "MakerNotes:"),
        ),
        scenario_edit("jpeg-preferred-artist", BARE, ["-Artist=Ada"], [set_tag("Artist", "Ada")]),
        scenario_edit(
            "jpeg-explicit-artist",
            GPS,
            ["-IFD0:Artist=Ada"],
            [set_tag("Artist", "Ada", "IFD0")],
        ),
        scenario_edit(
            "jpeg-jfif-density",
            "IPTC.jpg",
            ["-EXIF:Artist=Ada"],
            [set_tag("Artist", "Ada", "IFD0")],
        ),
        scenario_edit(
            "jpeg-create-exif-ifd",
            BARE,
            [f"-DateTimeOriginal={date}"],
            [set_tag("DateTimeOriginal", date)],
        ),
        scenario_edit(
            "jpeg-create-gps",
            BARE,
            [
                "-GPSLatitude=37 25 19.2",
                "-GPSLatitudeRef=N",
                "-GPSLongitude=122 5 2.4",
                "-GPSLongitudeRef=W",
            ],
            [
                set_tag("GPSLatitude", latitude),
                set_tag("GPSLatitudeRef", "N"),
                set_tag("GPSLongitude", longitude),
                set_tag("GPSLongitudeRef", "W"),
            ],
        ),
        scenario_edit(
            "jpeg-update-gps",
            GPS,
            ["-GPSLatitude=37 25 19.2", "-GPSLatitudeRef=N"],
            [set_tag("GPSLatitude", latitude), set_tag("GPSLatitudeRef", "N")],
        ),
        scenario_edit("jpeg-orientation", GPS, ["-Orientation#=3"], [set_tag("Orientation", 3)]),
        scenario_edit("jpeg-remove-artist", GPS, ["-Artist="], [remove_tag("Artist")]),
        scenario_edit("jpeg-remove-exif", GPS, ["-EXIF:all="], [{"edit": "clear"}]),
        scenario_edit(
            "jpeg-remove-absent",
            BARE,
            ["-EXIF:Artist="],
            [remove_tag("Artist")],
            expected="unchanged",
        ),
        scenario_edit(
            "jpeg-assign-same",
            GPS,
            ["-IFD0:Artist=Ian Britton"],
            [set_tag("Artist", "Ian Britton", "IFD0")],
        ),
        iptc_edit(
            "iptc-replace-city",
            "IPTC.jpg",
            ["-IPTC:City=Toronto"],
            [set_tag("City", "Toronto", "IPTC")],
        ),
        iptc_edit(
            "iptc-replace-list-and-append",
            GPS,
            ["-IPTC:Keywords=one", "-IPTC:Keywords=two", "-IPTC:Contact=me"],
            [
                set_tag("Keywords", ["one", "two"], "IPTC"),
                set_tag("Contact", "me", "IPTC"),
            ],
        ),
        iptc_edit("iptc-create", BARE, ["-Keywords=new"], [set_tag("Keywords", "new")]),
        iptc_edit(
            "iptc-create-after-exif",
            "Canon.jpg",
            ["-Keywords=new"],
            [set_tag("Keywords", "new")],
        ),
        iptc_edit("iptc-remove", GPS, ["-IPTC:City="], [remove_tag("City", "IPTC")]),
        iptc_edit(
            "iptc-remove-absent",
            "IPTC.jpg",
            ["-IPTC:Contact="],
            [remove_tag("Contact", "IPTC")],
            expected="unchanged",
        ),
        iptc_edit(
            "iptc-date-time-digits",
            "IPTC.jpg",
            [
                "-IPTC:DateCreated=2026:01:02",
                "-IPTC:TimeCreated=03:04:05+01:00",
                "-IPTC:Urgency=2",
            ],
            [
                set_tag("DateCreated", "2026:01:02", "IPTC"),
                set_tag("TimeCreated", "03:04:05+01:00", "IPTC"),
                set_tag("Urgency", "2", "IPTC"),
            ],
        ),
        iptc_edit(
            "iptc-with-exif",
            GPS,
            ["-IFD0:Artist=Ada", "-IPTC:By-line=Ada"],
            [set_tag("Artist", "Ada", "IFD0"), set_tag("By-line", "Ada", "IPTC")],
        ),
        iptc_edit(
            "iptc-mwg-headline",
            "MWG.jpg",
            ["-IPTC:Headline=New"],
            [set_tag("Headline", "New", "IPTC")],
        ),
        xmp_edit(
            "xmp-create",
            BARE,
            ["-XMP:Title=New title"],
            [set_tag("Title", "New title", "XMP")],
        ),
        xmp_edit(
            "xmp-pdf-trapped",
            BARE,
            ["-XMP:Trapped=True"],
            [set_tag("Trapped", "True", "XMP")],
        ),
        xmp_edit(
            "xmp-create-mixed",
            GPS,
            [
                "-XMP:Rating=3",
                "-XMP:Subject=one",
                "-XMP:Subject=two & three",
                "-XMP:CreateDate=2024:01:02 03:04:05",
            ],
            [
                set_tag("Rating", "3", "XMP"),
                set_tag("Subject", ["one", "two & three"], "XMP"),
                set_tag("CreateDate", "2024:01:02 03:04:05", "XMP"),
            ],
        ),
        xmp_edit(
            "xmp-replace",
            "XMP.jpg",
            ["-XMP:City=Toronto"],
            [set_tag("City", "Toronto", "XMP")],
        ),
        *[
            scenario_read(
                f"webp-{mode}",
                "RIFF.webp",
                f"jpeg-grouped-{mode}",
                include=WEBP_READ,
                exclude=DEFERRED,
                metadata="WebP",
            )
            for mode in ("numeric", "display")
        ],
        *[
            scenario_read(
                f"png-{mode}",
                "PNG.png",
                f"jpeg-grouped-{mode}",
                include=PNG_READ,
                metadata="PNG",
            )
            for mode in ("numeric", "display")
        ],
        *[
            scenario_read(
                f"netpbm-{mode}",
                "PPM.ppm",
                f"jpeg-grouped-{mode}",
                include=NETPBM_READ,
                metadata="Netpbm",
            )
            for mode in ("numeric", "display")
        ],
        *[
            scenario_edit(
                f"netpbm-comment-{action}",
                "PPM.ppm",
                args,
                edits,
                include=NETPBM_READ,
                metadata="Netpbm",
                expected=expected,
            )
            for action, args, edits, expected in (
                (
                    "replace",
                    ["-File:Comment=One\nTwo"],
                    [set_tag("Comment", "One\nTwo", "File")],
                    "updated",
                ),
                ("remove", ["-Comment="], [remove_tag("Comment")], "updated"),
                ("noop", ["-EXIF:All="], [{"edit": "clear"}], "unchanged"),
            )
        ],
        scenario_read(
            "pict-opcodes",
            "PICT.pict",
            "jpeg-grouped-display",
            include=RASTER_READ,
            metadata="PICT opcodes",
            unknown_tags=True,
        ),
        *[
            scenario_read(
                f"xisf-structured-{mode}",
                "XISF.xisf",
                f"xisf-structured-{mode}",
                include=RASTER_READ,
                exclude=DEFERRED,
                metadata="XISF structured XML",
            )
            for mode in ("numeric", "display")
        ],
        *[
            scenario_read(
                f"{Path(filename).stem.lower()}-{mode}",
                filename,
                (
                    f"jpeg-duplicates-{mode}"
                    if filename == "Radiance.hdr"
                    else f"jpeg-unstructured-{mode}"
                    if filename == "XISF.xisf"
                    else f"jpeg-grouped-{mode}"
                ),
                include=RASTER_READ,
                exclude=() if filename == "BPG.bpg" else DEFERRED,
                metadata="Raster headers",
            )
            for filename in RASTER_FIXTURES
            for mode in ("numeric", "display")
        ],
        *[
            scenario_edit(
                f"{Path(filename).stem.lower()}-refuses-edit",
                filename,
                ["-Artist=Blocked"],
                [set_tag("Artist", "Blocked")],
                include=RASTER_READ,
                exclude=() if filename == "BPG.bpg" else DEFERRED,
                metadata="Raster headers",
                readback_profile=(
                    "jpeg-duplicates-numeric"
                    if filename == "Radiance.hdr"
                    else "jpeg-unstructured-numeric"
                    if filename == "XISF.xisf"
                    else "jpeg-grouped-numeric"
                ),
                expected="rejected",
            )
            for filename in RASTER_FIXTURES
        ],
        *[
            scenario_read(
                f"flif-{mode}",
                "FLIF.flif",
                f"jpeg-grouped-{mode}",
                include=FLIF_READ,
                metadata="FLIF",
            )
            for mode in ("numeric", "display")
        ],
        *[
            scenario_edit(
                f"jfif-{name}",
                fixture,
                args,
                edits,
                setup=setup,
                expected=expected,
                include=("File:", "JFIF:") if "shadow" in name else ("File:", "EXIF:", "JFIF:"),
            )
            for name, fixture, setup, args, edits, expected in (
                (
                    "xresolution",
                    "ExifTool.jpg",
                    (),
                    ["-JFIF:XResolution=200"],
                    [set_tag("XResolution", 200, "JFIF")],
                    "updated",
                ),
                (
                    "unit-none",
                    "ExifTool.jpg",
                    (),
                    ["-JFIF:ResolutionUnit=None"],
                    [set_tag("ResolutionUnit", "None", "JFIF")],
                    "updated",
                ),
                ("unit-shadow", "ExifTool.jpg", (), ["-ResolutionUnit#=3"], [set_tag("ResolutionUnit", 3)], "updated"),
                (
                    "xresolution-shadow",
                    "ExifTool.jpg",
                    (),
                    ["-XResolution=300"],
                    [set_tag("XResolution", 300)],
                    "updated",
                ),
                (
                    "create",
                    "Writer.jpg",
                    (),
                    ["-JFIF:XResolution=200"],
                    [set_tag("XResolution", 200, "JFIF")],
                    "updated",
                ),
                ("shadow-absent", "Writer.jpg", (), ["-XResolution=300"], [set_tag("XResolution", 300)], "updated"),
            )
        ],
        *[
            iptc_edit(
                f"photoshop-{name}",
                fixture,
                args,
                edits,
                setup=setup,
                expected=expected,
                # the EXIF copy the writers add to the MIE trailer repeats the
                # IFD0 resolutions; the adapter cannot tell which of the equal
                # duplicates the reference's JSON keeps, so the output digest checks EXIF
                **({"include": ("File:", "Photoshop:", "JFIF:")} if name == "jpeg-xresolution" else {}),
            )
            for name, fixture, setup, args, edits, expected in (
                (
                    "jpeg-copyright-flag",
                    "ExifTool.jpg",
                    (),
                    ["-CopyrightFlag=True"],
                    [set_tag("CopyrightFlag", "True")],
                    "updated",
                ),
                (
                    "jpeg-url",
                    "ExifTool.jpg",
                    (),
                    ["-URL=https://example.com/"],
                    [set_tag("URL", "https://example.com/")],
                    "updated",
                ),
                ("jpeg-url-delete", "ExifTool.jpg", (), ["-URL="], [remove_tag("URL")], "updated"),
                ("jpeg-angle", "ExifTool.jpg", (), ["-GlobalAngle=45"], [set_tag("GlobalAngle", 45)], "updated"),
                (
                    "jpeg-xresolution",
                    "ExifTool.jpg",
                    (),
                    ["-XResolution=150"],
                    [set_tag("XResolution", 150)],
                    "updated",
                ),
                (
                    "jpeg-units",
                    "ExifTool.jpg",
                    (),
                    ["-Photoshop:DisplayedUnitsX=cm", "-Photoshop:YResolution=96"],
                    [set_tag("DisplayedUnitsX", "cm", "Photoshop"), set_tag("YResolution", 96, "Photoshop")],
                    "updated",
                ),
                (
                    "jpeg-quality",
                    "ExifTool.jpg",
                    (),
                    ["-PhotoshopQuality=10"],
                    [set_tag("PhotoshopQuality", 10)],
                    "updated",
                ),
                (
                    "jpeg-create",
                    "ExifTool.jpg",
                    ["-all="],
                    ["-URL=https://example.com/", "-CopyrightFlag=True"],
                    [set_tag("URL", "https://example.com/"), set_tag("CopyrightFlag", "True")],
                    "updated",
                ),
                (
                    "jpeg-resolution-absent",
                    "ExifTool.jpg",
                    ["-all="],
                    ["-Photoshop:XResolution=150"],
                    [set_tag("XResolution", 150, "Photoshop")],
                    "unchanged",
                ),
                ("tiff-create", "ExifTool.tif", (), ["-GlobalAngle=12"], [set_tag("GlobalAngle", 12)], "updated"),
                (
                    "tiff-url",
                    "ExifTool.tif",
                    ["-URL=https://setup.example/"],
                    ["-URL=https://example.com/"],
                    [set_tag("URL", "https://example.com/")],
                    "updated",
                ),
                (
                    "tiff-url-delete",
                    "ExifTool.tif",
                    ["-URL=https://setup.example/"],
                    ["-URL="],
                    [remove_tag("URL")],
                    "updated",
                ),
            )
        ],
        *[
            scenario_read(f"mie-{mode}", "MIE.mie", f"jpeg-grouped-{mode}", metadata="MIE")
            for mode in ("numeric", "display")
        ],
        *[
            scenario_read(f"eps-{mode}", "PostScript.eps", f"jpeg-grouped-{mode}", metadata="PostScript")
            for mode in ("numeric", "display")
        ],
        *[
            scenario_edit(f"eps-{action}", "PostScript.eps", args, edits, metadata="PostScript", expected=expected)
            for action, args, edits, expected in (
                ("title", ["-PostScript:Title=New"], [set_tag("Title", "New", "PostScript")], "updated"),
                ("title-all", ["-Title=New"], [set_tag("Title", "New")], "updated"),
                ("xmp-title", ["-XMP:Title=New"], [set_tag("Title", "New", "XMP")], "updated"),
                ("iptc-city", ["-IPTC:City=X"], [set_tag("City", "X", "IPTC")], "updated"),
                ("ifd0-artist", ["-IFD0:Artist=Me"], [set_tag("Artist", "Me", "IFD0")], "updated"),
                ("artist", ["-Artist=Me"], [set_tag("Artist", "Me")], "updated"),
                ("author", ["-PostScript:Author=Me"], [set_tag("Author", "Me", "PostScript")], "updated"),
                ("delete-title", ["-PostScript:Title="], [remove_tag("Title", "PostScript")], "updated"),
                ("clear-all", ["-all="], [{"edit": "clear_all"}], "updated"),
                (
                    "create-date",
                    ["-CreateDate=2020:01:02 03:04:05"],
                    [set_tag("CreateDate", "2020:01:02 03:04:05")],
                    "updated",
                ),
                ("keywords", ["-Keywords=k1"], [set_tag("Keywords", "k1")], "updated"),
            )
        ],
        *[
            scenario_read(f"{name}-{mode}", source, f"jpeg-grouped-{mode}", metadata="PDF")
            for name, source in (("pdf", "PDF.pdf"), ("pdf2", "PDF2.pdf"))
            for mode in ("numeric", "display")
        ],
        *[
            scenario_edit(f"pdf-{action}", source, args, edits, metadata="PDF", expected=expected)
            for action, source, args, edits, expected in (
                ("title", "PDF.pdf", ["-PDF:Title=New"], [set_tag("Title", "New", "PDF")], "updated"),
                ("title-all", "PDF.pdf", ["-Title=New"], [set_tag("Title", "New")], "updated"),
                ("xmp-title", "PDF.pdf", ["-XMP:Title=New"], [set_tag("Title", "New", "XMP")], "updated"),
                ("clear-all", "PDF.pdf", ["-all="], [{"edit": "clear_all"}], "updated"),
                ("clear-pdf", "PDF.pdf", ["-PDF:all="], [remove_tag("all", "PDF")], "updated"),
                ("clear-xmp", "PDF.pdf", ["-XMP:all="], [remove_tag("all", "XMP")], "updated"),
                ("keywords", "PDF.pdf", ["-Keywords=a,b"], [set_tag("Keywords", "a,b")], "updated"),
                (
                    "create-date",
                    "PDF.pdf",
                    ["-CreateDate=2020:01:02 03:04:05+04:00"],
                    [set_tag("CreateDate", "2020:01:02 03:04:05+04:00")],
                    "updated",
                ),
                ("trapped", "PDF.pdf", ["-Trapped=True"], [set_tag("Trapped", "True")], "updated"),
                ("delete-title", "PDF.pdf", ["-PDF:Title="], [remove_tag("Title", "PDF")], "unchanged"),
                ("revert-none", "PDF.pdf", ["-PDF-update:all="], [remove_tag("all", "PDF-update")], "rejected"),
                ("title2", "PDF2.pdf", ["-Title=T"], [set_tag("Title", "T")], "updated"),
                ("author-utf", "PDF2.pdf", ["-PDF:Author=\u00c4"], [set_tag("Author", "\u00c4", "PDF")], "updated"),
                ("artist2", "PDF2.pdf", ["-Artist=Me"], [set_tag("Artist", "Me")], "updated"),
                ("city2", "PDF2.pdf", ["-City=X"], [set_tag("City", "X")], "updated"),
                ("ifd0-artist", "PDF.pdf", ["-IFD0:Artist=Me"], [set_tag("Artist", "Me", "IFD0")], "unchanged"),
            )
        ],
        *[
            scenario_edit(f"pdf-{action}", "PDF.pdf", args, edits, metadata="PDF", expected=expected, setup=setup)
            for action, setup, args, edits, expected in (
                ("second-update", ["-PDF:Title=New"], ["-PDF:Author=A"], [set_tag("Author", "A", "PDF")], "updated"),
                ("revert", ["-PDF:Title=New"], ["-PDF-update:all="], [remove_tag("all", "PDF-update")], "updated"),
                ("keywords-add", ["-Keywords=a,b"], ["-Keywords+=c"], [add_items("Keywords", "c")], "updated"),
                ("restore-xmp", ["-all="], ["-XMP:Title=Back"], [set_tag("Title", "Back", "XMP")], "updated"),
                ("restore-info", ["-PDF:all="], ["-PDF:Title=Again"], [set_tag("Title", "Again", "PDF")], "updated"),
                ("shift-date", [], ["-CreateDate+=1"], [add_items("CreateDate", "1")], "updated"),
                ("delete-xmp-title", ["-Title=New"], ["-XMP:Title="], [remove_tag("Title", "XMP")], "updated"),
            )
        ],
        *[
            scenario_read(f"indd-{mode}", "InDesign.indd", f"jpeg-grouped-{mode}", metadata="InDesign")
            for mode in ("numeric", "display")
        ],
        *[
            scenario_edit(f"indd-{action}", "InDesign.indd", args, edits, metadata="InDesign", expected=expected)
            for action, args, edits, expected in (
                ("xmp-title", ["-XMP:Title=T"], [set_tag("Title", "T", "XMP")], "updated"),
                ("artist", ["-Artist=Me"], [set_tag("Artist", "Me")], "updated"),
                ("ifd0-artist", ["-IFD0:Artist=Me"], [set_tag("Artist", "Me", "IFD0")], "unchanged"),
                ("delete-tool", ["-CreatorTool="], [remove_tag("CreatorTool")], "updated"),
                ("delete-xmp", ["-XMP:All="], [remove_tag("All", "XMP")], "updated"),
                ("clear-all", ["-all="], [{"edit": "clear_all"}], "updated"),
                ("clear-exif", ["-EXIF:all="], [{"edit": "clear"}], "unchanged"),
            )
        ],
        *[
            scenario_edit(f"mie-{action}", "MIE.mie", args, edits, metadata="MIE", expected=expected)
            for action, args, edits, expected in (
                ("title", ["-MIE:Title=Mine"], [set_tag("Title", "Mine", "MIE")], "updated"),
                ("iso", ["-ISO=200"], [set_tag("ISO", 200)], "updated"),
                ("delete-model", ["-MIE:Model="], [remove_tag("Model", "MIE")], "updated"),
                ("artist", ["-Artist=Me"], [set_tag("Artist", "Me")], "updated"),
                ("ifd0-artist", ["-IFD0:Artist=Me"], [set_tag("Artist", "Me", "IFD0")], "updated"),
                ("xmp-title", ["-XMP:Title=T"], [set_tag("Title", "T", "XMP")], "updated"),
                ("iptc-city", ["-IPTC:City=C"], [set_tag("City", "C", "IPTC")], "updated"),
                ("clear-all", ["-all="], [{"edit": "clear_all"}], "rejected"),
                ("delete-all", ["-MIE:All="], [remove_tag("All", "MIE")], "rejected"),
            )
        ],
        *[
            scenario_read(
                f"psd-{mode}",
                "Photoshop.psd",
                f"jpeg-grouped-{mode}",
                include=PSD_READ,
                metadata="PSD",
            )
            for mode in ("numeric", "display")
        ],
        *[
            scenario_edit(
                f"psd-{action}",
                "Photoshop.psd",
                args,
                edits,
                include=PSD_READ,
                metadata="PSD",
                expected=expected,
            )
            for action, args, edits, expected in (
                ("copyright-flag", ["-CopyrightFlag=True"], [set_tag("CopyrightFlag", "True")], "updated"),
                ("copyright-flag-delete", ["-CopyrightFlag="], [remove_tag("CopyrightFlag")], "updated"),
                ("url", ["-URL=https://example.com/"], [set_tag("URL", "https://example.com/")], "updated"),
                ("url-delete", ["-Photoshop:URL="], [remove_tag("URL", "Photoshop")], "updated"),
                (
                    "angles",
                    ["-GlobalAngle=45", "-GlobalAltitude=7"],
                    [set_tag("GlobalAngle", 45), set_tag("GlobalAltitude", 7)],
                    "updated",
                ),
                ("xresolution", ["-XResolution=150"], [set_tag("XResolution", 150)], "updated"),
                (
                    "photoshop-resolution",
                    ["-Photoshop:XResolution=300", "-Photoshop:DisplayedUnitsY=cm"],
                    [set_tag("XResolution", 300, "Photoshop"), set_tag("DisplayedUnitsY", "cm", "Photoshop")],
                    "updated",
                ),
                ("quality-absent", ["-PhotoshopQuality=10"], [set_tag("PhotoshopQuality", 10)], "unchanged"),
                (
                    "digest-new",
                    ["-IPTC:City=Digest", "-IPTCDigest=new"],
                    [set_tag("City", "Digest", "IPTC"), set_tag("IPTCDigest", "new")],
                    "updated",
                ),
                ("clear-all", ["-all="], [{"edit": "clear_all"}], "updated"),
                ("trailer-clear", ["-Trailer:All="], [remove_tag("All", "Trailer")], "updated"),
                (
                    "photomechanic",
                    ["-PhotoMechanic:ColorClass=2"],
                    [set_tag("ColorClass", 2, "PhotoMechanic")],
                    "updated",
                ),
                (
                    "artist-and-title",
                    ["-Artist=Both", "-Title=Both"],
                    [set_tag("Artist", "Both"), set_tag("Title", "Both")],
                    "updated",
                ),
            )
        ],
        *[
            scenario_edit(
                f"flif-{action}",
                "FLIF.flif",
                args,
                edits,
                include=FLIF_READ,
                metadata="FLIF",
            )
            for action, args, edits in (
                (
                    "exif-replace",
                    ["-IFD0:Artist=Updated"],
                    [set_tag("Artist", "Updated", "IFD0")],
                ),
                ("exif-clear", ["-EXIF:All="], [{"edit": "clear"}]),
                (
                    "xmp-replace",
                    ["-XMP:Creator=Updated"],
                    [set_tag("Creator", ["Updated"], "XMP")],
                ),
                ("xmp-remove", ["-XMP:Creator="], [remove_tag("Creator", "XMP")]),
                ("icc-remove", ["-ICC_Profile="], [remove_tag("ICC_Profile")]),
            )
        ],
        *[
            scenario_read(
                f"gif-{mode}",
                "GIF.gif",
                f"jpeg-grouped-{mode}",
                include=GIF_READ,
                metadata="GIF",
            )
            for mode in ("numeric", "display")
        ],
        *[
            scenario_read(
                f"geotiff-{extension}-{mode}",
                filename,
                f"jpeg-grouped-{mode}",
                include=("GeoTiff:",),
                metadata="GeoTIFF",
            )
            for filename, extension in (("GeoTiff.tif", "tif"), ("Jpeg2000.jp2", "jp2"))
            for mode in ("numeric", "display")
        ],
        *[
            scenario_read(
                f"geotiff-{name.lower()}-block",
                "GeoTiff.tif",
                "binary",
                selector={"name": name, "group": "IFD0"},
                metadata="GeoTIFF",
            )
            for name in (
                "GeoTiffDirectory",
                "GeoTiffDoubleParams",
                "GeoTiffAsciiParams",
            )
        ],
        scenario_read(
            "jp2-xml-blocks",
            "Jpeg2000.jp2",
            "binary",
            selector={"name": "XML", "group": "Jpeg2000"},
            metadata="JP2 XML",
        ),
        *[
            scenario_read(
                f"jp2-xml-{mode}",
                "Jpeg2000.jp2",
                f"jpeg-duplicates-{mode}",
                include=("XML:",),
                metadata="JP2 XML",
            )
            for mode in ("numeric", "display")
        ],
        jp2_edit(
            "jp2-xml-replace",
            ["-Jpeg2000:XML=<test>Yippee</test>"],
            [set_tag("XML", "<test>Yippee</test>", "Jpeg2000")],
        ),
        jp2_edit("jp2-xml-remove", ["-Jpeg2000:XML="], [remove_tag("XML", "Jpeg2000")]),
        jp2_edit(
            "jp2-mixed-native-and-shared",
            [
                "-IPTC:Keywords=test keyword",
                "-XMP:City=a city",
                "-EXIF:ImageDescription=a description",
                "-Jpeg2000:XML=<test>Yippee</test>",
                "-Jpeg2000:ColorSpace=Grayscale",
                "-Jpeg2000:ColorSpecPrecedence=1",
            ],
            [
                set_tag("Keywords", ["test keyword"], "IPTC"),
                set_tag("City", "a city", "XMP"),
                set_tag("ImageDescription", "a description", "IFD0"),
                set_tag("XML", "<test>Yippee</test>", "Jpeg2000"),
                set_tag("ColorSpace", "Grayscale", "Jpeg2000"),
                set_tag("ColorSpecPrecedence", 1, "Jpeg2000"),
            ],
        ),
        *[
            scenario_read(
                f"{Path(name).stem.lower()}-{Path(name).suffix[1:]}-{mode}",
                name,
                f"jpeg-grouped-{mode}",
                include=JP2_READ,
                exclude=DEFERRED,
                metadata="JPEG 2000 or JPEG XL",
            )
            for name in ("Jpeg2000.jp2", "Jpeg2000.j2c", "JXL.jxl")
            for mode in ("numeric", "display")
        ],
        *[
            scenario_read(
                f"{Path(name).stem.lower()}-{mode}",
                name,
                f"jpeg-grouped-{mode}",
                include=HEIF_READ,
                metadata="HEIF",
            )
            for name in ("QuickTime.heic", "Mini.avif")
            for mode in ("numeric", "display")
        ],
        heif_edit(
            "heif-exif-create",
            "QuickTime.heic",
            ["-Artist=A"],
            [set_tag("Artist", "A")],
        ),
        heif_edit(
            "heif-xmp-create",
            "QuickTime.heic",
            ["-XMP:Title=Title"],
            [set_tag("Title", "Title", "XMP")],
        ),
        heif_edit(
            "heif-exif-xmp-create",
            "QuickTime.heic",
            ["-Artist=A", "-XMP:Title=A"],
            [set_tag("Artist", "A"), set_tag("Title", "A", "XMP")],
        ),
        heif_edit("avif-exif-edit", "Mini.avif", ["-Artist=A"], [set_tag("Artist", "A")]),
        heif_edit(
            "avif-xmp-edit",
            "Mini.avif",
            ["-XMP:Title=Title"],
            [set_tag("Title", "Title", "XMP")],
        ),
        heif_edit(
            "avif-xmp-delete",
            "Mini.avif",
            ["-XMP:Subject="],
            [remove_tag("Subject", "XMP")],
        ),
        heif_edit(
            "avif-icc-delete",
            "Mini.avif",
            ["-ICC_Profile="],
            [remove_tag("ICC_Profile")],
        ),
        *[
            scenario_read(
                f"jxl-boxed-{mode}",
                "JXL2.jxl",
                f"jpeg-grouped-{mode}",
                include=(
                    "File:FileType",
                    "File:FileTypeExtension",
                    "File:MIMEType",
                    "Jpeg2000:",
                    "Composite:",
                ),
                metadata="JPEG XL boxed codestream header",
            )
            for mode in ("numeric", "display")
        ],
        scenario_edit(
            "jxl-wrap-exif-xmp",
            "JXL.jxl",
            ["-m", "-Artist=A", "-XMP:Title=Box"],
            [set_tag("Artist", "A"), set_tag("Title", "Box", "XMP")],
            metadata="JXL",
            include=JP2_READ,
        ),
        jp2_edit("jp2-exif-edit", ["-Artist=Updated"], [set_tag("Artist", "Updated")]),
        jp2_edit("jp2-xmp-create", ["-XMP:Title=Box"], [set_tag("Title", "Box", "XMP")]),
        jp2_edit(
            "jp2-iptc-create",
            ["-IPTC:City=Toronto"],
            [set_tag("City", "Toronto", "IPTC")],
        ),
        jp2_edit("jp2-icc-embed", *EMBED_ICC, extra=[ICC_FILE]),
        gif_edit("gif-comment-edit", ["-Comment=Updated"], [set_tag("Comment", "Updated")]),
        gif_edit("gif-comment-delete", ["-Comment="], [remove_tag("Comment")]),
        gif_edit("gif-xmp-edit", ["-XMP:Title=Example"], [set_tag("Title", "Example", "XMP")]),
        gif_edit("gif-xmp-delete", ["-XMP:Title="], [remove_tag("Title", "XMP")]),
        gif_edit("gif-icc-embed", *EMBED_ICC, extra=[ICC_FILE]),
        gif_edit("gif-icc-delete", ["-ICC_Profile="], [remove_tag("ICC_Profile")]),
        png_edit(
            "png-comment-edit",
            ["-PNG:Comment=Updated"],
            [set_tag("Comment", "Updated", "PNG")],
        ),
        png_edit("png-exif-create", ["-EXIF:Artist=A"], [set_tag("Artist", "A", "IFD0")]),
        png_edit("png-xmp-edit", ["-XMP:Title=Example"], [set_tag("Title", "Example", "XMP")]),
        png_edit("png-xmp-delete", ["-XMP:Creator="], [remove_tag("Creator", "XMP")]),
        # a text name without a group: the EXIF tag is created in the existing
        # block, the XMP copy only edited where it exists
        png_edit(
            "png-text-name-reaches-copies",
            ["-Artist=new", "-Title=new"],
            [set_tag("Artist", "new"), set_tag("Title", "new")],
            setup=["-EXIF:Copyright=c", "-XMP-tiff:Artist=old"],
        ),
        # clearing EXIF also stops the text name's EXIF copy
        png_edit(
            "png-text-name-after-exif-clear",
            ["-EXIF:All=", "-Artist=x"],
            [{"edit": "clear"}, set_tag("Artist", "x")],
            setup=["-EXIF:Artist=a"],
        ),
        png_edit(
            "png-text-name-deletes-copies",
            ["-Copyright="],
            [remove_tag("Copyright")],
            setup=["-EXIF:Copyright=c", "-XMP-tiff:Copyright=c", "-PNG:Copyright=c"],
        ),
        png_edit("png-icc-embed", *EMBED_ICC, extra=[ICC_FILE]),
        png_edit(
            "png-iptc-create",
            ["-IPTC:City=Toronto"],
            [set_tag("City", "Toronto", "IPTC")],
        ),
        webp_edit("webp-exif-edit", ["-Artist=Somebody"], [set_tag("Artist", "Somebody")]),
        webp_edit(
            "webp-xmp-edit",
            ["-XMP:Title=Web image"],
            [set_tag("Title", "Web image", "XMP")],
        ),
        webp_edit("webp-xmp-delete", ["-XMP:Subject="], [remove_tag("Subject", "XMP")]),
        webp_edit("webp-icc-embed", *EMBED_ICC, extra=[ICC_FILE]),
        tiff_edit(
            "tiff-set-artist",
            "ExifTool.tif",
            ["-EXIF:Artist=Somebody"],
            [set_tag("Artist", "Somebody", "IFD0")],
        ),
        tiff_edit(
            "tiff-create-exif-gps",
            "ExifTool.tif",
            ["-ExposureTime=0.01", "-GPSLatitude=1", "-GPSLatitudeRef=N"],
            [
                set_tag("ExposureTime", {"rational": [1, 100]}),
                set_tag(
                    "GPSLatitude",
                    [{"rational": [1, 1]}, {"rational": [0, 1]}, {"rational": [0, 1]}],
                ),
                set_tag("GPSLatitudeRef", "N"),
            ],
        ),
        tiff_edit(
            "tiff-clear-exif",
            "ExifTool.tif",
            ["-EXIF:All="],
            [{"edit": "clear"}],
            setup=["-EXIF:ExposureTime=0.01", "-GPSLatitude=1", "-GPSLatitudeRef=N"],
        ),
        tiff_edit(
            "tiff-clear-exif-noop",
            "ExifTool.tif",
            ["-EXIF:All="],
            [{"edit": "clear"}],
            expected="unchanged",
        ),
        tiff_edit(
            "tiff-remove-software",
            "ExifTool.tif",
            ["-EXIF:Software="],
            [remove_tag("Software", "IFD0")],
        ),
        tiff_edit(
            "tiff-xmp-replace",
            "ExifTool.tif",
            ["-XMP:City=Toronto"],
            [set_tag("City", "Toronto", "XMP")],
        ),
        tiff_edit(
            "tiff-xmp-create",
            "GeoTiff.tif",
            ["-XMP:Title=Map"],
            [set_tag("Title", "Map", "XMP")],
        ),
        tiff_edit(
            "tiff-xmp-and-exif",
            "ExifTool.tif",
            ["-XMP:Rating=3", "-EXIF:Artist=Both"],
            [set_tag("Rating", 3, "XMP"), set_tag("Artist", "Both", "IFD0")],
        ),
        tiff_edit(
            "tiff-iptc-replace",
            "ExifTool.tif",
            ["-IPTC:City=Toronto"],
            [set_tag("City", "Toronto", "IPTC")],
        ),
        tiff_edit(
            "tiff-iptc-create",
            "GeoTiff.tif",
            ["-IPTC:City=Toronto"],
            [set_tag("City", "Toronto", "IPTC")],
        ),
        tiff_edit(
            "tiff-iptc-delete",
            "ExifTool.tif",
            ["-IPTC:City="],
            [remove_tag("City", "IPTC")],
        ),
        tiff_edit("tiff-icc-embed", "GeoTiff.tif", *EMBED_ICC, extra=[ICC_FILE]),
        tiff_edit("tiff-icc-replace", "ExifTool.tif", *EMBED_ICC, extra=[ICC_FILE]),
        tiff_edit(
            "tiff-icc-delete",
            "ExifTool.tif",
            ["-ICC_Profile="],
            [remove_tag("ICC_Profile")],
        ),
        tiff_edit(
            "tiff-geotiff-copy",
            "ExifTool.tif",
            [
                f"-{name}"
                for name in (
                    "GeoTiffDirectory",
                    "GeoTiffDoubleParams",
                    "GeoTiffAsciiParams",
                )
            ],
            [
                set_tag(name, {"source_tag": {"path": "GeoTiff.tif", "name": name}}, "IFD0")
                for name in (
                    "GeoTiffDirectory",
                    "GeoTiffDoubleParams",
                    "GeoTiffAsciiParams",
                )
            ],
            source="GeoTiff.tif",
        ),
        tiff_edit(
            "tiff-geotiff-artist",
            "GeoTiff.tif",
            ["-EXIF:Artist=A"],
            [set_tag("Artist", "A", "IFD0")],
        ),
        tiff_edit(
            "tiff-noop",
            "GeoTiff.tif",
            ["-EXIF:Artist="],
            [remove_tag("Artist", "IFD0")],
            expected="unchanged",
        ),
        # the header grows, so the AFCP trailer moves and its offsets change
        trailer_edit(
            "trailer-afcp-exif",
            "AFCP.jpg",
            ["-EXIF:Artist=Somebody"],
            [set_tag("Artist", "Somebody", "IFD0")],
        ),
        trailer_edit(
            "trailer-afcp-xmp",
            "AFCP.jpg",
            ["-XMP:City=Toronto"],
            [set_tag("City", "Toronto", "XMP")],
        ),
        trailer_edit(
            "trailer-fotostation-exif",
            "FotoStation.jpg",
            ["-EXIF:Artist=A"],
            [set_tag("Artist", "A", "IFD0")],
        ),
        trailer_edit(
            "trailer-photomechanic-xmp",
            "PhotoMechanic.jpg",
            ["-XMP:City=X"],
            [set_tag("City", "X", "XMP")],
        ),
        trailer_edit(
            "trailer-delete",
            "AFCP.jpg",
            ["-Trailer:All="],
            [remove_tag("All", "Trailer")],
        ),
        trailer_edit(
            "trailer-afcp-iptc",
            "AFCP.jpg",
            ["-IPTC:City=Toronto"],
            [set_tag("City", "Toronto", "IPTC")],
        ),
        trailer_edit(
            "trailer-fotostation-iptc",
            "FotoStation.jpg",
            ["-IPTC:Caption-Abstract=Updated"],
            [set_tag("Caption-Abstract", "Updated", "IPTC")],
        ),
        iptc_edit(
            "iptc-digest-new",
            "IPTC.jpg",
            ["-IPTC:City=London", "-Photoshop:IPTCDigest=new"],
            [
                set_tag("City", "London", "IPTC"),
                set_tag("IPTCDigest", "new", "Photoshop"),
            ],
        ),
        iptc_edit(
            "iptc-digest-old",
            "IPTC.jpg",
            ["-IPTC:City=London", "-Photoshop:IPTCDigest=old"],
            [
                set_tag("City", "London", "IPTC"),
                set_tag("IPTCDigest", "old", "Photoshop"),
            ],
        ),
        iptc_edit(
            "iptc-digest-explicit",
            BARE,
            ["-Photoshop:IPTCDigest=0123456789abcdef0123456789abcdef"],
            [set_tag("IPTCDigest", "0123456789abcdef0123456789abcdef", "Photoshop")],
        ),
        iptc_edit(
            "iptc-digest-delete",
            "IPTC.jpg",
            ["-Photoshop:IPTCDigest="],
            [remove_tag("IPTCDigest", "Photoshop")],
            setup=["-Photoshop:IPTCDigest=new"],
        ),
        iptc_edit(
            "iptc-digest-no-iptc",
            BARE,
            ["-Photoshop:IPTCDigest=new"],
            [set_tag("IPTCDigest", "new", "Photoshop")],
            expected="unchanged",
        ),
        tiff_edit(
            "tiff-iptc-digest-new",
            "ExifTool.tif",
            ["-IPTC:City=Paris", "-Photoshop:IPTCDigest=new"],
            [
                set_tag("City", "Paris", "IPTC"),
                set_tag("IPTCDigest", "new", "Photoshop"),
            ],
        ),
        tiff_edit(
            "tiff-iptc-digest-old",
            "ExifTool.tif",
            ["-IPTC:City=Paris", "-Photoshop:IPTCDigest=old"],
            [
                set_tag("City", "Paris", "IPTC"),
                set_tag("IPTCDigest", "old", "Photoshop"),
            ],
        ),
        iptc_edit(
            "iptc-inverse-print",
            BARE,
            [
                "-IPTC:FileFormat=JPEG File Interchange (JFIF)",
                "-IPTC:Urgency=normal",
                "-IPTC:EditorialUpdate=additional language",
                "-IPTC:ActionAdvised=Object Append",
                "-IPTC:ObjectCycle=mor",
                "-IPTC:ImageOrientation=Landscape",
                "-IPTC:AudioType=Stereo Music",
                "-IPTC:Prefs=Tagged:1, ColorClass:2, Rating:3, FrameNum:005",
            ],
            [
                set_tag("FileFormat", "JPEG File Interchange (JFIF)", "IPTC"),
                set_tag("Urgency", "normal", "IPTC"),
                set_tag("EditorialUpdate", "additional language", "IPTC"),
                set_tag("ActionAdvised", "Object Append", "IPTC"),
                set_tag("ObjectCycle", "mor", "IPTC"),
                set_tag("ImageOrientation", "Landscape", "IPTC"),
                set_tag("AudioType", "Stereo Music", "IPTC"),
                set_tag("Prefs", "Tagged:1, ColorClass:2, Rating:3, FrameNum:005", "IPTC"),
            ],
        ),
        iptc_edit(
            "iptc-inverse-unknown",
            BARE,
            ["-IPTC:Urgency=Unknown (0xA)", "-IPTC:ImageOrientation=Unknown (X)"],
            [
                set_tag("Urgency", "Unknown (0xA)", "IPTC"),
                set_tag("ImageOrientation", "Unknown (X)", "IPTC"),
            ],
        ),
        iptc_edit(
            "iptc-charset-default",
            BARE,
            ["-IPTC:ObjectName=€ café ☕"],
            [set_tag("ObjectName", "€ café ☕", "IPTC")],
        ),
        iptc_edit(
            "iptc-charset-utf8",
            BARE,
            ["-IPTC:CodedCharacterSet=UTF8", "-IPTC:ObjectName=€ café ☕"],
            [
                set_tag("CodedCharacterSet", "UTF8", "IPTC"),
                set_tag("ObjectName", "€ café ☕", "IPTC"),
            ],
        ),
        iptc_edit(
            "iptc-charset-keeps-utf8",
            BARE,
            ["-IPTC:ObjectName=étude ☕"],
            [set_tag("ObjectName", "étude ☕", "IPTC")],
            setup=["-IPTC:CodedCharacterSet=UTF8", "-IPTC:ObjectName=example"],
        ),
        iptc_edit(
            "iptc-charset-unknown",
            BARE,
            ["-IPTC:CodedCharacterSet=ESC % Q", "-IPTC:ObjectName=é"],
            [
                set_tag("CodedCharacterSet", "ESC % Q", "IPTC"),
                set_tag("ObjectName", "é", "IPTC"),
            ],
        ),
        *[
            iptc_edit(
                f"iptc-time-{name}",
                BARE,
                [f"-IPTC:TimeCreated={time}"],
                [set_tag("TimeCreated", time, "IPTC")],
                timezone=timezone,
            )
            for name, time, timezone in (
                ("local", "10:30:55", "Asia/Kathmandu"),
                ("dated-summer", "2024:07:01 10:30:55", "America/New_York"),
                ("dated-winter", "2024:01:01 10:30:55", "America/New_York"),
                ("dated-gap", "2024:03:10 02:30:55", "America/New_York"),
                ("dated-fold", "2024:11:03 01:30:55", "America/New_York"),
            )
        ],
        xmp_edit(
            "xmp-replace-list",
            "XMP.jpg",
            ["-XMP:Subject=only"],
            [set_tag("Subject", "only", "XMP")],
        ),
        xmp_edit(
            "xmp-replace-lang",
            "XMP.jpg",
            ["-XMP:Title=Retitled"],
            [set_tag("Title", "Retitled", "XMP")],
        ),
        xmp_edit(
            "xmp-add-lang",
            "XMP.jpg",
            ["-XMP:Title-fr=Titre"],
            [set_tag("Title-fr", "Titre", "XMP")],
        ),
        xmp_edit("xmp-remove", "XMP.jpg", ["-XMP:Headline="], [remove_tag("Headline", "XMP")]),
        xmp_edit(
            "xmp-remove-struct-sibling",
            "XMP.jpg",
            ["-XMP:Marked="],
            [remove_tag("Marked", "XMP")],
        ),
        xmp_edit(
            "xmp-remove-absent",
            BARE,
            ["-XMP:Headline="],
            [remove_tag("Headline", "XMP")],
            expected="unchanged",
        ),
        xmp_edit(
            "xmp-edit-mwg",
            "MWG.jpg",
            ["-XMP:Rating=5"],
            [set_tag("Rating", "5", "XMP")],
        ),
        xmp_edit(
            "xmp-edit-extended",
            "ExtendedXMP.jpg",
            ["-XMP:Title=x"],
            [set_tag("Title", "x", "XMP")],
        ),
        xmp_edit(
            "xmp-create-extended",
            BARE,
            ["-XMP:Title=t", f"-XMP:Instructions={LONG_TEXT}"],
            [set_tag("Title", "t", "XMP"), set_tag("Instructions", LONG_TEXT, "XMP")],
        ),
        xmp_edit(
            "xmp-sidecar-replace",
            "XMP.xmp",
            ["-XMP:City=Toronto"],
            [set_tag("City", "Toronto", "XMP")],
        ),
        xmp_edit(
            "xmp-sidecar-mixed",
            "XMP.xmp",
            ["-Title=Retitled", "-Subject=only", "-Make=Canon", "-XMP:Rating=2"],
            [
                set_tag("Title", "Retitled"),
                set_tag("Subject", "only"),
                set_tag("Make", "Canon"),
                set_tag("Rating", "2", "XMP"),
            ],
        ),
        xmp_edit(
            "xmp-sidecar-remove",
            "XMP4.xmp",
            ["-XMP:Contributor="],
            [remove_tag("Contributor", "XMP")],
        ),
        # item edits: `+=` appends, `-=` removes matching values, and a set
        # after `-=` takes the first removed place (a list without a match
        # gets it appended, a single value is left alone)
        *(
            xmp_edit(
                f"xmp-items-{name}",
                filename,
                [
                    "-XMP:Subject+=d",
                    "-XMP:Subject-=a",
                    "-XMP:Format-=x",
                    "-XMP:Creator+=me",
                    "-XMP:Rating-=3",
                    "-XMP:Rating=4",
                    "-XMP:Title-=q",
                    "-XMP:Title=n",
                ],
                [
                    add_items("Subject", "d", "XMP"),
                    remove_items("Subject", "a", "XMP"),
                    remove_items("Format", "x", "XMP"),
                    add_items("Creator", "me", "XMP"),
                    remove_items("Rating", "3", "XMP"),
                    set_tag("Rating", "4", "XMP"),
                    remove_items("Title", "q", "XMP"),
                    set_tag("Title", "n", "XMP"),
                ],
                setup=[
                    "-XMP:Subject=a",
                    "-XMP:Subject=b",
                    "-XMP:Format=x",
                    "-XMP:Rating=3",
                    "-XMP:Title=t",
                ],
            )
            for name, filename in (("jpeg", BARE), ("tiff", "ExifTool.tif"))
        ),
        xmp_edit(
            "xmp-items-replace-sidecar",
            "XMP.xmp",
            [
                "-XMP:Subject-=nope",
                "-XMP:Subject=z",
                "-XMP:City-=Kingston",
                "-XMP:City=x",
            ],
            [
                remove_items("Subject", "nope", "XMP"),
                set_tag("Subject", "z", "XMP"),
                remove_items("City", "Kingston", "XMP"),
                set_tag("City", "x", "XMP"),
            ],
        ),
        # `+=` shifts a single number or date, and `-=` shifts a date; the
        # last shift wins over a set and never creates the tag
        xmp_edit(
            "xmp-items-shift-sidecar",
            "XMP.xmp",
            [
                "-XMP:Rating=9",
                "-XMP:Rating+=2",
                "-XMP:CreateDate+=0:0:1 1:0:0",
                "-XMP:ModifyDate-=1:0:0",
                "-XMP:DateTimeOriginal+=0:0:0 0:0:0+2:00",
                "-XMP:FNumber+=1",
                "-XMP:ImageWidth+=1",
            ],
            [
                set_tag("Rating", "9", "XMP"),
                add_items("Rating", "2", "XMP"),
                add_items("CreateDate", "0:0:1 1:0:0", "XMP"),
                remove_items("ModifyDate", "1:0:0", "XMP"),
                add_items("DateTimeOriginal", "0:0:0 0:0:0+2:00", "XMP"),
                add_items("FNumber", "1", "XMP"),
                add_items("ImageWidth", "1", "XMP"),
            ],
            setup=[
                "-XMP:Rating=3",
                "-XMP:CreateDate=2020:01:31 10:20:30.5+01:00",
                "-XMP:ModifyDate=2020:01:01",
                "-XMP:DateTimeOriginal=2020:02:28 23:59:59Z",
                "-XMP:FNumber=2.8",
            ],
        ),
        # flattened structure fields write inside their structures, lists of
        # structures take new items, and a wrong list type is repaired
        *(
            xmp_edit(
                f"xmp-struct-fields-{name}",
                filename,
                [
                    "-XMP:CreatorCity=London",
                    "-XMP:CreatorCountry=FR",
                    "-XMP:HistoryAction+=edited",
                    "-XMP:HistoryWhen=2021:01:01",
                    "-XMP:RegionName+=Bob",
                    "-XMP:ArtworkTitle-de=Mona",
                    "-XMP:DerivedFromAlternatePaths+=p1",
                ],
                [
                    set_tag("CreatorCity", "London", "XMP"),
                    set_tag("CreatorCountry", "FR", "XMP"),
                    add_items("HistoryAction", "edited", "XMP"),
                    set_tag("HistoryWhen", "2021:01:01", "XMP"),
                    add_items("RegionName", "Bob", "XMP"),
                    set_tag("ArtworkTitle-de", "Mona", "XMP"),
                    add_items("DerivedFromAlternatePaths", "p1", "XMP"),
                ],
                setup=[
                    "-XMP:CreatorCity=Paris",
                    "-XMP:CreatorWorkEmail=a@b.c",
                    "-XMP:HistoryAction=created",
                    "-XMP:HistoryWhen=2020:01:01 10:00:00",
                    "-XMP:HistoryAction+=saved",
                ],
            )
            for name, filename in (("sidecar", "XMP.xmp"), ("jpeg", BARE))
        ),
        # whole structures: set, add to and delete from lists of structures,
        # nested structures and lang-alt fields
        *(
            xmp_edit(
                f"xmp-struct-values-{name}",
                filename,
                [
                    "-XMP:CreatorContactInfo={CiAdrCity=Rome}",
                    "-XMP:LocationShown-={City=Paris}",
                    "-XMP:LocationShown+={City=Oslo,CountryName=Norway}",
                    "-XMP:ArtworkOrObject=[{AOTitle=a,AOTitle-de=b},{AOCreator=[x,y]}]",
                    (
                        "-XMP:RegionInfo={AppliedToDimensions={W=10,H=5,Unit=pixel},"
                        "RegionList=[{Area={X=0.5,Y=0.5,W=0.1,H=0.1,Unit=normalized},"
                        "Name=Bob,Type=Face}]}"
                    ),
                    "-XMP:Look={Name=x,Amount=0.5}",
                ],
                [
                    set_tag(
                        "CreatorContactInfo",
                        structure({"CiAdrCity": "Rome"}),
                        "XMP",
                    ),
                    remove_items("LocationShown", structure({"City": "Paris"}), "XMP"),
                    add_items(
                        "LocationShown",
                        structure({"City": "Oslo", "CountryName": "Norway"}),
                        "XMP",
                    ),
                    set_tag(
                        "ArtworkOrObject",
                        [
                            structure({"AOTitle": "a", "AOTitle-de": "b"}),
                            structure({"AOCreator": ["x", "y"]}),
                        ],
                        "XMP",
                    ),
                    set_tag(
                        "RegionInfo",
                        structure({
                            "AppliedToDimensions": structure({"W": "10", "H": "5", "Unit": "pixel"}),
                            "RegionList": [
                                structure({
                                    "Area": structure({
                                        "X": "0.5",
                                        "Y": "0.5",
                                        "W": "0.1",
                                        "H": "0.1",
                                        "Unit": "normalized",
                                    }),
                                    "Name": "Bob",
                                    "Type": "Face",
                                })
                            ],
                        }),
                        "XMP",
                    ),
                    set_tag("Look", structure({"Name": "x", "Amount": "0.5"}), "XMP"),
                ],
                setup=[
                    "-XMP:CreatorCity=Paris",
                    "-XMP:LocationShown={City=Paris}",
                    "-XMP:LocationShown+={City=Rome,CountryName=Italy}",
                ],
            )
            for name, filename in (("sidecar", "XMP.xmp"), ("jpeg", BARE))
        ),
        # a name whose namespaces are all avoided is written in each of them
        xmp_edit(
            "xmp-avoided-names-sidecar",
            "XMP.xmp",
            ["-XMP:Name=x", "-XMP:Manufacturer=y"],
            [set_tag("Name", "x", "XMP"), set_tag("Manufacturer", "y", "XMP")],
        ),
        # a lang-alt shift edits the alternative in its language; without a
        # language it replaces the whole tag, and x-default edits only itself
        xmp_edit(
            "xmp-items-shift-lang-alt-sidecar",
            "XMP.xmp",
            [
                "-XMP:Title-de+=1",
                "-XMP:Description+=1",
                "-XMP:Rights-x-default=9",
            ],
            [
                add_items("Title-de", "1", "XMP"),
                add_items("Description", "1", "XMP"),
                set_tag("Rights-x-default", "9", "XMP"),
            ],
            setup=[
                "-XMP:Title=5",
                "-XMP:Title-de=7",
                "-XMP:Description=2",
                "-XMP:Description-de=3",
                "-XMP:Rights=4",
                "-XMP:Rights-fr=6",
            ],
        ),
        # EXIF `+=` shifts numbers and dates, `-=` shifts dates and otherwise
        # deletes a matching value; a set after it replaces only a match
        *(
            scenario_edit(
                f"exif-items-{name}",
                filename,
                [
                    "-ExposureTime+=0.01",
                    "-ISO+=100",
                    "-ModifyDate+=0:0:1 1:0:0",
                    "-DateTimeOriginal-=0:0:1",
                    "-GPSTimeStamp+=1:0:0",
                    "-Make-=Canon",
                    "-Make=Nikon",
                    "-Software-=other",
                    "-Software=new",
                    "-GPSLatitude+=-0.6",
                    "-ApertureValue+=1",
                ],
                [
                    add_items("ExposureTime", "0.01"),
                    add_items("ISO", 100),
                    add_items("ModifyDate", "0:0:1 1:0:0"),
                    remove_items("DateTimeOriginal", "0:0:1"),
                    add_items("GPSTimeStamp", "1:0:0"),
                    remove_items("Make", "Canon"),
                    set_tag("Make", "Nikon"),
                    remove_items("Software", "other"),
                    set_tag("Software", "new"),
                    add_items("GPSLatitude", "-0.6"),
                    add_items("ApertureValue", "1"),
                ],
                include=("EXIF:", "XMP:"),
                setup=[
                    "-ExposureTime=0.01",
                    "-ISO=100",
                    "-ModifyDate=2020:01:31 10:20:30",
                    "-XMP-xmp:ModifyDate=2020:01:31 10:20:30",
                    "-DateTimeOriginal=2020:01:01 00:00:00",
                    "-GPSTimeStamp=10:20:30",
                    "-Make=Canon",
                    "-Software=old",
                    "-GPSLatitude=54.5",
                    "-ApertureValue=4",
                ],
            )
            for name, filename in (("jpeg", BARE), ("tiff", "ExifTool.tif"))
        ),
        # an IPTC shift also shifts an existing XMP copy
        scenario_edit(
            "xmp-items-iptc-shift",
            BARE,
            ["-Urgency+=2", "-DateCreated-=0:1:0"],
            [add_items("Urgency", 2), remove_items("DateCreated", "0:1:0")],
            include=("IPTC:", "XMP:"),
            setup=[
                "-IPTC:Urgency=3",
                "-XMP-photoshop:Urgency=3",
                "-IPTC:DateCreated=2020:01:01",
                "-XMP-photoshop:DateCreated=2020:01:01 10:00:00",
            ],
        ),
        # an item edit of a name IPTC takes also edits an existing XMP copy
        scenario_edit(
            "xmp-items-iptc-shadow",
            BARE,
            ["-City-=old", "-Keywords+=k"],
            [remove_items("City", "old"), add_items("Keywords", "k")],
            include=("IPTC:", "XMP:"),
            setup=[
                "-IPTC:City=old",
                "-XMP-photoshop:City=old",
                "-IPTC:Keywords=a",
                "-XMP-pdf:Keywords=a",
            ],
        ),
        xmp_edit(
            "xmp-sidecar-noop",
            "XMP.xmp",
            ["-XMP:Headline="],
            [remove_tag("Headline", "XMP")],
            expected="unchanged",
        ),
        icc_edit("icc-embed", BARE, *EMBED_ICC, extra=[ICC_FILE]),
        icc_edit("icc-embed-after-app13", GPS, *EMBED_ICC, extra=[ICC_FILE]),
        icc_edit("icc-replace", "XMP.jpg", *EMBED_ICC, extra=[ICC_FILE]),
        icc_edit("icc-delete", "XMP.jpg", ["-ICC_Profile="], [remove_tag("ICC_Profile")]),
        icc_edit(
            "icc-delete-absent",
            BARE,
            ["-ICC_Profile="],
            [remove_tag("ICC_Profile")],
            expected="unchanged",
        ),
        scenario_edit(
            "jpeg-copy-artist",
            BARE,
            ["-IFD0:Artist"],
            [
                {
                    "edit": "copy",
                    "source": GPS,
                    "source_tag": {"group": "IFD0", "name": "Artist"},
                    "group": "IFD0",
                    "name": "Artist",
                }
            ],
            source=GPS,
        ),
        scenario_edit(
            "mrw-copy-artist",
            "Minolta.mrw",
            ["-IFD0:Artist"],
            [
                {
                    "edit": "copy",
                    "source": GPS,
                    "source_tag": {"group": "IFD0", "name": "Artist"},
                    "group": "IFD0",
                    "name": "Artist",
                }
            ],
            source=GPS,
            metadata="MRW",
            include=("EXIF:IFD0:Artist",),
        ),
        scenario_edit(
            "makernotes-canon-copy-artist",
            "Canon.jpg",
            ["-IFD0:Artist"],
            [
                {
                    "edit": "copy",
                    "source": COMBINED,
                    "source_tag": {"group": "IFD0", "name": "Artist"},
                    "group": "IFD0",
                    "name": "Artist",
                }
            ],
            include=("EXIF:", "MakerNotes:"),
            source=COMBINED,
        ),
    ]


def msf3_cases() -> list[Scenario]:
    filename = "picture-sequence.msf3"
    include = ("File:", "QuickTime:", "Composite:")
    cases = [
        scenario_read(f"msf3-{mode}", filename, f"jpeg-grouped-{mode}", include=include, exclude=())
        for mode in ("numeric", "display")
    ]
    cases.append(
        scenario_edit(
            "msf3-write-refused",
            filename,
            ["-XMP-dc:Title=Sequence"],
            [set_tag("Title", "Sequence", "XMP")],
            expected="rejected",
            include=include,
            exclude=(),
        )
    )
    for scenario in cases:
        scenario.case["metadata"] = "QuickTime"
        scenario.case["fixtures"] = [f"{TEST_DATA}/{filename}"]
    return cases


def onp_cases() -> list[Scenario]:
    filename = "adjustments.onp"
    include = ("File:", "JSON:")
    # SettingsData stays opaque in Metagambar. The reference expands the plist.
    exclude = ("JSON:ON1_SettingsData",)
    cases = [
        scenario_read(f"onp-{mode}", filename, f"jpeg-unstructured-{mode}", include=include, exclude=exclude)
        for mode in ("display", "numeric")
    ]
    cases.append(
        scenario_edit(
            "onp-write-refused",
            filename,
            ["-XMP:Title=Image"],
            [set_tag("Title", "Image", "XMP")],
            expected="rejected",
            include=include,
            exclude=exclude,
        )
    )
    for scenario in cases:
        scenario.case["fixtures"] = [f"{TEST_DATA}/{filename}"]
    return cases


def imaging_xml_cases() -> list[Scenario]:
    cases = []
    for filename in ("ZISRAW.czi", "microscopy.lif", "adjustments.nka", "settings.cos", "settings.newer"):
        name = Path(filename).suffix[1:]
        reads = [
            scenario_read(
                f"{name}-{mode}",
                filename,
                f"jpeg-unstructured-{mode}",
                include=("File:", "XML:"),
                exclude=(),
                metadata=name.upper(),
            )
            for mode in ("numeric", "display")
        ]
        reads.append(
            scenario_edit(
                f"{name}-write-refused",
                filename,
                ["-XMP:Title=Image"],
                [set_tag("Title", "Image", "XMP")],
                expected="rejected",
                metadata=name.upper(),
            )
        )
        if f"{TEST_DATA}/{filename}" in LOCAL_FIXTURES:
            for scenario in reads:
                scenario.case["fixtures"] = [f"{TEST_DATA}/{filename}"]
        cases.extend(reads)
    cases.append(
        scenario_read("czi-xml", "ZISRAW.czi", "binary", selector={"name": "XML", "group": "XML"}, metadata="CZI")
    )
    return cases


def flir_cases() -> list[Scenario]:
    """The synthetic FLIR files of tools/mk_flir_fixtures.py. The reference
    prints a Perl reference address for PaintImage, so it is skipped."""
    cases = [
        scenario_read(
            f"flir-{kind}-{mode}",
            f"thermal.{kind}",
            f"jpeg-grouped-{mode}",
            include=("File:", "FLIR:", "Composite:"),
            exclude=("FLIR:PaintImage",),
            metadata=kind.upper(),
        )
        for kind in ("fff", "seq")
        for mode in ("numeric", "display")
    ]
    cases.append(
        scenario_read(
            "flir-fff-raw-thermal-image",
            "thermal.fff",
            "binary",
            selector={"name": "RawThermalImage", "group": "FLIR"},
            metadata="FFF",
        )
    )
    cases.append(
        scenario_edit(
            "flir-fff-write-refused",
            "thermal.fff",
            ["-XMP:Title=Thermal"],
            [set_tag("Title", "Thermal", "XMP")],
            expected="rejected",
            metadata="FFF",
        )
    )
    for scenario in cases:
        filename = scenario.case["args"][-1]
        scenario.case["fixtures"] = [f"{TEST_DATA}/{filename}"]
        # an FFF thermal image is FileType FLIR, unlike Hasselblad FFF
        scenario.case["extension"], scenario.case["format"] = (
            ("FFF", "FLIR") if filename.endswith(".fff") else ("SEQ", "SEQ")
        )
    return cases


def dicom_cases() -> list[Scenario]:
    include = ("File:", "DICOM:")
    cases = []
    for name, filename in (
        ("dicom", "DICOM.dcm"),
        ("acr", "synthetic.acr"),
        ("dicom-implicit-le", "implicit-le.dcm"),
        ("dicom-explicit-be", "explicit-be.dcm"),
        ("dicom-deflated", "deflated.dcm"),
    ):
        reads = [
            scenario_read(
                f"{name}-{mode}",
                filename,
                f"jpeg-grouped-{mode}",
                include=include,
                exclude=(),
                metadata="DICOM",
            )
            for mode in ("numeric", "display")
        ]
        if name in ("dicom", "acr"):
            reads.append(
                scenario_edit(
                    f"{name}-write-refused",
                    filename,
                    ["-XMP:Title=Medical Image"],
                    [set_tag("Title", "Medical Image", "XMP")],
                    expected="rejected",
                    metadata="DICOM",
                )
            )
        if name == "dicom":
            reads.append(
                scenario_read(
                    "dicom-pixel-data",
                    filename,
                    "binary",
                    selector={"name": "PixelData", "group": "DICOM"},
                    metadata="DICOM",
                )
            )
        else:
            for scenario in reads:
                scenario.case["fixtures"] = [f"{TEST_DATA}/{filename}"]
        cases.extend(reads)
    return cases


def comparison_value(value: Any) -> Any:
    if isinstance(value, dict) and "list" in value:
        return [structure_value(item) for item in value["list"]]
    if isinstance(value, dict):
        return structure_value(value)
    if isinstance(value, list):
        return " ".join(comparison_value(item) for item in value)
    if isinstance(value, float):
        return format(value, ".15g")
    return value


def structure_value(value: Any) -> Any:
    # nested lists and structure fields keep their shape; scalars compare as text
    if isinstance(value, dict) and "list" in value:
        return [structure_value(item) for item in value["list"]]
    if isinstance(value, dict):
        return {"fields": [[name, structure_value(item)] for name, item in value["fields"]]}
    if isinstance(value, float):
        return format(value, ".15g")
    return value


def selected(key: str, selectors: tuple[str, ...]) -> bool:
    # a selector ending with ":" matches a whole group prefix
    return key in selectors or any(key.startswith(item) for item in selectors if item.endswith(":"))


def duplicate_key(key: str) -> str:
    parts = key.rsplit(":", 2)
    if len(parts) == 3 and parts[1].startswith("Copy") and parts[1][4:].isdigit():
        return f"{parts[0]}:{parts[2]}"
    return key


def project(observation: dict[str, Any], scenario: Scenario, *, native: bool = False) -> None:
    if scenario.deferred_diagnostics:
        observation["diagnostics"] = [
            line for line in observation["diagnostics"] if line not in scenario.deferred_diagnostics
        ]
    if observation.get("readback") is not None:
        project(observation["readback"], scenario, native=native)
    if "tags" in observation:
        observation["tags"] = [
            [key, comparison_value(value) if native else value]
            for stored, value in observation["tags"]
            for key in (duplicate_key(stored),)
            if not selected(key, scenario.exclude) and (not scenario.include or selected(key, scenario.include))
        ]
        if native and scenario.case["extension"] == "PSP":
            # ExifTool's default ASCII decoding substitutes '?' in these fields.
            for tag in observation["tags"]:
                if tag[0] in ("EXIF:IFD0:Copyright", "PSP:Copyright") and isinstance(tag[1], str):
                    tag[1] = tag[1].encode("ascii", "replace").decode("ascii")
        if scenario.case["id"] in ("jp2-xml-numeric", "jp2-xml-display"):
            # The JSON reference serializes the extra copies after the main groups.
            observation["tags"].sort(key=lambda entry: entry[0])
        if scenario.case["format"] == "FITS":
            # ExifTool JSON moves repeated cards out of their physical order.
            observation["tags"].sort()
        if scenario.case["format"] == "LIF":
            observation["tags"] = [
                [key, value[0] if key == "XML:TimeStampList" and isinstance(value, list) and len(value) == 1 else value]
                for key, value in observation["tags"]
            ]


def without_exif(data: bytes, *, trailer_changes: bool = False, jfif: bool = False) -> bytes:
    # Compare every marker except the rewritten EXIF APP1, Photoshop APP13,
    # ICC APP2 and XMP APP1, and all bytes from the first scan onwards.
    if not data.startswith(b"\xff\xd8"):
        # a sidecar is compared whole through the output digests
        return b""
    position = 2
    output = bytearray(data[:position])
    while position + 4 <= len(data) and data[position] == 0xFF:
        marker = data[position + 1]
        if marker in (0xDA, 0xD9):
            break
        size = int.from_bytes(data[position + 2 : position + 4], "big")
        end = position + 2 + size
        if size < 2 or end > len(data):
            raise ValueError("invalid fixture segment")
        exif = marker == 0xE1 and data.startswith(b"Exif\0\0", position + 4)
        irb = marker == 0xED and data.startswith(b"Photoshop 3.0\0", position + 4)
        icc = marker == 0xE2 and data.startswith(b"ICC_PROFILE\0", position + 4)
        xmp = marker == 0xE1 and any(
            data.startswith(header, position + 4)
            for header in (
                b"http://ns.adobe.com/xap/1.0/\0",
                b"http://ns.adobe.com/xmp/extension/\0",
            )
        )
        density = jfif and marker == 0xE0 and data.startswith(b"JFIF\0", position + 4)
        if not (exif or irb or icc or xmp or density):
            output.extend(data[position:end])
        position = end
    end = len(data)
    if data[-12:-9] == b"AXS" and data[-9:-8] in (b"!", b"*"):
        # an AFCP trailer is written again at its new offset
        end = int.from_bytes(data[-8:-4], "big" if data[-9:-8] == b"!" else "little")
    if trailer_changes:
        if data[end - 4 : end] == b"\xa1\xb2\xc3\xd4":
            while data[end - 4 : end] == b"\xa1\xb2\xc3\xd4":
                size = int.from_bytes(data[end - 8 : end - 4], "big")
                if not 10 <= size <= end - position:
                    raise ValueError("invalid FotoStation record in fixture")
                end -= size
        image_end = data.find(b"\xff\xd9", position, end)
        if image_end == -1:
            raise ValueError("missing JPEG end of image in fixture")
        end = image_end + 2
    output.extend(data[position:end])
    return bytes(output)


def tiff_payload(data: bytes) -> tuple[bytes, ...]:
    """Extract strips, tiles and JPEG previews from every image IFD."""
    order = "little" if data.startswith(b"II") else "big"

    def integer(at: int, size: int) -> int:
        if at < 0 or at + size > len(data):
            raise ValueError("TIFF field is outside the file")
        return int.from_bytes(data[at : at + size], order)

    pairs = ((0x111, 0x117), (0x144, 0x145), (0x201, 0x202))
    fields = {0x14A, *(tag for pair in pairs for tag in pair)}
    todo = [integer(4, 4)]
    seen = set()
    payload = []
    while todo:
        directory = todo.pop()
        if not directory:
            continue
        if directory in seen:
            raise ValueError("repeated TIFF image directory")
        seen.add(directory)
        entries = integer(directory, 2)
        values: dict[int, list[int]] = {}
        for index in range(entries):
            entry = directory + 2 + 12 * index
            tag = integer(entry, 2)
            if tag not in fields:
                continue
            size = {3: 2, 4: 4, 13: 4}[integer(entry + 2, 2)]
            count = integer(entry + 4, 4)
            start = entry + 8 if size * count <= 4 else integer(entry + 8, 4)
            values[tag] = [integer(start + index * size, size) for index in range(count)]
        for offset_tag, size_tag in pairs:
            for start, size in zip(values.get(offset_tag, ()), values.get(size_tag, ()), strict=True):
                if start + size > len(data):
                    raise ValueError("TIFF image data is outside the file")
                payload.append(data[start : start + size])
        todo.append(integer(directory + 2 + 12 * entries, 4))
        todo.extend(reversed(values.get(0x14A, ())))
    return tuple(payload)


def mrw_payload(data: bytes) -> tuple[bytes, ...]:
    """Verify the sensor bytes and every non-TTW segment independently."""
    end = 8 + int.from_bytes(data[4:8], "big")
    position = 8
    payload = []
    while position < end:
        size = int.from_bytes(data[position + 4 : position + 8], "big")
        next_position = position + 8 + size
        if next_position > end or end > len(data):
            raise ValueError("MRW segment extends outside the metadata area")
        if data[position : position + 4] != b"\0TTW":
            payload.append(data[position:next_position])
        position = next_position
    payload.append(data[end:])
    return tuple(payload)


def bmff_boxes(data: bytes) -> Iterator[tuple[bytes, bytes]]:
    position = 0
    while position + 8 <= len(data):
        size = int.from_bytes(data[position : position + 4], "big")
        kind = data[position + 4 : position + 8]
        start = position + 8
        if size == 1:
            size = int.from_bytes(data[start : start + 8], "big")
            start += 8
        end = position + size if size else len(data)
        if not start <= end <= len(data):
            raise ValueError("invalid ISO BMFF fixture box size")
        yield kind, data[start:end]
        position = end


def heif_media(data: bytes) -> dict[int, bytes]:
    """The stored bytes of every HEIF item that is not EXIF or XMP metadata."""
    meta = next(body for kind, body in bmff_boxes(data) if kind == b"meta")
    boxes = dict(bmff_boxes(meta[4:]))

    def number(raw, at, size):
        return int.from_bytes(raw[at : at + size], "big")

    kinds = {}
    iinf = boxes[b"iinf"]
    for kind, infe in bmff_boxes(iinf[(6 if iinf[0] == 0 else 8) :]):
        if kind == b"infe" and infe[0] >= 2:
            width = 2 if infe[0] == 2 else 4
            kinds[number(infe, 4, width)] = infe[4 + width + 2 : 4 + width + 6]
    iloc = boxes[b"iloc"]
    version = iloc[0]
    offset_size, length_size = iloc[4] >> 4, iloc[4] & 15
    base_size, index_size = iloc[5] >> 4, (iloc[5] & 15 if version else 0)
    id_size = 4 if version == 2 else 2
    at = 6
    count = number(iloc, at, id_size)
    at += id_size
    media = {}
    for _ in range(count):
        item = number(iloc, at, id_size)
        at += id_size
        method = number(iloc, at, 2) & 15 if version else 0
        at += 2 if version else 0
        at += 2  # data reference index
        base = number(iloc, at, base_size)
        at += base_size
        extents = number(iloc, at, 2)
        at += 2
        chunks = []
        for _ in range(extents):
            at += index_size
            offset = number(iloc, at, offset_size)
            length = number(iloc, at + offset_size, length_size)
            at += offset_size + length_size
            chunks.append(data[base + offset : base + offset + length] if method == 0 else b"")
        if kinds.get(item) not in (b"Exif", b"mime"):
            media[item] = b"".join(chunks)
    return media


def mini_image_payload(data: bytes) -> tuple[bytes, bytes]:
    """Extract the image and its codec configuration in the pinned Mini.avif profile."""
    mini = next(body for kind, body in bmff_boxes(data) if kind == b"mini")
    prefix = int.from_bytes(mini[:16], "big")
    position = 0

    def take(width: int) -> int:
        nonlocal position
        position += width
        return (prefix >> (128 - position)) & ((1 << width) - 1)

    if take(8) != 8:
        raise ValueError("expected the pinned simple SlimHEIF header")
    icc, exif, xmp = take(1), take(1), take(1)
    if take(6) != 16:
        raise ValueError("expected the pinned SlimHEIF dimension flags")
    take(17)
    metadata_width = 20 if (icc or exif or xmp) and take(1) else 10
    codec_width = 12 if take(1) else 3
    image_width = 28 if take(1) else 15
    icc_size = take(metadata_width) + 1 if icc else 0
    config_size, image_size = take(codec_width), take(image_width) + 1
    if exif or xmp:
        take(1 + metadata_width * (exif + xmp))
    start = (position + 7) // 8
    image = start + config_size + icc_size
    return mini[start : start + config_size], mini[image : image + image_size]


def boxed_codestream(data: bytes) -> tuple[bytes, ...]:
    if data.startswith(b"\xff\x0a"):
        return (data,)
    return tuple(body for kind, body in bmff_boxes(data) if kind in (b"jp2c", b"jxlc", b"jxlp", b"jbrd"))


def psd_payload(data: bytes) -> tuple[bytes, bytes, bytes]:
    """The header, colour mode data, and the layers and image data after the
    image resources, without a PhotoMechanic trailer."""
    color = 30 + int.from_bytes(data[26:30], "big")
    resources = color + 4 + int.from_bytes(data[color : color + 4], "big")
    rest = data[resources:]
    if rest.endswith(b"cbipcbbl"):
        rest = rest[: -12 - int.from_bytes(rest[-12:-8], "big")]
    return data[:26], data[30:color], rest


def flif_payload(data: bytes) -> bytes:
    def integer(at: int) -> tuple[int, int]:
        value = 0
        while True:
            byte = data[at]
            value = value * 128 + (byte & 127)
            at += 1
            if byte < 128:
                return value, at

    at = 6
    for _ in range(3 if data[4] > ord("H") else 2):
        _, at = integer(at)
    header = data[:at]
    while data[at] >= 32:
        size, at = integer(at + 4)
        at += size
    return header + data[at:]


def gif_payload(data: bytes) -> tuple[bytes, ...]:
    def table(flags: int) -> int:
        return 6 << (flags & 7) if flags & 128 else 0

    position = 13 + table(data[10])
    payload = [data[:position]]
    while data[position] != 0x3B:
        start = position
        marker = data[position]
        if marker == 0x2C:
            position += 11 + table(data[position + 9])
        elif marker == 0x21:
            position += 2
        else:
            raise ValueError("invalid GIF fixture block")
        while data[position]:
            position += 1 + data[position]
        position += 1
        app_id = data[start + 3 : start + 14]
        if marker == 0x2C or (data[start + 1] != 0xFE and app_id not in (b"XMP DataXMP", b"ICCRGBG1012")):
            payload.append(data[start:position])
    return (*payload, data[position:])


def png_payload(data: bytes) -> tuple[bytes, ...]:
    chunks = []
    position = 8
    while position + 12 <= len(data):
        size = int.from_bytes(data[position : position + 4], "big")
        kind = data[position + 4 : position + 8]
        end = position + 12 + size
        if kind in (b"IHDR", b"PLTE", b"IDAT", b"acTL", b"fcTL", b"fdAT", b"IEND"):
            chunks.append(data[position:end])
        position = end
        if kind == b"IEND":
            break
    return tuple(chunks)


def webp_payload(data: bytes) -> tuple[bytes, ...]:
    chunks = []
    position = 12
    while position + 8 <= len(data):
        kind = data[position : position + 4]
        size = int.from_bytes(data[position + 4 : position + 8], "little")
        end = position + 8 + size + size % 2
        if kind not in (b"VP8X", b"EXIF", b"XMP ", b"XMP\0", b"ICCP"):
            chunks.append(data[position:end])
        position = end
    return tuple(chunks)


def invoke(
    adapter: Path, scratch: Path, *, timezone: str = "UTC", **request: Any
) -> subprocess.CompletedProcess[bytes]:
    process = subprocess.run(
        [adapter],
        cwd=scratch,
        input=json.dumps(request).encode(),
        env={**os.environ, "TZ": timezone},
        capture_output=True,
        timeout=30,
        check=False,
    )
    if process.returncode != 0:
        raise ValueError(process.stderr.decode().strip())
    return process


def candidate_observation(scenario: Scenario, adapter: Path, scratch: Path) -> dict[str, Any]:
    case = scenario.case
    filename = Path(case["fixtures"][0]).name
    if case["operation"] == "read":
        process = invoke(
            adapter,
            scratch,
            operation="read",
            path=filename,
            profile=case["profile"],
            selector=scenario.binary,
            unknown_tags=case.get("unknown_tags", False),
        )
        if scenario.binary is None:
            return json.loads(process.stdout)
        return {
            "outcome": "read",
            "diagnostics": process.stderr.decode().splitlines(),
            "binary": {
                "bytes": len(process.stdout),
                "sha256": hashlib.sha256(process.stdout).hexdigest(),
            },
        }

    target = scratch / filename
    staged = scratch / "staged.jpeg"
    process = invoke(
        adapter,
        scratch,
        timezone=scenario.timezone,
        operation="write",
        path=filename,
        output=staged.name,
        edits=scenario.edits,
        wrap_jxl_codestream=case["id"].startswith("jxl-wrap-"),
    )
    changed = json.loads(process.stdout)
    if changed == "rejected":
        if staged.exists():
            raise ValueError("native writer produced output while rejecting an edit")
        readback = invoke(
            adapter,
            scratch,
            operation="read",
            path=filename,
            profile=case["readback_profile"],
        )
        return {
            "outcome": "rejected",
            "diagnostics": process.stderr.decode().splitlines(),
            "outputs": {path.name: output_digest(path) for path in sorted(scratch.iterdir())},
            "readback": json.loads(readback.stdout),
        }
    original = target.read_bytes()
    result = staged.read_bytes()
    trailer_changes = (
        case["id"]
        in (
            "trailer-afcp-iptc",
            "trailer-fotostation-iptc",
            "trailer-delete",
            "jpeg-mpf-exiftool-iptc",
            "jpeg-mie-meta-blocks",
        )
        or case["id"].startswith("photoshop-jpeg-")
        or case["id"] in ("jfif-unit-shadow", "jfif-xresolution-shadow")
    )
    jfif = case["id"].startswith("jfif-") or case["id"] == "photoshop-jpeg-xresolution"
    if without_exif(original, trailer_changes=trailer_changes, jfif=jfif) != without_exif(
        result, trailer_changes=trailer_changes, jfif=jfif
    ):
        raise ValueError("native writer changed an unrelated segment or scan bytes")
    if case["format"] in ("TIFF", "DNG") and tiff_payload(original) != tiff_payload(result):
        raise ValueError("native writer changed a TIFF image strip or tile")
    if case["format"] == "MRW" and mrw_payload(original) != mrw_payload(result):
        raise ValueError("native writer changed MRW sensor data or an unrelated segment")
    if case["extension"] == "WEBP" and webp_payload(original) != webp_payload(result):
        raise ValueError("native writer changed an unrelated WebP chunk")
    if case["extension"] == "PNG" and png_payload(original) != png_payload(result):
        raise ValueError("native writer changed a PNG image or frame chunk")
    if case["extension"] == "GIF" and gif_payload(original) != gif_payload(result):
        raise ValueError("native writer changed a GIF image or control block")
    if case["extension"] == "PPM" and original[-192:] != result[-192:]:
        raise ValueError("native writer changed the upstream PPM fixture's raster")
    if case["extension"] == "PSD" and psd_payload(original) != psd_payload(result):
        raise ValueError("native writer changed the Photoshop layers or image data")
    if case["extension"] == "FLIF" and flif_payload(original) != flif_payload(result):
        raise ValueError("native writer changed the FLIF image stream")
    if case["extension"] in ("JP2", "JXL") and boxed_codestream(original) != boxed_codestream(result):
        raise ValueError("native writer changed a JP2 or JXL codestream")
    if case["extension"] == "HEIC" and heif_media(original) != heif_media(result):
        raise ValueError("native writer changed the HEIF image media")
    if case["format"] == "MIF3" and mini_image_payload(original) != mini_image_payload(result):
        raise ValueError("native writer changed the SlimHEIF image or its codec configuration")
    if not changed and original != result:
        raise ValueError("native writer changed a file during a no-op")
    if scenario.backup and changed:
        target.rename(target.with_name(f"{filename}_original"))
    staged.replace(target)
    readback = invoke(
        adapter,
        scratch,
        operation="read",
        path=filename,
        profile=case["readback_profile"],
    )
    return {
        "outcome": "updated" if changed else "unchanged",
        "diagnostics": process.stderr.decode().splitlines(),
        "outputs": {path.name: output_digest(path) for path in sorted(scratch.iterdir())},
        "readback": json.loads(readback.stdout),
    }


# native RAW reads compare every tag; the entries here are reference deltas
# still open, each named in docs/deferred.md
NATIVE_RAW_DEFERRED: dict[str, tuple[str, ...]] = {}
# the reference's FileType where the extension does not name it
NATIVE_RAW_TYPES = {
    "1958.tif": "Canon 1D RAW",
    "2465.tif": "TIFF",
    "2857.ori": "ORF",
    "3255.arq": "ARW",
    "3978.dng": "JPEG",
}


def native_raw_cases(pins: dict[str, dict[str, str]]) -> list[Scenario]:
    cases = []
    for path in pins:
        stem = Path(path).name.replace(".", "-")
        for mode in ("numeric", "display"):
            scenario = scenario_read(
                f"native-raw-{stem}-{mode}",
                Path(path).name,
                f"jpeg-grouped-{mode}",
                include=(),
                exclude=("ExifTool:ExifToolVersion", *NATIVE_RAW_DEFERRED.get(Path(path).name, ())),
            )
            scenario.case["fixtures"] = [path]
            scenario.case["extension"] = Path(path).suffix[1:].upper()
            scenario.case["format"] = NATIVE_RAW_TYPES.get(Path(path).name, scenario.case["extension"])
            cases.append(scenario)
        for suffix, tag, group in {
            "1347-dcr": (("image-expansion-table", "ImageExpansionTable", "MakerNotes"),),
            "1958-tif": (
                ("tone-curve-table", "ToneCurveTable", "MakerNotes"),
                ("white-balance-table", "WhiteBalanceTable", "MakerNotes"),
                ("tone-curve-matching", "ToneCurveMatching", "MakerNotes"),
            ),
            "3381-nrw": (("thumbnailimage", "ThumbnailImage", "IFD0"), ("otherimage", "OtherImage", "SubIFD")),
            "3668-srw": (
                ("previewimage", "PreviewImage", "MakerNotes"),
                ("thumbnailimage", "ThumbnailImage", "SubIFD"),
            ),
            "7317-dng": (("linearization", "LinearizationTable", "IFD0"),),
        }.get(stem, ()):
            scenario = scenario_read(
                f"native-raw-{stem}-{suffix}",
                Path(path).name,
                "binary",
                selector={"name": tag, "group": group},
            )
            scenario.case["fixtures"] = [path]
            cases.append(scenario)
        if stem == "7795-mrw":
            scenario = scenario_edit(
                "native-raw-7795-mrw-artist",
                Path(path).name,
                ["-IFD0:Artist=MRW"],
                [set_tag("Artist", "MRW", "IFD0")],
                metadata="MRW",
                include=("EXIF:IFD0:Artist",),
            )
            scenario.case["fixtures"] = [path]
            cases.append(scenario)
    return cases


def brotli_cases() -> list[Scenario]:
    return [
        *[
            scenario_read(
                f"jxl-brotli-{mode}",
                "JXL2.jxl",
                f"jpeg-grouped-{mode}",
                include=JP2_READ,
                metadata="JXL Brotli",
            )
            for mode in ("numeric", "display")
        ],
        scenario_edit(
            "jxl-brotli-edit",
            "JXL2.jxl",
            ["-Artist=A", "-XMP:Title=Box"],
            [set_tag("Artist", "A"), set_tag("Title", "Box", "XMP")],
            metadata="JXL Brotli",
            include=JP2_READ,
        ),
        scenario_edit(
            "jxl-brotli-clear-exif",
            "JXL2.jxl",
            ["-EXIF:all="],
            [{"edit": "clear"}],
            metadata="JXL Brotli",
            include=JP2_READ,
        ),
        scenario_edit(
            "jxl-brotli-delete",
            "JXL2.jxl",
            ["-XMP:Subject="],
            [remove_tag("Subject", "XMP")],
            metadata="JXL Brotli",
            include=JP2_READ,
        ),
    ]


def main() -> int:
    parser = argparse.ArgumentParser(description="Compare the native JPEG/EXIF slice with ExifTool 13.64")
    name = "jpeg_conformance.exe" if os.name == "nt" else "jpeg_conformance"
    parser.add_argument("--adapter", type=Path, default=REPO / "target/debug/examples" / name)
    parser.add_argument("--reference", type=Path, default=REFERENCE)
    parser.add_argument("--output", type=Path, default=RESULTS / "jpeg")
    parser.add_argument("--case", action="append", default=[], help="select a case ID, repeat for more")
    parser.add_argument(
        "--with-brotli",
        action="store_true",
        help="include cases requiring the Perl Brotli modules",
    )
    parser.add_argument(
        "--with-makernotes",
        action="store_true",
        help="include reads of pinned camera samples from the MakerNote corpus",
    )
    parser.add_argument(
        "--with-native-raw",
        action="store_true",
        help="include full grouped reads of the pinned native RAW captures",
    )
    parser.add_argument("--corpus", type=Path, default=CORPUS)
    options = parser.parse_args()
    adapter = options.adapter.resolve()
    if not adapter.is_file():
        parser.error("build the adapter with cargo build -p metagambar --example jpeg_conformance")
    try:
        oracle = Oracle(options.reference)
        pins = {row["path"]: row for row in tsv("upstream-fixtures.tsv")}
        cases = [*scenarios(), *carrier_matrix()]
        if options.with_brotli:
            probe = oracle.run(
                ("-MIO::Compress::Brotli", "-MIO::Uncompress::Brotli", "-e", "1"),
                oracle.root,
            )
            if probe.returncode:
                raise ReferenceError(
                    "--with-brotli requires IO::Compress::Brotli and "
                    "IO::Uncompress::Brotli on Perl's search path. "
                    "Set PERL5LIB to their installation directory."
                )
            cases.extend(brotli_cases())
        corpus_pins = {}
        if options.with_makernotes:
            corpus_pins = {row["path"]: row for row in tsv("makernotes-reads.tsv")}
            for path in corpus_pins:
                filename = Path(path).name
                for mode in ("numeric", "display"):
                    scenario = scenario_read(
                        f"makernotes-corpus-{Path(filename).stem.lower()}-{mode}",
                        filename,
                        f"jpeg-grouped-{mode}",
                        include=("MakerNotes:",),
                    )
                    scenario.case["fixtures"] = [path]
                    cases.append(scenario)
                if filename == "SonyMHS-TS20.jpg":
                    scenario = scenario_read(
                        "makernotes-corpus-sonymhs-ts20-text",
                        filename,
                        "binary",
                        selector={"name": "TextInfo1", "group": "MakerNotes"},
                        deferred_diagnostics=(
                            "Warning: [minor] Error reading PreviewImage from file - SonyMHS-TS20.jpg",
                        ),
                    )
                    scenario.case["fixtures"] = [path]
                    cases.append(scenario)
        if options.with_native_raw:
            native_pins = {row["path"]: row for row in tsv("native-raw.tsv")}
            corpus_pins.update(native_pins)
            cases.extend(native_raw_cases(native_pins))
        unknown = set(options.case) - {scenario.case["id"] for scenario in cases}
        if unknown:
            raise ValueError(f"unknown JPEG case IDs: {', '.join(sorted(unknown))}")

        reference_cases = []
        candidate_cases = []
        for scenario in cases:
            case = scenario.case
            if options.case and case["id"] not in options.case:
                continue
            if case["fixtures"][0] in corpus_pins:
                root, selected_pins = options.corpus, corpus_pins
            elif case["fixtures"][0] in LOCAL_FIXTURES:
                root, selected_pins = REPO, LOCAL_FIXTURES
            else:
                root, selected_pins = oracle.root, pins
            case_oracle = (
                oracle
                if scenario.timezone == oracle.env["TZ"]
                else Oracle(options.reference, timezone=scenario.timezone)
            )
            reference = capture_case(case, case_oracle, root, selected_pins)
            if scenario.timezone != oracle.env["TZ"]:
                reference["capability"]["timezone"] = scenario.timezone
            reference["capability"]["include_tags"] = scenario.include
            reference["capability"]["exclude_tags"] = scenario.exclude
            reference["capability"]["deferred_diagnostics"] = scenario.deferred_diagnostics
            reference_cases.append(reference)
            if reference["status"] != "captured":
                print(
                    f"{case['id']}: {reference['status']} {reference['detail']}",
                    file=sys.stderr,
                )
                candidate_cases.append({"id": case["id"], "status": "reference_unavailable"})
                continue
            project(reference["observation"], scenario)
            candidate = {key: reference[key] for key in ("id", "capability", "inputs")}
            with TemporaryDirectory(prefix="metagambar-native-") as directory:
                scratch = Path(directory)
                for filename in case["fixtures"]:
                    source = root / filename
                    staged = scratch / source.name
                    shutil.copyfile(source, staged)
                    if digest(staged) != reference["inputs"][filename]:
                        raise ValueError(f"candidate fixture changed after reference capture: {filename}")
                # the candidate starts from the reference's prepared file, so only the step under test differs
                if "setup" in case and prepare(case, case_oracle, scratch) != reference["prepared"]:
                    raise ValueError(f"setup produced a different file than at reference capture: {case['id']}")
                try:
                    observation = candidate_observation(scenario, adapter, scratch)
                    project(observation, scenario, native=True)
                    candidate.update(status="captured", observation=observation)
                except (OSError, ValueError, subprocess.TimeoutExpired) as exc:
                    print(f"{case['id']}: {exc}", file=sys.stderr)
                    candidate.update(status="candidate_error", detail=str(exc))
            candidate_cases.append(candidate)
        reference_path = options.output / "reference.json"
        candidate_path = options.output / "candidate.json"
        write_json(
            reference_path,
            {
                "schema_version": SCHEMA_VERSION,
                "oracle_version": VERSION,
                "environment": reference_environment(oracle),
                "cases": reference_cases,
            },
        )
        write_json(candidate_path, {"schema_version": SCHEMA_VERSION, "cases": candidate_cases})
        return compare(reference_path, candidate_path)
    except (OSError, ReferenceError, ValueError) as exc:
        print(exc, file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
