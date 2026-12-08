use super::field::Kind;
use super::field::Kind::{Ascii, Byte, Double, Long, Rational, Short, SignedRational, Undefined};
use crate::Group;

type Definition = (u16, &'static str, Kind);

// EXIF/TIFF baseline tags and their conventional field types. The reader also
// accepts other valid TIFF field types written by cameras and editors.
const IMAGE: &[Definition] = &[
    (0x00fe, "SubfileType", Long),
    (0x0100, "ImageWidth", Long),
    (0x0101, "ImageHeight", Long),
    (0x0102, "BitsPerSample", Short),
    (0x0103, "Compression", Short),
    (0x0106, "PhotometricInterpretation", Short),
    (0x010e, "ImageDescription", Ascii),
    (0x010f, "Make", Ascii),
    (0x0110, "Model", Ascii),
    (0x0111, "StripOffsets", Long),
    (0x0112, "Orientation", Short),
    (0x0115, "SamplesPerPixel", Short),
    (0x0116, "RowsPerStrip", Long),
    (0x0117, "StripByteCounts", Long),
    (0x011a, "XResolution", Rational),
    (0x011b, "YResolution", Rational),
    (0x011c, "PlanarConfiguration", Short),
    (0x0128, "ResolutionUnit", Short),
    (0x012d, "TransferFunction", Short),
    (0x0131, "Software", Ascii),
    (0x0132, "ModifyDate", Ascii),
    (0x013b, "Artist", Ascii),
    (0x013d, "Predictor", Short),
    (0x013e, "WhitePoint", Rational),
    (0x013f, "PrimaryChromaticities", Rational),
    (0x0140, "ColorMap", Short),
    (0x0142, "TileWidth", Long),
    (0x0143, "TileLength", Long),
    (0x0144, "TileOffsets", Long),
    (0x0145, "TileByteCounts", Long),
    (0x0201, "ThumbnailOffset", Long),
    (0x0202, "ThumbnailLength", Long),
    (0x0211, "YCbCrCoefficients", Rational),
    (0x0212, "YCbCrSubSampling", Short),
    (0x0213, "YCbCrPositioning", Short),
    (0x0214, "ReferenceBlackWhite", Rational),
    (0x4746, "Rating", Short),
    (0x4749, "RatingPercent", Short),
    (0x828d, "CFARepeatPatternDim", Short),
    (0x828e, "CFAPattern2", Byte),
    (0x8298, "Copyright", Ascii),
    (0x830e, "PixelScale", Double),
    (0x8482, "ModelTiePoint", Double),
    (0x85d8, "ModelTransform", Double),
    (0x87af, "GeoTiffDirectory", Short),
    (0x87b0, "GeoTiffDoubleParams", Double),
    (0x87b1, "GeoTiffAsciiParams", Ascii),
    (0x9216, "TIFF-EPStandardID", Byte),
    (0x9c9b, "XPTitle", Byte),
    (0x9c9c, "XPComment", Byte),
    (0x9c9d, "XPAuthor", Byte),
    (0x9c9e, "XPKeywords", Byte),
    (0x9c9f, "XPSubject", Byte),
    (0xbc01, "PixelFormat", Byte),
    (0xbc02, "Transformation", Long),
    (0xbc03, "Uncompressed", Byte),
    (0xbc04, "ImageType", Long),
    (0xbc80, "ImageWidth", Long),
    (0xbc81, "ImageHeight", Long),
    (0xbc82, "WidthResolution", Kind::Float),
    (0xbc83, "HeightResolution", Kind::Float),
    (0xbcc0, "ImageOffset", Long),
    (0xbcc1, "ImageByteCount", Long),
    (0xbcc2, "AlphaOffset", Long),
    (0xbcc3, "AlphaByteCount", Long),
    (0xbcc4, "ImageDataDiscard", Byte),
    (0xbcc5, "AlphaDataDiscard", Byte),
    (0xc5e0, "CR2CFAPattern", Long),
    (0xc612, "DNGVersion", Byte),
    (0xc613, "DNGBackwardVersion", Byte),
    (0xc614, "UniqueCameraModel", Ascii),
    (0xc615, "LocalizedCameraModel", Ascii),
    (0xc616, "CFAPlaneColor", Byte),
    (0xc617, "CFALayout", Short),
    (0xc618, "LinearizationTable", Short),
    (0xc619, "BlackLevelRepeatDim", Short),
    (0xc61a, "BlackLevel", Rational),
    (0xc61b, "BlackLevelDeltaH", SignedRational),
    (0xc61c, "BlackLevelDeltaV", SignedRational),
    (0xc61d, "WhiteLevel", Long),
    (0xc61e, "DefaultScale", Rational),
    (0xc61f, "DefaultCropOrigin", Long),
    (0xc620, "DefaultCropSize", Long),
    (0xc621, "ColorMatrix1", SignedRational),
    (0xc622, "ColorMatrix2", SignedRational),
    (0xc623, "CameraCalibration1", SignedRational),
    (0xc624, "CameraCalibration2", SignedRational),
    (0xc625, "ReductionMatrix1", SignedRational),
    (0xc626, "ReductionMatrix2", SignedRational),
    (0xc627, "AnalogBalance", Rational),
    (0xc628, "AsShotNeutral", Rational),
    (0xc629, "AsShotWhiteXY", Rational),
    (0xc62a, "BaselineExposure", SignedRational),
    (0xc62b, "BaselineNoise", Rational),
    (0xc62c, "BaselineSharpness", Rational),
    (0xc62d, "BayerGreenSplit", Long),
    (0xc62e, "LinearResponseLimit", Rational),
    (0xc62f, "CameraSerialNumber", Ascii),
    (0xc630, "DNGLensInfo", Rational),
    (0xc631, "ChromaBlurRadius", Rational),
    (0xc632, "AntiAliasStrength", Rational),
    (0xc633, "ShadowScale", Rational),
    (0xc640, "RawImageSegmentation", Short),
    (0xc65a, "CalibrationIlluminant1", Short),
    (0xc65b, "CalibrationIlluminant2", Short),
    (0xc65c, "BestQualityScale", Rational),
    (0xc65d, "RawDataUniqueID", Byte),
    (0xc68b, "OriginalRawFileName", Ascii),
    (0xc68d, "ActiveArea", Long),
    (0xc68e, "MaskedAreas", Long),
];

const EXIF: &[Definition] = &[
    (0x829a, "ExposureTime", Rational),
    (0x829d, "FNumber", Rational),
    (0x8822, "ExposureProgram", Short),
    (0x8824, "SpectralSensitivity", Ascii),
    (0x8827, "ISO", Short),
    (0x8828, "Opto-ElectricConvFactor", Undefined),
    (0x8830, "SensitivityType", Short),
    (0x8831, "StandardOutputSensitivity", Long),
    (0x8832, "RecommendedExposureIndex", Long),
    (0x8833, "ISOSpeed", Long),
    (0x8834, "ISOSpeedLatitudeyyy", Long),
    (0x8835, "ISOSpeedLatitudezzz", Long),
    (0x9000, "ExifVersion", Undefined),
    (0x9003, "DateTimeOriginal", Ascii),
    (0x9004, "CreateDate", Ascii),
    (0x9010, "OffsetTime", Ascii),
    (0x9011, "OffsetTimeOriginal", Ascii),
    (0x9012, "OffsetTimeDigitized", Ascii),
    (0x9101, "ComponentsConfiguration", Undefined),
    (0x9102, "CompressedBitsPerPixel", Rational),
    (0x9201, "ShutterSpeedValue", SignedRational),
    (0x9202, "ApertureValue", Rational),
    (0x9203, "BrightnessValue", SignedRational),
    (0x9204, "ExposureCompensation", SignedRational),
    (0x9205, "MaxApertureValue", Rational),
    (0x9206, "SubjectDistance", Rational),
    (0x9207, "MeteringMode", Short),
    (0x9208, "LightSource", Short),
    (0x9209, "Flash", Short),
    (0x920a, "FocalLength", Rational),
    (0x9211, "ImageNumber", Long),
    (0x9214, "SubjectArea", Short),
    (0x927c, "MakerNote", Undefined),
    (0x9286, "UserComment", Undefined),
    (0x9290, "SubSecTime", Ascii),
    (0x9291, "SubSecTimeOriginal", Ascii),
    (0x9292, "SubSecTimeDigitized", Ascii),
    (0xa000, "FlashpixVersion", Undefined),
    (0xa001, "ColorSpace", Short),
    (0xa002, "ExifImageWidth", Long),
    (0xa003, "ExifImageHeight", Long),
    (0xa004, "RelatedSoundFile", Ascii),
    (0xa20b, "FlashEnergy", Rational),
    (0xa20c, "SpatialFrequencyResponse", Undefined),
    (0xa20e, "FocalPlaneXResolution", Rational),
    (0xa20f, "FocalPlaneYResolution", Rational),
    (0xa210, "FocalPlaneResolutionUnit", Short),
    (0xa214, "SubjectLocation", Short),
    (0xa215, "ExposureIndex", Rational),
    (0xa217, "SensingMethod", Short),
    (0xa300, "FileSource", Undefined),
    (0xa301, "SceneType", Undefined),
    (0xa302, "CFAPattern", Undefined),
    (0xa401, "CustomRendered", Short),
    (0xa402, "ExposureMode", Short),
    (0xa403, "WhiteBalance", Short),
    (0xa404, "DigitalZoomRatio", Rational),
    (0xa405, "FocalLengthIn35mmFormat", Short),
    (0xa406, "SceneCaptureType", Short),
    (0xa407, "GainControl", Short),
    (0xa408, "Contrast", Short),
    (0xa409, "Saturation", Short),
    (0xa40a, "Sharpness", Short),
    (0xa40b, "DeviceSettingDescription", Undefined),
    (0xa40c, "SubjectDistanceRange", Short),
    (0xa420, "ImageUniqueID", Ascii),
    (0xa430, "OwnerName", Ascii),
    (0xa431, "SerialNumber", Ascii),
    (0xa432, "LensInfo", Rational),
    (0xa433, "LensMake", Ascii),
    (0xa434, "LensModel", Ascii),
    (0xa435, "LensSerialNumber", Ascii),
    (0xa460, "CompositeImage", Short),
    (0xa461, "CompositeImageCount", Short),
    (0xa462, "CompositeImageExposureTimes", Undefined),
    (0xa500, "Gamma", Rational),
];

const GPS: &[Definition] = &[
    (0, "GPSVersionID", Byte),
    (1, "GPSLatitudeRef", Ascii),
    (2, "GPSLatitude", Rational),
    (3, "GPSLongitudeRef", Ascii),
    (4, "GPSLongitude", Rational),
    (5, "GPSAltitudeRef", Byte),
    (6, "GPSAltitude", Rational),
    (7, "GPSTimeStamp", Rational),
    (8, "GPSSatellites", Ascii),
    (9, "GPSStatus", Ascii),
    (10, "GPSMeasureMode", Ascii),
    (11, "GPSDOP", Rational),
    (12, "GPSSpeedRef", Ascii),
    (13, "GPSSpeed", Rational),
    (14, "GPSTrackRef", Ascii),
    (15, "GPSTrack", Rational),
    (16, "GPSImgDirectionRef", Ascii),
    (17, "GPSImgDirection", Rational),
    (18, "GPSMapDatum", Ascii),
    (19, "GPSDestLatitudeRef", Ascii),
    (20, "GPSDestLatitude", Rational),
    (21, "GPSDestLongitudeRef", Ascii),
    (22, "GPSDestLongitude", Rational),
    (23, "GPSDestBearingRef", Ascii),
    (24, "GPSDestBearing", Rational),
    (25, "GPSDestDistanceRef", Ascii),
    (26, "GPSDestDistance", Rational),
    (27, "GPSProcessingMethod", Undefined),
    (28, "GPSAreaInformation", Undefined),
    (29, "GPSDateStamp", Ascii),
    (30, "GPSDifferential", Short),
    (31, "GPSHPositioningError", Rational),
];

const INTEROP: &[Definition] = &[
    (1, "InteropIndex", Ascii),
    (2, "InteropVersion", Undefined),
    (0x1000, "RelatedImageFileFormat", Ascii),
    (0x1001, "RelatedImageWidth", Long),
    (0x1002, "RelatedImageHeight", Long),
];

fn table(group: Group) -> &'static [Definition] {
    match group {
        Group::Ifd0 | Group::Ifd1 | Group::SubIfd => IMAGE,
        Group::ExifIfd => EXIF,
        Group::Gps => GPS,
        Group::InteropIfd => INTEROP,
        _ => &[],
    }
}

pub(super) fn by_id(group: Group, id: u16) -> Option<&'static str> {
    let find = |definitions: &'static [Definition]| {
        let index = definitions
            .binary_search_by_key(&id, |entry| entry.0)
            .ok()?;
        Some(definitions[index].1)
    };
    // the reference reads IFD0, IFD1, SubIFDs and ExifIFD with one table, so
    // DNG and image tags keep their names in any of them
    let other = match group {
        Group::Ifd0 | Group::Ifd1 | Group::SubIfd => EXIF,
        Group::ExifIfd => IMAGE,
        _ => &[],
    };
    find(table(group)).or_else(|| find(other))
}

pub(super) fn for_edit(group: Group, name: &str) -> Option<(u16, Kind)> {
    let &(id, _, kind) = table(group)
        .iter()
        .find(|entry| entry.1.eq_ignore_ascii_case(name))?;
    match (group, id) {
        // image structure tags only change with the image data
        (
            Group::Ifd0 | Group::Ifd1,
            0x0111
            | 0x0117
            | 0x0201
            | 0x0202
            | 0x013d
            | 0x0140
            | 0x0142..=0x0145
            | 0x85d8
            | 0xbc01..=0xbc04
            | 0xbc80..=0xbc83
            | 0xbcc0..=0xbcc5,
        )
        | (Group::ExifIfd, 0x927c)
        | (Group::SubIfd, _) => None,
        _ => Some((id, kind)),
    }
}
