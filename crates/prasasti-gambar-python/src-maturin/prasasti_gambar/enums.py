"""String enums accepted by the metadata API."""

from __future__ import annotations

from enum import StrEnum

__all__ = [
    "EditOutcome",
    "KeepIcc",
    "MetadataByteOrder",
    "MetadataGroup",
    "SidecarFormat",
]


class MetadataByteOrder(StrEnum):
    """Byte order for newly created EXIF directories."""

    BIG = "big"
    LITTLE = "little"


class SidecarFormat(StrEnum):
    """Metadata-only sidecar output formats."""

    XMP = "xmp"
    EXIF = "exif"
    EXV = "exv"
    ICC = "icc"
    MIE = "mie"


class KeepIcc(StrEnum):
    """Policy for keeping embedded ICC profiles when stripping metadata."""

    NONE = "none"
    ALL = "all"
    FOREIGN = "foreign"


class EditOutcome(StrEnum):
    """Per-edit result reported after rewriting or sidecar creation."""

    APPLIED = "applied"
    ABSENT = "absent"


class MetadataGroup(StrEnum):
    """Metadata groups exposed by prasasti-gambar."""

    FILE = "File"
    SYSTEM = "System"
    JFIF = "JFIF"
    JFXX = "JFXX"
    IFD0 = "IFD0"
    GEO_TIFF = "GeoTiff"
    IFD1 = "IFD1"
    SUB_IFD = "SubIFD"
    EXIF_IFD = "ExifIFD"
    GPS = "GPS"
    INTEROP_IFD = "InteropIFD"
    IPTC = "IPTC"
    PHOTOSHOP = "Photoshop"
    ICC_PROFILE = "ICC_Profile"
    ICC_HEADER = "ICC-header"
    ICC_VIEW = "ICC-view"
    ICC_MEAS = "ICC-meas"
    ICC_CHRM = "ICC-chrm"
    ICC_CICP = "ICC-cicp"
    ICC_CLRT = "ICC-clrt"
    ICC_META = "ICC-meta"
    XMP = "XMP"
    XML = "XML"
    MPF = "MPF"
    RIFF = "RIFF"
    PNG = "PNG"
    MNG = "MNG"
    RADIANCE = "Radiance"
    OPEN_EXR = "OpenEXR"
    DICOM = "DICOM"
    FITS = "FITS"
    ITC = "ITC"
    JSON = "JSON"
    GIMP = "GIMP"
    MIFF = "MIFF"
    PSP = "PSP"
    PHOTO_CD = "PhotoCD"
    FLASH_PIX = "FlashPix"
    SONY = "Sony"
    MAKER_NOTES = "MakerNotes"
    EXIF_TOOL = "ExifTool"
    SVG = "SVG"
    JUMBF = "JUMBF"
    GIF = "GIF"
    JPEG2000 = "Jpeg2000"
    QUICK_TIME = "QuickTime"
    MINI = "Mini"
    TRAILER = "Trailer"
    AFCP = "AFCP"
    PRINT_IM = "PrintIM"
    FOTO_STATION = "FotoStation"
    PHOTO_MECHANIC = "PhotoMechanic"
    VIVO = "Vivo"
    SAMSUNG = "Samsung"
    PANASONIC_RAW = "PanasonicRaw"
    RAF = "RAF"
    FLIR = "FLIR"
    LYTRO = "Lytro"
    SIGMA_RAW = "SigmaRaw"
    AVI1 = "AVI1"
    OCAD = "Ocad"
    APP2 = "APP2"
    JPS = "JPS"
    SCALADO = "Scalado"
    NITF = "NITF"
    SPIFF = "SPIFF"
    AROT = "AROT"
    JPEG_HDR = "JPEG-HDR"
    DUCKY = "Ducky"
    PICTURE_INFO = "PictureInfo"
    ADOBE_CM = "AdobeCM"
    ADOBE = "Adobe"
    GRAPH_CONV = "GraphConv"
    STIM = "Stim"
    MIE = "MIE"
    POST_SCRIPT = "PostScript"
    PDF = "PDF"
    PDF_UPDATE = "PDF-update"
    COMPOSITE = "Composite"
