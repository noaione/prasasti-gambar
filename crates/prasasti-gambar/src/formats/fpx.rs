//! FlashPix and other Windows compound binary files (DOC, PPT, XLS and so on):
//! the sector tables, the directory and the document property sets.

use std::collections::HashMap;
use std::io::{Read, Seek};

use super::blocks::{self, Family};
use super::fpx_charsets::SINGLE_BYTE;
use crate::number::unix_time;
use crate::{ByteOrder, Diagnostic, Error, Group, Metadata, ReadOptions, Tag, Value};

const SIGNATURE: &[u8] = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1";
const END_OF_CHAIN: u32 = 0xffff_fffe;
const FREE: u32 = 0xffff_ffff;
const VT_VECTOR: u32 = 0x1000;

/// Extensions that keep their own file type, with their MIME types.
const TYPES: &[(&str, &str)] = &[
    ("DOC", "application/msword"),
    (
        "DOCX",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    ),
    ("DOCM", "application/vnd.ms-word.document.macroEnabled.12"),
    ("DOT", "application/msword"),
    (
        "DOTX",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.template",
    ),
    (
        "DOTM",
        "application/vnd.ms-word.template.macroEnabledTemplate",
    ),
    ("POT", "application/vnd.ms-powerpoint"),
    (
        "POTX",
        "application/vnd.openxmlformats-officedocument.presentationml.template",
    ),
    (
        "POTM",
        "application/vnd.ms-powerpoint.template.macroEnabled.12",
    ),
    ("PPS", "application/vnd.ms-powerpoint"),
    (
        "PPSX",
        "application/vnd.openxmlformats-officedocument.presentationml.slideshow",
    ),
    (
        "PPSM",
        "application/vnd.ms-powerpoint.slideshow.macroEnabled.12",
    ),
    ("PPT", "application/vnd.ms-powerpoint"),
    (
        "PPTX",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation",
    ),
    (
        "PPTM",
        "application/vnd.ms-powerpoint.presentation.macroEnabled.12",
    ),
    ("THMX", "application/vnd.ms-officetheme"),
    ("XLA", "application/vnd.ms-excel"),
    ("XLAM", "application/vnd.ms-excel.addin.macroEnabled.12"),
    ("XLS", "application/vnd.ms-excel"),
    (
        "XLSX",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    ),
    ("XLSM", "application/vnd.ms-excel.sheet.macroEnabled.12"),
    (
        "XLSB",
        "application/vnd.ms-excel.sheet.binary.macroEnabled.12",
    ),
    ("XLT", "application/vnd.ms-excel"),
    (
        "XLTX",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.template",
    ),
    ("XLTM", "application/vnd.ms-excel.template.macroEnabled.12"),
    ("FLA", "application/vnd.adobe.fla"),
    ("VSD", "application/x-visio"),
];
const OTHER_TYPES: &[(&str, &str)] = &[("FPX", "image/vnd.fpx"), ("MAX", "application/x-3ds")];

const SUMMARY: &[(u32, &str)] = &[
    (0x02, "Title"),
    (0x03, "Subject"),
    (0x04, "Author"),
    (0x05, "Keywords"),
    (0x06, "Comments"),
    (0x07, "Template"),
    (0x08, "LastModifiedBy"),
    (0x09, "RevisionNumber"),
    (0x0a, "TotalEditTime"),
    (0x0b, "LastPrinted"),
    (0x0c, "CreateDate"),
    (0x0d, "ModifyDate"),
    (0x0e, "Pages"),
    (0x0f, "Words"),
    (0x10, "Characters"),
    (0x11, "ThumbnailClip"),
    (0x12, "Software"),
    (0x13, "Security"),
    (0x22, "CreatedBy"),
    (0x23, "DocumentID"),
];

const DOCUMENT: &[(u32, &str)] = &[
    (0x02, "Category"),
    (0x03, "PresentationTarget"),
    (0x04, "Bytes"),
    (0x05, "Lines"),
    (0x06, "Paragraphs"),
    (0x07, "Slides"),
    (0x08, "Notes"),
    (0x09, "HiddenSlides"),
    (0x0a, "MMClips"),
    (0x0b, "ScaleCrop"),
    (0x0c, "HeadingPairs"),
    (0x0d, "TitleOfParts"),
    (0x0e, "Manager"),
    (0x0f, "Company"),
    (0x10, "LinksUpToDate"),
    (0x11, "CharCountWithSpaces"),
    (0x13, "SharedDoc"),
    (0x16, "HyperlinksChanged"),
    (0x17, "AppVersion"),
    (0x1a, "ContentType"),
    (0x1b, "ContentStatus"),
    (0x1c, "Language"),
    (0x1d, "DocVersion"),
];

const IMAGE_INFO: &[(u32, &str)] = &[
    (0x2100_0000, "FileSource"),
    (0x2100_0001, "SceneType"),
    (0x2100_0002, "CreationPathVector"),
    (0x2100_0003, "SoftwareRelease"),
    (0x2100_0004, "UserDefinedID"),
    (0x2100_0005, "SharpnessApproximation"),
    (0x2200_0000, "Copyright"),
    (0x2200_0001, "OriginalImageBroker"),
    (0x2200_0002, "DigitalImageBroker"),
    (0x2200_0003, "Authorship"),
    (0x2200_0004, "IntellectualPropertyNotes"),
    (0x2300_0000, "TestTarget"),
    (0x2300_0002, "GroupCaption"),
    (0x2300_0003, "CaptionText"),
    (0x2300_0004, "People"),
    (0x2300_0007, "Things"),
    (0x2300_000a, "DateTimeOriginal"),
    (0x2300_000b, "Events"),
    (0x2300_000c, "Places"),
    (0x2300_000f, "ContentDescriptionNotes"),
    (0x2400_0000, "Make"),
    (0x2400_0001, "Model"),
    (0x2400_0002, "SerialNumber"),
    (0x2500_0000, "CreateDate"),
    (0x2500_0001, "ExposureTime"),
    (0x2500_0002, "FNumber"),
    (0x2500_0003, "ExposureProgram"),
    (0x2500_0004, "BrightnessValue"),
    (0x2500_0005, "ExposureCompensation"),
    (0x2500_0006, "SubjectDistance"),
    (0x2500_0007, "MeteringMode"),
    (0x2500_0008, "LightSource"),
    (0x2500_0009, "FocalLength"),
    (0x2500_000a, "MaxApertureValue"),
    (0x2500_000b, "Flash"),
    (0x2500_000c, "FlashEnergy"),
    (0x2500_000d, "FlashReturn"),
    (0x2500_000e, "Backlight"),
    (0x2500_000f, "SubjectLocation"),
    (0x2500_0010, "ExposureIndex"),
    (0x2500_0011, "SpecialEffectsOpticalFilter"),
    (0x2500_0012, "PerPictureNotes"),
    (0x2600_0000, "SensingMethod"),
    (0x2600_0001, "FocalPlaneXResolution"),
    (0x2600_0002, "FocalPlaneYResolution"),
    (0x2600_0003, "FocalPlaneResolutionUnit"),
    (0x2600_0004, "SpatialFrequencyResponse"),
    (0x2600_0005, "CFAPattern"),
    (0x2600_0007, "ISO"),
    (0x2600_0008, "Opto-ElectricConvFactor"),
    (0x2700_0000, "FilmBrand"),
    (0x2700_0001, "FilmCategory"),
    (0x2700_0002, "FilmSize"),
    (0x2700_0003, "FilmRollNumber"),
    (0x2700_0004, "FilmFrameNumber"),
    (0x2800_0000, "ScannerMake"),
    (0x2800_0001, "ScannerModel"),
    (0x2800_0002, "ScannerSerialNumber"),
    (0x2800_0003, "ScanSoftware"),
    (0x2800_0004, "ScanSoftwareRevisionDate"),
    (0x2800_0005, "ServiceOrganizationName"),
    (0x2800_0006, "ScanOperatorID"),
    (0x2800_0008, "ScanDate"),
    (0x2800_0009, "ModifyDate"),
    (0x2800_000a, "ScannerPixelSize"),
    (0x2900_0000, "OriginalScannedImageSize"),
    (0x2900_0001, "OriginalDocumentSize"),
    (0x2900_0002, "OriginalMedium"),
    (0x2900_0003, "TypeOfOriginal"),
];

const IMAGE_CONTENTS: &[(u32, &str)] = &[
    (0x0100_0000, "NumberOfResolutions"),
    (0x0100_0002, "ImageWidth"),
    (0x0100_0003, "ImageHeight"),
    (0x0100_0004, "DefaultDisplayHeight"),
    (0x0100_0005, "DefaultDisplayWidth"),
    (0x0100_0006, "DisplayUnits"),
    (0x0200_0000, "SubimageWidth"),
    (0x0200_0001, "SubimageHeight"),
    (0x0200_0002, "SubimageColor"),
    (0x0200_0003, "SubimageNumericalFormat"),
    (0x0200_0004, "DecimationMethod"),
    (0x0200_0005, "DecimationPrefilterWidth"),
    (0x0200_0007, "SubimageICC_Profile"),
    (0x0300_0001, "JPEGTables"),
    (0x0300_0002, "MaxJPEGTableIndex"),
];

const EXTENSIONS: &[(u32, &str)] = &[
    (0x0001, "ExtensionName"),
    (0x0002, "ExtensionClassID"),
    (0x0003, "ExtensionPersistence"),
    (0x0004, "ExtensionCreateDate"),
    (0x0005, "ExtensionModifyDate"),
    (0x0006, "CreatingApplication"),
    (0x0007, "ExtensionDescription"),
    (0x1000, "Storage-StreamPathname"),
    (0x2000, "FlashPixStreamPathname"),
    (0x2001, "FlashPixStreamFieldOffset"),
    (0x3000, "PropertySetPathname"),
    (0x3001, "PropertySetIDCodes"),
    (0x3002, "PropertyVectorElements"),
    (0x4000, "SubimageResolutions"),
    (0x1000_0000, "UsedExtensionNumbers"),
];

const DATA_OBJECT: &[(u32, &str)] = &[
    (0x0001_0000, "DataObjectID"),
    (0x0001_0002, "LockedPropertyList"),
    (0x0001_0003, "DataObjectTitle"),
    (0x0001_0004, "LastModifier"),
    (0x0001_0005, "RevisionNumber"),
    (0x0001_0006, "DataCreateDate"),
    (0x0001_0007, "DataModifyDate"),
    (0x0001_0008, "CreatingApplication"),
    (0x0001_0100, "DataObjectStatus"),
    (0x0001_0101, "CreatingTransform"),
    (0x0001_0102, "UsingTransforms"),
    (0x1000_0000, "CachedImageHeight"),
    (0x1000_0001, "CachedImageWidth"),
];

const TRANSFORM: &[(u32, &str)] = &[
    (0x0001_0000, "TransformNodeID"),
    (0x0001_0001, "OperationClassID"),
    (0x0001_0002, "LockedPropertyList"),
    (0x0001_0003, "TransformTitle"),
    (0x0001_0004, "LastModifier"),
    (0x0001_0005, "RevisionNumber"),
    (0x0001_0006, "TransformCreateDate"),
    (0x0001_0007, "TransformModifyDate"),
    (0x0001_0008, "CreatingApplication"),
    (0x0001_0100, "InputDataObjectList"),
    (0x0001_0101, "OutputDataObjectList"),
    (0x0001_0102, "OperationNumber"),
    (0x1000_0000, "ResultAspectRatio"),
    (0x1000_0001, "RectangleOfInterest"),
    (0x1000_0002, "Filtering"),
    (0x1000_0003, "SpatialOrientation"),
    (0x1000_0004, "ColorTwistMatrix"),
    (0x1000_0005, "ContrastAdjustment"),
];

const OPERATION: &[(u32, &str)] = &[(0x0001_0000, "OperationID")];

const GLOBAL_INFO: &[(u32, &str)] = &[
    (0x0001_0002, "LockedPropertyList"),
    (0x0001_0003, "TransformedImageTitle"),
    (0x0001_0004, "LastModifier"),
    (0x0001_0100, "VisibleOutputs"),
    (0x0001_0101, "MaximumImageIndex"),
    (0x0001_0102, "MaximumTransformIndex"),
    (0x0001_0103, "MaximumOperationIndex"),
];

/// A VARS mask and the masked IDs it names.
type Masked = (u32, &'static [u32]);

/// The property-set tables of FlashPix streams.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Table {
    Summary,
    Document,
    ImageInfo,
    ImageContents,
    Extensions,
    DataObject,
    Transform,
    Operation,
    GlobalInfo,
}

impl Table {
    /// The table of a property-set stream, by its name without the
    /// instance number or class ID the reference strips.
    fn of(stream: &str) -> Option<Self> {
        Some(match stream {
            "\u{5}SummaryInformation" => Self::Summary,
            "\u{5}DocumentSummaryInformation" => Self::Document,
            "\u{5}Image Info" => Self::ImageInfo,
            "\u{5}Image Contents" => Self::ImageContents,
            "\u{5}Extension List" => Self::Extensions,
            "\u{5}Data Object" => Self::DataObject,
            "\u{5}Transform" => Self::Transform,
            "\u{5}Operation" => Self::Operation,
            "\u{5}Global Info" => Self::GlobalInfo,
            _ => return None,
        })
    }

    /// The tag name of a property ID: its own entry, or one of the masked
    /// families the reference's VARS list.
    fn name(self, id: u32, custom: bool) -> Option<&'static str> {
        let (list, masks): (&[(u32, &str)], &[Masked]) = match self {
            Self::Summary => (SUMMARY, &[]),
            Self::Document => (DOCUMENT, &[]),
            Self::ImageInfo => (IMAGE_INFO, &[]),
            Self::ImageContents => (
                IMAGE_CONTENTS,
                &[(
                    0xff00_ffff,
                    &[
                        0x0200_0000,
                        0x0200_0001,
                        0x0200_0002,
                        0x0200_0003,
                        0x0200_0004,
                        0x0200_0005,
                        0x0200_0006,
                        0x0200_0007,
                        0x0300_0001,
                    ],
                )],
            ),
            Self::Extensions => (
                EXTENSIONS,
                &[
                    (
                        0x0000_ffff,
                        &[
                            0x0001, 0x0002, 0x0003, 0x0004, 0x0005, 0x0006, 0x0007, 0x1000, 0x2000,
                            0x2001, 0x3000, 0x4000,
                        ],
                    ),
                    (0x0000_f00f, &[0x3001, 0x3002]),
                ],
            ),
            Self::DataObject => (DATA_OBJECT, &[]),
            Self::Transform => (TRANSFORM, &[]),
            Self::Operation => (OPERATION, &[]),
            Self::GlobalInfo => (GLOBAL_INFO, &[]),
        };
        let find = |id: u32| {
            list.iter()
                .find_map(|(key, name)| (*key == id).then_some(*name))
        };
        find(id).or_else(|| {
            if custom {
                return None;
            }
            masks
                .iter()
                .find(|(mask, ids)| ids.contains(&(id & mask)))
                .and_then(|(mask, _)| find(id & mask))
        })
    }

    fn summary(self) -> bool {
        matches!(self, Self::Summary | Self::Document)
    }
}

/// The value and print conversions of the FlashPix image tables.
fn image_value(name: &str, value: Value) -> (Value, Option<String>) {
    let lookup = |labels: &[(i64, &str)], value: &Value| {
        let number = value.as_f64()? as i64;
        Some(
            labels
                .iter()
                .find_map(|(key, label)| (*key == number).then(|| (*label).to_owned()))
                .unwrap_or_else(|| format!("Unknown ({value})")),
        )
    };
    let number = value.as_f64();
    let display = match name {
        "FileSource" => lookup(
            &[
                (1, "Film Scanner"),
                (2, "Reflection Print Scanner"),
                (3, "Digital Camera"),
                (4, "Video Capture"),
                (5, "Computer Graphics"),
            ],
            &value,
        ),
        "SceneType" => lookup(
            &[
                (1, "Original Scene"),
                (2, "Second Generation Scene"),
                (3, "Digital Scene Generation"),
            ],
            &value,
        ),
        "TestTarget" => lookup(
            &[
                (1, "Color Chart"),
                (2, "Gray Card"),
                (3, "Grayscale"),
                (4, "Resolution Chart"),
                (5, "Inch Scale"),
                (6, "Centimeter Scale"),
                (7, "Millimeter Scale"),
                (8, "Micrometer Scale"),
            ],
            &value,
        ),
        "FilmCategory" => lookup(
            &[
                (1, "Negative B&W"),
                (2, "Negative Color"),
                (3, "Reversal B&W"),
                (4, "Reversal Color"),
                (5, "Chromagenic"),
                (6, "Internegative B&W"),
                (7, "Internegative Color"),
            ],
            &value,
        ),
        "Flash" => lookup(&[(1, "No Flash"), (2, "Flash Fired")], &value),
        "FlashReturn" => lookup(
            &[
                (1, "Subject Outside Flash Range"),
                (2, "Subject Inside Flash Range"),
            ],
            &value,
        ),
        "Backlight" => lookup(
            &[(1, "Front Lit"), (2, "Back Lit 1"), (3, "Back Lit 2")],
            &value,
        ),
        "SpecialEffectsOpticalFilter" => lookup(
            &[
                (1, "None"),
                (2, "Colored"),
                (3, "Diffusion"),
                (4, "Multi-image"),
                (5, "Polarizing"),
                (6, "Split-field"),
                (7, "Star"),
            ],
            &value,
        ),
        "OriginalMedium" => lookup(
            &[
                (1, "Continuous Tone Image"),
                (2, "Halftone Image"),
                (3, "Line Art"),
            ],
            &value,
        ),
        "TypeOfOriginal" => lookup(
            &[
                (1, "B&W Print"),
                (2, "Color Print"),
                (3, "B&W Document"),
                (4, "Color Document"),
            ],
            &value,
        ),
        "DisplayUnits" => lookup(
            &[(0, "inches"), (1, "meters"), (2, "cm"), (3, "mm")],
            &value,
        ),
        "SubimageNumericalFormat" => lookup(
            &[
                (17, "8-bit, Unsigned"),
                (18, "16-bit, Unsigned"),
                (19, "32-bit, Unsigned"),
            ],
            &value,
        ),
        "DecimationMethod" => lookup(
            &[(0, "None (Full-sized Image)"), (8, "8-point Prefilter")],
            &value,
        ),
        "ExtensionPersistence" => lookup(
            &[
                (0, "Always Valid"),
                (1, "Invalidated By Modification"),
                (2, "Potentially Invalidated By Modification"),
            ],
            &value,
        ),
        "ExposureTime" => crate::exif::print_as(0x829a, name, &value),
        "ExposureProgram" => crate::exif::print_as(0x8822, name, &value),
        "MeteringMode" => crate::exif::print_as(0x9207, name, &value),
        "LightSource" => crate::exif::print_as(0x9208, name, &value),
        "SensingMethod" => crate::exif::print_as(0x9217, name, &value),
        "FocalPlaneResolutionUnit" => crate::exif::print_as(0xa210, name, &value),
        "FNumber" => number.map(|number| format!("{number:.1}")),
        "SubjectDistance" => number.map(|number| format!("{number:.3} m")),
        "FocalLength" => number.map(|number| format!("{number:.1} mm")),
        "MaxApertureValue" => {
            let Some(number) = number else {
                return (value, None);
            };
            let aperture = 2f64.powf(number / 2.0);
            return (Value::Float(aperture), Some(format!("{aperture:.1}")));
        }
        "SubimageColor" => {
            let Value::Bytes(bytes) = &value else {
                return (value, None);
            };
            let Some(field) = bytes.get(4..6).zip(bytes.get(10..12)) else {
                return (value, None);
            };
            let code = format!(
                "{:02x} {:04x}",
                u16::from_le_bytes([field.0[0], field.0[1]]),
                u16::from_le_bytes([field.1[0], field.1[1]])
            );
            let label = match code.as_str() {
                "01 0000" => "Opacity Only",
                "01 8000" => "Opacity Only (uncalibrated)",
                "01 0001" => "Monochrome",
                "01 8001" => "Monochrome (uncalibrated)",
                "03 0002" => "YCbCr",
                "03 8002" => "YCbCr (uncalibrated)",
                "03 0003" => "RGB",
                "03 8003" => "RGB (uncalibrated)",
                "04 0002" => "YCbCr with Opacity",
                "04 8002" => "YCbCr with Opacity (uncalibrated)",
                "04 0003" => "RGB with Opacity",
                "04 8003" => "RGB with Opacity (uncalibrated)",
                _ => "",
            };
            let display = if label.is_empty() {
                format!("Unknown ({code})")
            } else {
                label.to_owned()
            };
            return (Value::Text(code), Some(display));
        }
        "DataObjectStatus" => number.map(|bits| {
            let bits = bits as u64;
            format!(
                "{}, {}Purgeable",
                if bits & 0xffff != 0 {
                    "Exists"
                } else {
                    "Does Not Exist"
                },
                if bits & 0xffff_0000 != 0 { "Not " } else { "" }
            )
        }),
        "CreatingTransform" => Some(if number.is_some_and(|number| number != 0.0) {
            value.to_string()
        } else {
            "Source Image".into()
        }),
        _ => None,
    };
    (value, display)
}

/// A stream name as the reference looks it up: without its path, and
/// without an instance number (" 000000") or class ID ("_bd01...") suffix
/// when only the stem is known.
fn stream_key(name: &str) -> &str {
    let name = name.rsplit('/').next().unwrap_or(name);
    const KNOWN: &[&str] = &[
        "\u{5}SummaryInformation",
        "\u{5}DocumentSummaryInformation",
        "\u{1}CompObj",
        "\u{5}Image Info",
        "\u{5}Image Contents",
        "ICC Profile 0001",
        "\u{5}Extension List",
        "Subimage 0000 Header",
        "\u{5}Data Object",
        "\u{5}Transform",
        "\u{5}Operation",
        "\u{5}Global Info",
        "\u{5}Screen Nail",
        "Audio Stream",
        "Current User",
        "Preview",
        "Property",
        "WordDocument",
        "0Table",
        "1Table",
        "Contents",
        "BasicFileInfo",
        "IeImg",
    ];
    if let Some(known) = KNOWN.iter().find(|known| **known == name) {
        return known;
    }
    let stem = name
        .rsplit_once(' ')
        .filter(|(_, digits)| digits.len() == 6 && digits.bytes().all(|byte| byte.is_ascii_digit()))
        .or_else(|| {
            name.rsplit_once('_').filter(|(_, hex)| {
                hex.len() == 16
                    && hex
                        .bytes()
                        .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
            })
        })
        .or_else(|| {
            // embedded image instances, such as IeImg_0001
            name.rsplit_once('_').filter(|(_, digits)| {
                digits.len() == 4 && digits.bytes().all(|byte| byte.is_ascii_digit())
            })
        })
        .map(|(stem, _)| stem);
    stem.and_then(|stem| KNOWN.iter().find(|known| **known == stem).copied())
        .unwrap_or(name)
}

/// The image streams both an FPX file and a JPEG's FPXR segments hold; the
/// FPX reader handles the document streams itself.
fn image_stream(
    key: &str,
    data: &[u8],
    output: &mut Metadata,
    state: &mut State,
    options: &ReadOptions,
) {
    if let Some(table) = Table::of(key) {
        properties(data, table, output, state);
        return;
    }
    match key {
        "\u{5}Screen Nail" | "Audio Stream" => {
            let name = if key == "Audio Stream" {
                "AudioStream"
            } else {
                "ScreenNail"
            };
            let body = if data.len() > 0x1c {
                &data[0x1c..]
            } else {
                data
            };
            push(output, name, Value::Bytes(body.to_vec()), None);
        }
        "Property" => {
            // Fuji's preview size, big-endian
            for (at, name) in [(0x0d, "PreviewImageWidth"), (0x17, "PreviewImageHeight")] {
                if let Some(bytes) = data.get(at..at + 2) {
                    let value = u16::from_be_bytes([bytes[0], bytes[1]]);
                    push(output, name, Value::Unsigned(value.into()), None);
                }
            }
        }
        "Subimage 0000 Header" => {
            for (index, name) in [
                "SubimageWidth",
                "SubimageHeight",
                "SubimageTileCount",
                "SubimageTileWidth",
                "SubimageTileHeight",
                "NumChannels",
            ]
            .into_iter()
            .enumerate()
            {
                let at = 0x1c + 4 * (index + 1);
                if let Some(bytes) = data.get(at..at + 4) {
                    let value = ByteOrder::Little.u32(bytes);
                    push(output, name, Value::Unsigned(value.into()), None);
                }
            }
        }
        "Preview" if data.len() > 47 && data[47..].starts_with(b"\xff\xd8\xff") => {
            push(
                output,
                "PreviewImage",
                Value::Bytes(data[47..].to_vec()),
                None,
            );
        }
        "ICC Profile 0001" if data.len() > 0x1c => {
            Family::Icc.extract(&data[0x1c..], 0, output, options);
        }
        _ => {}
    }
}

/// One entry of an FPXR contents list.
struct FpxrEntry {
    name: String,
    size: u32,
    stream: Option<Vec<u8>>,
}

/// The FlashPix streams a JPEG splits over APP2 (or APP4) FPXR segments:
/// a contents list, then stream data by index, as the reference's
/// ProcessFPXR joins them.
#[derive(Default)]
pub(crate) struct Fpxr {
    contents: Option<Vec<FpxrEntry>>,
    fuji_preview: Option<Vec<u8>>,
    state: State,
}

impl Fpxr {
    /// Reads one segment, which starts with `FPXR\0`; `last` when no FPXR
    /// segment of the same marker follows it.
    pub(crate) fn segment(
        &mut self,
        data: &[u8],
        last: bool,
        offset: u64,
        output: &mut Metadata,
        options: &ReadOptions,
    ) {
        self.read(data, offset, output, options);
        if last {
            for entry in self.contents.take().unwrap_or_default() {
                if let Some(stream) = entry.stream.filter(|stream| !stream.is_empty()) {
                    let key = stream_key(&entry.name).to_owned();
                    image_stream(&key, &stream, output, &mut self.state, options);
                }
            }
            if let Some(preview) = self
                .fuji_preview
                .take()
                .filter(|preview| !preview.is_empty())
            {
                push(output, "PreviewImage", Value::Bytes(preview), None);
            }
        }
    }

    fn read(&mut self, data: &[u8], offset: u64, output: &mut Metadata, options: &ReadOptions) {
        let warn = |output: &mut Metadata, message: String| {
            output.diagnostics.push(Diagnostic {
                location: None,
                offset,
                message,
            });
        };
        if data.len() < 13 {
            return warn(output, "FPXR segment too small".into());
        }
        let (version, kind) = (data[5], data[6]);
        match kind {
            1 => {
                if version != 0 {
                    warn(output, format!("Untested FPXR version {version}"));
                }
                if self.contents.take().is_some() {
                    warn(output, "Multiple FPXR contents lists".into());
                }
                let count = u16::from_be_bytes([data[7], data[8]]);
                let mut contents = Vec::new();
                let mut pos = 9;
                for _ in 0..count {
                    if pos + 4 > data.len() {
                        return warn(output, "Truncated FPXR contents".into());
                    }
                    let size = u32::from_be_bytes(data[pos..pos + 4].try_into().expect("4 bytes"));
                    // a UTF-16LE name from "/", ended by a NUL pair on a unit boundary
                    let start = pos + 5;
                    let units = data
                        .get(start..)
                        .filter(|rest| rest.starts_with(b"/\0"))
                        .and_then(|rest| {
                            let pairs = rest.as_chunks::<2>().0;
                            let end = pairs.iter().position(|pair| *pair == [0, 0])?;
                            Some(&pairs[..end])
                        });
                    let Some(units) = units else {
                        return warn(output, "Invalid FPXR stream name".into());
                    };
                    let name = String::from_utf16_lossy(
                        &units
                            .iter()
                            .map(|pair| u16::from_le_bytes(*pair))
                            .collect::<Vec<_>>(),
                    );
                    pos = start + units.len() * 2 + 2;
                    if size == 0xffff_ffff {
                        // a storage, followed by its class ID
                        if pos + 16 > data.len() {
                            return warn(output, "Truncated FPXR storage class ID".into());
                        }
                        pos += 16;
                    }
                    contents.push(FpxrEntry {
                        name,
                        size,
                        stream: None,
                    });
                }
                self.contents = Some(contents);
            }
            2 => {
                let index = usize::from(u16::from_be_bytes([data[7], data[8]]));
                let at = u32::from_be_bytes(data[9..13].try_into().expect("4 bytes")) as usize;
                let body = &data[13..];
                if let Some(entry) = self.contents.as_mut().and_then(|list| list.get_mut(index)) {
                    match &mut entry.stream {
                        None => entry.stream = Some(body.to_vec()),
                        Some(stream) => {
                            let overlap = stream.len() as i64 - at as i64;
                            let skip = if overlap < 0 || data.len() as i64 - overlap < 13 {
                                warn(output, format!("[minor] Bad FPXR stream {index} offset"));
                                0
                            } else {
                                overlap as usize
                            };
                            stream.extend_from_slice(&body[skip.min(body.len())..]);
                        }
                    }
                    let size = entry.size as usize;
                    if entry
                        .stream
                        .as_ref()
                        .is_some_and(|stream| stream.len() >= size)
                    {
                        let mut stream = entry.stream.take().expect("checked above");
                        if stream.len() > size {
                            warn(output, "Extra data in FPXR segment (truncated)".into());
                            stream.truncate(size);
                        }
                        let key = stream_key(&entry.name).to_owned();
                        image_stream(&key, &stream, output, &mut self.state, options);
                    }
                } else if index == 512
                    && data.len() > 60
                    && (self.fuji_preview.is_some()
                        || (data.len() > 64 && data[60..64] == *b"\xff\xd8\xff\xdb"))
                {
                    self.fuji_preview
                        .get_or_insert_with(Vec::new)
                        .extend_from_slice(&data[60..]);
                } else if index != 255 {
                    warn(output, format!("Unlisted FPXR segment (index {index})"));
                }
            }
            3 => {}
            _ => warn(output, format!("Unknown FPXR segment (type {kind})")),
        }
    }
}

pub(super) fn detect(head: &[u8]) -> bool {
    head.starts_with(SIGNATURE)
}

fn push(output: &mut Metadata, name: &str, value: Value, display: Option<String>) {
    let mut tag = Tag::new(Group::FlashPix, name, value);
    tag.display = display;
    output.tags.push(tag);
}

fn warn(output: &mut Metadata, offset: u64, message: impl Into<String>) {
    let message = message.into();
    if !output
        .diagnostics
        .iter()
        .any(|item| item.message == message)
    {
        output.diagnostics.push(Diagnostic {
            location: None,
            offset,
            message,
        });
    }
}

/// The sector reader over the file and its FAT.
struct Sectors<'a, R> {
    input: &'a mut R,
    order: ByteOrder,
    size: u64,
    header: u64,
    fat: Vec<u8>,
    budget: u64,
}

impl<R: Read + Seek> Sectors<'_, R> {
    fn sector(&mut self, sector: u32) -> Result<Vec<u8>, Error> {
        let start = u64::from(sector) * self.size + self.header;
        blocks::bytes(self.input, start..start + self.size, &mut self.budget)
    }

    /// Follows a FAT chain, or `None` when it loops or leaves the file.
    fn chain(&mut self, mut sector: u32) -> Result<Option<Vec<u8>>, Error> {
        let mut data = Vec::new();
        let mut seen = std::collections::HashSet::new();
        while sector < END_OF_CHAIN {
            if !seen.insert(sector) {
                return Ok(None);
            }
            match self.sector(sector) {
                Ok(bytes) => data.extend(bytes),
                Err(Error::Io(error)) if error.kind() == std::io::ErrorKind::UnexpectedEof => {
                    return Ok(None);
                }
                Err(error) => return Err(error),
            }
            let at = sector as usize * 4;
            let Some(next) = self.fat.get(at..at + 4) else {
                return Ok(None);
            };
            sector = self.order.u32(next);
        }
        Ok(Some(data))
    }
}

/// Follows a mini-FAT chain inside the mini stream.
fn mini_chain(
    stream: &[u8],
    mini_fat: &[u8],
    order: ByteOrder,
    size: usize,
    mut sector: u32,
) -> Option<Vec<u8>> {
    let mut data = Vec::new();
    let mut seen = std::collections::HashSet::new();
    while sector < END_OF_CHAIN {
        if !seen.insert(sector) {
            return None;
        }
        let start = sector as usize * size;
        data.extend_from_slice(stream.get(start..start + size)?);
        let at = sector as usize * 4;
        sector = order.u32(mini_fat.get(at..at + 4)?);
    }
    Some(data)
}

pub(super) fn read(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
    extension: Option<&str>,
) -> Result<Metadata, Error> {
    let mut budget = options.max_metadata_bytes;
    let header = blocks::bytes(input, 0..512, &mut budget)?;
    let extension = extension.map(str::to_ascii_uppercase);
    let kind = extension
        .as_deref()
        .filter(|ext| TYPES.iter().any(|(name, _)| name == ext))
        .unwrap_or("FPX")
        .to_owned();
    let mut output = Metadata::default();
    let order = if header[0x1c..0x1e] == [0xff, 0xfe] {
        ByteOrder::Big
    } else {
        ByteOrder::Little
    };
    let word = |at: usize| u32::from(order.u16(&header[at..]));
    let long = |at: usize| order.u32(&header[at..]);
    let (Some(size), Some(mini_size)) = (
        1u64.checked_shl(word(0x1e)).filter(|&size| size >= 64),
        1usize.checked_shl(word(0x20)).filter(|&size| size >= 4),
    ) else {
        return Err(Error::UnsupportedFormat);
    };
    let (fat_count, dir_start, cutoff, mini_start) =
        (long(0x2c), long(0x30), long(0x38), long(0x3c));
    let (mut dif_start, dif_count) = (long(0x44), long(0x48));
    let mut sectors = Sectors {
        input,
        order,
        size,
        header: size.max(512),
        fat: Vec::new(),
        budget,
    };

    // the FAT sector list starts in the header and continues in DIF sectors
    let mut list = header[0x4c..].to_vec();
    let (mut found, mut difs) = (0, 0);
    let mut seen = std::collections::HashSet::new();
    loop {
        for entry in list.as_chunks::<4>().0 {
            let sector = order.u32(entry);
            if sector == FREE {
                continue;
            }
            match sectors.sector(sector) {
                Ok(bytes) => sectors.fat.extend(bytes),
                Err(Error::Io(_)) => {
                    warn(
                        &mut output,
                        0,
                        format!("Error reading FAT from sector {sector}"),
                    );
                    return Ok(finish(output, kind));
                }
                Err(error) => return Err(error),
            }
            found += 1;
        }
        if dif_start >= END_OF_CHAIN {
            break;
        }
        difs += 1;
        if difs > dif_count {
            warn(&mut output, 0, "Unterminated DIF FAT");
            break;
        }
        if !seen.insert(dif_start) {
            warn(&mut output, 0, "Cyclical reference in DIF FAT");
            break;
        }
        let Ok(sector) = sectors.sector(dif_start) else {
            warn(
                &mut output,
                0,
                format!("Error reading DIF sector {dif_start}"),
            );
            return Ok(finish(output, kind));
        };
        let end = sector.len() - 4;
        dif_start = order.u32(&sector[end..]);
        list = sector[..end].to_vec();
    }
    if found != fat_count {
        warn(
            &mut output,
            0,
            format!("Bad number of FAT sectors (expected {fat_count} but found {found})"),
        );
    }
    let (Some(mini_fat), Some(directory)) = (sectors.chain(mini_start)?, sectors.chain(dir_start)?)
    else {
        warn(&mut output, 0, "Error reading mini-FAT or directory stream");
        return Ok(finish(output, kind));
    };

    let mut mini_stream: Option<Vec<u8>> = None;
    let mut state = State::default();
    let mut document = super::fpx_doc::Document::default();
    for (index, entry) in directory.as_chunks::<128>().0.iter().enumerate() {
        let kind_byte = entry[0x42];
        if kind_byte == 0 {
            continue;
        }
        if kind_byte > 5 {
            warn(
                &mut output,
                0,
                format!("Invalid directory entry type {kind_byte}"),
            );
            break;
        }
        let length = usize::from(order.u16(&entry[0x40..])).min(32);
        let units: Vec<u16> = entry[..length * 2]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect();
        let name = String::from_utf16_lossy(&units);
        let name = name.split('\0').next().unwrap_or_default().to_owned();
        if name == "0" {
            warn(
                &mut output,
                0,
                "[minor] Use the ExtractEmbedded option to extract embedded information",
            );
        }
        let start = order.u32(&entry[0x74..]);
        let stream_size = order.u32(&entry[0x78..]);
        if mini_stream.is_none() {
            let Some(stream) = sectors.chain(start)? else {
                warn(&mut output, 0, "Error loading Mini-FAT stream");
                break;
            };
            mini_stream = Some(stream);
        }
        document.entry(index, entry, order);
        let stream = stream_key(&name);
        if Table::of(stream).is_none()
            && !matches!(
                stream,
                "WordDocument" | "0Table" | "1Table" | "Contents" | "BasicFileInfo" | "IeImg"
            )
            && !matches!(
                stream,
                "\u{1}CompObj"
                    | "ICC Profile 0001"
                    | "Current User"
                    | "Preview"
                    | "\u{5}Screen Nail"
                    | "Audio Stream"
                    | "Property"
                    | "Subimage 0000 Header"
            )
        {
            continue;
        }
        if kind_byte != 2 {
            continue;
        }
        let data = if stream_size == 0 {
            Some(Vec::new())
        } else if stream_size >= cutoff {
            sectors.chain(start)?
        } else {
            let mini = mini_stream.as_deref().unwrap_or_default();
            mini_chain(mini, &mini_fat, order, mini_size, start)
        };
        let Some(mut data) = data else {
            warn(
                &mut output,
                0,
                format!("Error reading {} stream", stream_name(stream)),
            );
            continue;
        };
        if data.is_empty() {
            continue;
        }
        let before = output.tags.len();
        match stream {
            // subdirectories get the whole sector-padded stream
            "WordDocument" | "Contents" => {
                document.stream(index, &name, stream, &data, order, &mut output);
            }
            "0Table" | "1Table" | "BasicFileInfo" | "IeImg" => {
                if (stream_size as usize) > data.len() {
                    warn(&mut output, 0, "Truncated object");
                } else {
                    data.truncate(stream_size as usize);
                    document.stream(index, &name, stream, &data, order, &mut output);
                }
            }
            _ => other_stream(
                stream,
                stream_size,
                data,
                order,
                &mut output,
                &mut state,
                options,
            ),
        }
        document.found(index, before..output.tags.len());
    }
    let file_type = document.finish(order, &mut output);
    if let Some(file_type) = file_type {
        // the raw extension is the type name; it prints in lower case
        return Ok(finish_as(
            output,
            &file_type.name,
            &file_type.name,
            &file_type.mime,
        ));
    }
    let kind = if kind == "FPX" {
        // the reference names the file after the application that wrote it
        let writer = state.user_type.or(state.software).unwrap_or_default();
        [("Excel", "XLS"), ("PowerPoint", "PPT"), ("Word", "DOC")]
            .into_iter()
            .find(|(pattern, _)| writer.contains(pattern))
            .map(|(_, name)| name.to_owned())
            .or_else(|| writer.starts_with("3ds Max").then(|| "MAX".to_owned()))
            .unwrap_or(kind)
    } else {
        kind
    };
    Ok(finish(output, kind))
}

fn other_stream(
    stream: &str,
    stream_size: u32,
    mut data: Vec<u8>,
    order: ByteOrder,
    output: &mut Metadata,
    state: &mut State,
    options: &ReadOptions,
) {
    {
        match stream {
            _ if Table::of(stream).is_some() => image_stream(stream, &data, output, state, options),
            _ if (stream_size as usize) > data.len() => warn(output, 0, "Truncated object"),
            "\u{1}CompObj" => {
                if let Some(length) = data.get(0x1c..0x20).map(|bytes| order.u32(bytes)) {
                    push(output, "CompObjUserTypeLen", length.into(), None);
                    if let Some(text) = data.get(0x20..0x20 + length as usize) {
                        let text = string(text);
                        state.user_type = Some(text.clone());
                        push(output, "CompObjUserType", text.into(), None);
                    }
                }
            }
            "ICC Profile 0001" if data.len() > 0x1c => {
                data.truncate(stream_size as usize);
                Family::Icc.extract(&data[0x1c..], 0, output, options);
            }
            "Current User" => {
                data.truncate(stream_size as usize);
                if data.len() >= 12 {
                    let size = ByteOrder::Little.u32(&data[4..]) as usize;
                    let at = ByteOrder::Little.u32(&data[8..]) as usize;
                    if let Some(len) = size.checked_sub(at + 4)
                        && data.len() >= size + 8
                    {
                        let user = &data[8 + at..8 + at + len];
                        push(output, "CurrentUser", string(user).into(), None);
                    }
                }
            }
            "\u{5}Screen Nail" | "Audio Stream" | "Property" | "Subimage 0000 Header" => {
                data.truncate(stream_size as usize);
                image_stream(stream, &data, output, state, options);
            }
            "Preview" => {
                data.truncate(stream_size as usize);
                if data.len() > 47 && data[47..].starts_with(b"\xff\xd8\xff") {
                    push(
                        output,
                        "PreviewImage",
                        Value::Bytes(data[47..].to_vec()),
                        None,
                    );
                }
            }
            _ => {}
        }
    }
}

fn stream_name(stream: &str) -> &str {
    match stream {
        "\u{5}SummaryInformation" => "SummaryInfo",
        "\u{5}DocumentSummaryInformation" => "DocumentInfo",
        "\u{1}CompObj" => "CompObj",
        "ICC Profile 0001" => "ICC_Profile",
        "Current User" => "CurrentUser",
        _ => "PreviewImage",
    }
}

fn finish(output: Metadata, kind: String) -> Metadata {
    let mime = TYPES
        .iter()
        .chain(OTHER_TYPES)
        .find_map(|(name, mime)| (*name == kind).then_some(*mime))
        .unwrap_or("image/vnd.fpx");
    finish_as(output, &kind, &kind, mime)
}

fn finish_as(mut output: Metadata, kind: &str, extension: &str, mime: &str) -> Metadata {
    let mut file = blocks::file(kind, extension, mime);
    file.tags.append(&mut output.tags);
    file.diagnostics = output.diagnostics;
    file
}

#[derive(Default)]
struct State {
    software: Option<String>,
    user_type: Option<String>,
}

fn string(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    bytes[..end].iter().map(|&b| char::from(b)).collect()
}

fn decode(bytes: &[u8], code_page: Option<u32>) -> String {
    let text = match code_page {
        Some(65001) => String::from_utf8_lossy(bytes).into_owned(),
        Some(1200) => utf16(bytes, ByteOrder::Little),
        _ => {
            let table = code_page
                .and_then(|page| SINGLE_BYTE.binary_search_by_key(&page, |(id, _)| *id).ok())
                .map(|index| &SINGLE_BYTE[index].1);
            bytes
                .iter()
                .map(|&byte| match table {
                    Some(table) if byte >= 128 => {
                        char::from_u32(u32::from(table[usize::from(byte - 128)]))
                            .expect("valid code page mapping")
                    }
                    _ => char::from(byte),
                })
                .collect()
        }
    };
    text.split('\0').next().unwrap_or_default().to_owned()
}

fn utf16(bytes: &[u8], order: ByteOrder) -> String {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| order.u16(pair))
        .collect();
    String::from_utf16_lossy(&units)
}

pub(super) fn time_span(seconds: f64) -> String {
    if seconds == 0.0 {
        return "0".into();
    }
    if seconds < 60.0 {
        format!("{} seconds", crate::number::perl(seconds))
    } else if seconds < 3600.0 {
        format!("{:.1} minutes", seconds / 60.0)
    } else if seconds < 86400.0 {
        format!("{:.1} hours", seconds / 3600.0)
    } else {
        format!("{:.1} days", seconds / 86400.0)
    }
}

/// Decodes one fixed-width item.
type Reader = fn(ByteOrder, &[u8]) -> Value;

/// Reads one property value of `kind` at `*at`, as the reference's `ReadFPXValue`.
fn value(
    data: &[u8],
    at: &mut usize,
    kind: u32,
    mut no_pad: bool,
    code_page: Option<u32>,
    order: ByteOrder,
    output: &mut Metadata,
) -> Vec<Value> {
    let end = data.len();
    let format = kind & 0x0fff;
    let mut values = Vec::new();
    let fixed: Option<(usize, Reader)> = match format {
        2 | 11 => Some((2, |o, b| Value::Signed(i64::from(o.u16(b) as i16)))),
        3 | 10 => Some((4, |o, b| Value::Signed(i64::from(o.u32(b) as i32)))),
        4 => Some((4, |o, b| Value::Float(f64::from(f32::from_bits(o.u32(b)))))),
        5 => Some((8, |o, b| Value::Float(f64::from_bits(o.u64(b))))),
        16 => Some((1, |_, b| Value::Signed(i64::from(b[0] as i8)))),
        17 => Some((1, |_, b| Value::Unsigned(u64::from(b[0])))),
        18 => Some((2, |o, b| Value::Unsigned(u64::from(o.u16(b))))),
        19 => Some((4, |o, b| Value::Unsigned(u64::from(o.u32(b))))),
        20 => Some((8, |o, b| Value::Signed(o.u64(b) as i64))),
        21 => Some((8, |o, b| Value::Unsigned(o.u64(b)))),
        _ => None,
    };
    let variable = match format {
        7 | 64 => Some(8),
        8 | 12 | 30 | 31 | 65 | 71 => Some(4),
        72 => Some(16),
        _ => None,
    };
    if fixed.is_none() && variable.is_none() {
        if kind == 0 {
            values.push(Value::Text(String::new()));
        }
        return values;
    }
    let mut count = 1;
    let flags = kind & 0xf000;
    if flags == VT_VECTOR {
        no_pad = true;
        if *at + 4 > end {
            warn(output, *at as u64, "Incorrect FPX VT_VECTOR size");
            return values;
        }
        count = order.u32(&data[*at..]) as usize;
        if count == 0 {
            values.push(Value::Text(String::new()));
        }
        *at += 4;
    } else if flags != 0 {
        warn(output, *at as u64, "Unknown FPX property");
        return values;
    }
    if let Some((width, read)) = fixed {
        // the reference advances by count squared times the width, so do the same
        let size = width.saturating_mul(count);
        if *at + size > end {
            warn(
                output,
                *at as u64,
                format!("Incorrect FPX {} size", fixed_name(format)),
            );
            return values;
        }
        values.extend(
            data[*at..*at + size]
                .chunks_exact(width)
                .map(|bytes| read(order, bytes)),
        );
        *at += (count.saturating_mul(size) + 3) & !3;
        return values;
    }
    let size = variable.unwrap_or(4);
    let mut previous: Option<usize> = None;
    for _ in 0..count {
        if *at + size > end {
            warn(
                output,
                *at as u64,
                format!("Truncated FPX {} value", variable_name(format)),
            );
            break;
        }
        // vector items are sometimes padded to 4 bytes and sometimes not
        if no_pad && let Some(len) = previous.filter(|len| len & 3 != 0) {
            let pad = 4 - (len & 3);
            if *at + pad + size <= end && data[*at..*at + pad].iter().all(|&b| b == 0) {
                *at += pad;
            }
        }
        previous = None;
        let item = match format {
            12 => {
                let sub = order.u32(&data[*at..]);
                *at += size;
                let items = value(data, at, sub, no_pad, code_page, order, output);
                let Some(item) = join(items) else { break };
                values.push(item);
                continue;
            }
            64 => {
                let seconds = 1e-7 * order.u64(&data[*at..]) as f64;
                // spans shorter than a year stay seconds, as the reference does
                if seconds > 365.0 * 86400.0 {
                    Value::Text(file_time(data, *at, order))
                } else {
                    Value::Float(seconds)
                }
            }
            7 => {
                let days = f64::from_bits(order.u64(&data[*at..]));
                let seconds = if days == 0.0 {
                    0.0
                } else {
                    (days - 25569.0) * 86400.0
                };
                Value::Text(unix_time(seconds))
            }
            8 | 30 | 31 => {
                let mut len = order.u32(&data[*at..]) as usize;
                if format == 31 {
                    len *= 2;
                }
                if *at + len + 4 > end {
                    warn(
                        output,
                        *at as u64,
                        format!("Truncated {} value", variable_name(format)),
                    );
                    break;
                }
                let bytes = &data[*at + 4..*at + 4 + len];
                let text = if format == 31 {
                    let text = utf16(bytes, order);
                    text.split('\0').next().unwrap_or_default().to_owned()
                } else {
                    decode(bytes, code_page)
                };
                previous = Some(len);
                *at += if no_pad { len } else { (len + 3) & !3 };
                Value::Text(text)
            }
            65 | 71 => {
                let len = order.u32(&data[*at..]) as usize;
                if *at + len + 4 > end {
                    warn(
                        output,
                        *at as u64,
                        format!("Truncated {} value", variable_name(format)),
                    );
                    break;
                }
                let bytes = data[*at + 4..*at + 4 + len].to_vec();
                *at += (len + 3) & !3;
                Value::Bytes(bytes)
            }
            _ => Value::Text(guid(&data[*at..*at + 16], order)),
        };
        *at += size;
        values.push(item);
    }
    values
}

fn file_time(data: &[u8], at: usize, order: ByteOrder) -> String {
    let day = 86400.0;
    let mut seconds = 1e-7 * order.u64(&data[at..]) as f64;
    let zero = 134_774.0 * day;
    seconds -= zero;
    let century = 100.0 * 365.0 * day;
    if !(0.0..=century).contains(&seconds) {
        // some software writes the wrong byte order within each word
        let high = ByteOrder::Big.u32(&data[at..]) as f64;
        let low = ByteOrder::Big.u32(&data[at + 4..]) as f64;
        let swapped = (high + low * 4_294_967_296.0) * 1e-7 - zero;
        if swapped > 0.0 && swapped < century {
            seconds = swapped;
        } else if seconds < 0.0 && seconds + zero > 0.0 {
            seconds += zero;
        }
    }
    unix_time(seconds)
}

/// The reference's `GetGUID`, which reads the first three fields little-endian.
fn guid(bytes: &[u8], _: ByteOrder) -> String {
    let order = ByteOrder::Little;
    format!(
        "{:08X}-{:04X}-{:04X}-{}-{}",
        order.u32(bytes),
        order.u16(&bytes[4..]),
        order.u16(&bytes[6..]),
        hex(&bytes[8..10]),
        hex(&bytes[10..16])
    )
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}

fn fixed_name(format: u32) -> &'static str {
    match format {
        2 | 11 => "int16s",
        3 | 10 => "int32s",
        4 => "float",
        5 => "double",
        16 => "int8s",
        17 => "int8u",
        18 => "int16u",
        19 => "int32u",
        20 => "int64s",
        _ => "int64u",
    }
}

fn variable_name(format: u32) -> &'static str {
    match format {
        7 => "VT_DATE",
        8 => "VT_BSTR",
        12 => "VT_VARIANT",
        30 => "VT_LPSTR",
        31 => "VT_LPWSTR",
        64 => "VT_FILETIME",
        65 => "VT_BLOB",
        71 => "VT_CF",
        _ => "VT_CLSID",
    }
}

/// A nested value in scalar context: several items join with the list separator.
fn join(items: Vec<Value>) -> Option<Value> {
    match items.len() {
        0 => None,
        1 => items.into_iter().next(),
        _ => Some(Value::Text(
            items
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", "),
        )),
    }
}

/// Parses a property set stream, as the reference's `ProcessProperties`.
/// `multi` also reads the second, user-defined section.
fn properties(data: &[u8], table: Table, output: &mut Metadata, state: &mut State) {
    if data.len() < 48 {
        warn(output, 0, "Truncated FPX properties");
        return;
    }
    // the byte order mark decides, whatever the file header said
    let order = match data[..2] {
        [0xfe, 0xff] => ByteOrder::Little,
        [0xff, 0xfe] => ByteOrder::Big,
        _ => {
            warn(output, 0, "Bad FPX property byte order mark");
            return;
        }
    };
    let mut pos = order.u32(&data[44..]) as usize;
    if pos < 48 {
        warn(output, 0, "Bad FPX property section offset");
        return;
    }
    let end = data.len();
    for _ in 0..2 {
        if pos + 8 > end {
            break;
        }
        let size = order.u32(&data[pos..]) as usize;
        if size == 0 {
            break;
        }
        let entries = order.u32(&data[pos + 4..]) as usize;
        if entries
            .checked_mul(8)
            .and_then(|bytes| bytes.checked_add(pos + 8))
            .is_none_or(|stop| stop > end)
        {
            warn(output, pos as u64, "Truncated property list");
            break;
        }
        let mut dictionary: HashMap<u32, String> = HashMap::new();
        let mut code_page = None;
        let mut index = 0;
        while index < entries {
            let entry = pos + 8 + 8 * index;
            let id = order.u32(&data[entry..]);
            let offset = order.u32(&data[entry + 4..]) as usize;
            let Some(start) = (pos + 4).checked_add(offset).filter(|&start| start < end) else {
                break;
            };
            let kind = order.u32(&data[pos + offset..]);
            index += 1;
            let mut at = start;
            if id == 0 {
                for _ in 0..kind {
                    if at + 8 > end {
                        break;
                    }
                    let key = order.u32(&data[at..]);
                    let len = order.u32(&data[at + 4..]) as usize;
                    at += 8 + len;
                    if at > end {
                        break;
                    }
                    let name = string(&data[at - len..at]);
                    if !name.is_empty() {
                        dictionary.insert(key, name);
                    }
                }
                continue;
            }
            let custom = dictionary.get(&id).cloned();
            let values = value(data, &mut at, kind, false, code_page, order, output);
            if values.is_empty() {
                warn(output, start as u64, "Error reading property value");
                continue;
            }
            if custom.is_none() && (id == 1 || id == 0x8000_0000) {
                let value = values[0].clone();
                if id == 1 {
                    let page = match value {
                        Value::Signed(page) if page < 0 => page + 0x10000,
                        ref other => other.as_f64().unwrap_or_default() as i64,
                    };
                    code_page = u32::try_from(page).ok();
                    let label = CODE_PAGES
                        .iter()
                        .find_map(|(id, name)| (i64::from(*id) == page).then_some(*name))
                        .map_or_else(|| format!("Unknown ({page})"), str::to_owned);
                    push(output, "CodePage", Value::Signed(page), Some(label));
                } else {
                    push(output, "LocaleIndicator", value, None);
                }
                continue;
            }
            let name = match &custom {
                Some(name) if name == "_PID_LINKBASE" || name == "_PID_HLINKS" => name.clone(),
                Some(name) => tag_name(name),
                None => match table.name(id, false) {
                    Some(name) => name.to_owned(),
                    None => continue,
                },
            };
            if name.is_empty() {
                continue;
            }
            if table.summary() || custom.is_some() || values.len() > 1 {
                emit(output, state, &name, values, custom.is_some(), order);
            } else {
                let value = values.into_iter().next().expect("one value");
                let (value, display) = image_value(&name, value);
                push(output, &name, value, display);
            }
        }
        if index < entries {
            warn(output, pos as u64, "Truncated property data");
        }
        if table != Table::Document {
            break;
        }
        pos += size;
    }
}

/// A dictionary name made into a tag name: words capitalized, odd characters dropped.
fn tag_name(name: &str) -> String {
    let mut out = String::new();
    let mut upper = true;
    for ch in name.chars() {
        if ch == ' ' {
            upper = true;
            continue;
        }
        let ch = if upper { ch.to_ascii_uppercase() } else { ch };
        upper = false;
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch);
        }
    }
    out
}

fn yes_no(value: &Value) -> Option<String> {
    Some(match value.as_f64()? as i64 {
        0 => "No".into(),
        1 => "Yes".into(),
        other => format!("Unknown ({other})"),
    })
}

fn emit(
    output: &mut Metadata,
    state: &mut State,
    name: &str,
    values: Vec<Value>,
    custom: bool,
    order: ByteOrder,
) {
    let first = values[0].clone();
    if values.len() > 1 {
        let printed = values
            .iter()
            .map(|item| Value::Text(item.to_string()))
            .collect();
        if name == "TitleOfParts"
            && let Value::Text(text) = &first
            && text.starts_with("3ds Max")
        {
            state.software = Some("3ds Max".into());
        }
        let mut tag = Tag::new(Group::FlashPix, name, Value::List(values));
        tag.list = true;
        tag.printed = Some(Value::List(printed));
        output.tags.push(tag);
        return;
    }
    let (name, value, display) = match (name, custom) {
        ("_PID_LINKBASE", _) => {
            let Value::Bytes(bytes) = &first else { return };
            let text = utf16(bytes, ByteOrder::Little);
            (
                "HyperlinkBase",
                Value::Text(text.split('\0').next().unwrap_or_default().into()),
                None,
            )
        }
        ("_PID_HLINKS", _) => {
            let Value::Bytes(bytes) = &first else { return };
            let links = hyperlinks(bytes, order, output);
            let printed = links.clone();
            let mut tag = Tag::new(Group::FlashPix, "Hyperlinks", Value::List(links));
            tag.list = true;
            tag.printed = Some(Value::List(printed));
            output.tags.push(tag);
            return;
        }
        (_, true) => (name, first, None),
        ("TotalEditTime", _) => {
            let display = first.as_f64().map(time_span);
            (name, first, display)
        }
        ("Software", _) => {
            state.software = Some(first.to_string());
            (name, first, None)
        }
        ("TitleOfParts", _) => {
            if first.to_string().starts_with("3ds Max") {
                state.software = Some("3ds Max".into());
            }
            (name, first, None)
        }
        ("Security", _) => {
            let display = first.as_f64().map(|bits| security(bits as u64));
            (name, first, display)
        }
        ("ScaleCrop" | "LinksUpToDate" | "SharedDoc" | "HyperlinksChanged", _) => {
            let display = yes_no(&first);
            (name, first, display)
        }
        ("AppVersion", _) => {
            let raw = first.as_f64().unwrap_or_default() as i64;
            let text = format!("{}.{:04}", raw >> 16, raw & 0xffff);
            (name, Value::Text(text), None)
        }
        _ => (name, first, None),
    };
    push(output, name, value, display);
}

fn security(bits: u64) -> String {
    if bits == 0 {
        return "None".into();
    }
    let names = [
        "Password protected",
        "Read-only recommended",
        "Read-only enforced",
        "Locked for annotations",
    ];
    (0..64)
        .filter(|bit| bits & (1 << bit) != 0)
        .map(|bit| {
            names
                .get(bit)
                .map_or_else(|| format!("[{bit}]"), |name| (*name).to_owned())
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The reference's `ProcessHyperlinks`: six variants per link, address and subaddress last.
fn hyperlinks(bytes: &[u8], order: ByteOrder, output: &mut Metadata) -> Vec<Value> {
    if bytes.len() < 4 {
        return Vec::new();
    }
    let count = order.u32(bytes);
    let mut at = 4;
    let mut items = Vec::new();
    for _ in 0..count {
        let found = value(bytes, &mut at, 12, false, None, order, output);
        let Some(item) = join(found) else {
            break;
        };
        items.push(item);
    }
    items
        .chunks(6)
        .filter_map(|link: &[Value]| {
            let mut address = link.get(4)?.to_string();
            if let Some(sub) = link
                .get(5)
                .map(ToString::to_string)
                .filter(|s| !s.is_empty())
            {
                address = format!("{address}#{sub}");
            }
            Some(Value::Text(address))
        })
        .collect()
}

const CODE_PAGES: &[(u32, &str)] = &[
    (37, "IBM EBCDIC US-Canada"),
    (437, "DOS United States"),
    (500, "IBM EBCDIC International"),
    (708, "Arabic (ASMO 708)"),
    (709, "Arabic (ASMO-449+, BCON V4)"),
    (710, "Arabic - Transparent Arabic"),
    (720, "DOS Arabic (Transparent ASMO)"),
    (737, "DOS Greek (formerly 437G)"),
    (775, "DOS Baltic"),
    (850, "DOS Latin 1 (Western European)"),
    (852, "DOS Latin 2 (Central European)"),
    (855, "DOS Cyrillic (primarily Russian)"),
    (857, "DOS Turkish"),
    (858, "DOS Multilingual Latin 1 with Euro"),
    (860, "DOS Portuguese"),
    (861, "DOS Icelandic"),
    (862, "DOS Hebrew"),
    (863, "DOS French Canadian"),
    (864, "DOS Arabic"),
    (865, "DOS Nordic"),
    (866, "DOS Russian (Cyrillic)"),
    (869, "DOS Modern Greek"),
    (870, "IBM EBCDIC Multilingual/ROECE (Latin 2)"),
    (874, "Windows Thai (same as 28605, ISO 8859-15)"),
    (875, "IBM EBCDIC Greek Modern"),
    (932, "Windows Japanese (Shift-JIS)"),
    (936, "Windows Simplified Chinese (PRC, Singapore)"),
    (949, "Windows Korean (Unified Hangul Code)"),
    (950, "Windows Traditional Chinese (Taiwan)"),
    (1026, "IBM EBCDIC Turkish (Latin 5)"),
    (1047, "IBM EBCDIC Latin 1/Open System"),
    (1140, "IBM EBCDIC US-Canada with Euro"),
    (1141, "IBM EBCDIC Germany with Euro"),
    (1142, "IBM EBCDIC Denmark-Norway with Euro"),
    (1143, "IBM EBCDIC Finland-Sweden with Euro"),
    (1144, "IBM EBCDIC Italy with Euro"),
    (1145, "IBM EBCDIC Latin America-Spain with Euro"),
    (1146, "IBM EBCDIC United Kingdom with Euro"),
    (1147, "IBM EBCDIC France with Euro"),
    (1148, "IBM EBCDIC International with Euro"),
    (1149, "IBM EBCDIC Icelandic with Euro"),
    (1200, "Unicode UTF-16, little endian"),
    (1201, "Unicode UTF-16, big endian"),
    (1250, "Windows Latin 2 (Central European)"),
    (1251, "Windows Cyrillic"),
    (1252, "Windows Latin 1 (Western European)"),
    (1253, "Windows Greek"),
    (1254, "Windows Turkish"),
    (1255, "Windows Hebrew"),
    (1256, "Windows Arabic"),
    (1257, "Windows Baltic"),
    (1258, "Windows Vietnamese"),
    (1361, "Korean (Johab)"),
    (10000, "Mac Roman (Western European)"),
    (10001, "Mac Japanese"),
    (10002, "Mac Traditional Chinese"),
    (10003, "Mac Korean"),
    (10004, "Mac Arabic"),
    (10005, "Mac Hebrew"),
    (10006, "Mac Greek"),
    (10007, "Mac Cyrillic"),
    (10008, "Mac Simplified Chinese"),
    (10010, "Mac Romanian"),
    (10017, "Mac Ukrainian"),
    (10021, "Mac Thai"),
    (10029, "Mac Latin 2 (Central European)"),
    (10079, "Mac Icelandic"),
    (10081, "Mac Turkish"),
    (10082, "Mac Croatian"),
    (12000, "Unicode UTF-32, little endian"),
    (12001, "Unicode UTF-32, big endian"),
    (20000, "CNS Taiwan"),
    (20001, "TCA Taiwan"),
    (20002, "Eten Taiwan"),
    (20003, "IBM5550 Taiwan"),
    (20004, "TeleText Taiwan"),
    (20005, "Wang Taiwan"),
    (20105, "IA5 (IRV International Alphabet No. 5, 7-bit)"),
    (20106, "IA5 German (7-bit)"),
    (20107, "IA5 Swedish (7-bit)"),
    (20108, "IA5 Norwegian (7-bit)"),
    (20127, "US-ASCII (7-bit)"),
    (20261, "T.61"),
    (20269, "ISO 6937 Non-Spacing Accent"),
    (20273, "IBM EBCDIC Germany"),
    (20277, "IBM EBCDIC Denmark-Norway"),
    (20278, "IBM EBCDIC Finland-Sweden"),
    (20280, "IBM EBCDIC Italy"),
    (20284, "IBM EBCDIC Latin America-Spain"),
    (20285, "IBM EBCDIC United Kingdom"),
    (20290, "IBM EBCDIC Japanese Katakana Extended"),
    (20297, "IBM EBCDIC France"),
    (20420, "IBM EBCDIC Arabic"),
    (20423, "IBM EBCDIC Greek"),
    (20424, "IBM EBCDIC Hebrew"),
    (20833, "IBM EBCDIC Korean Extended"),
    (20838, "IBM EBCDIC Thai"),
    (20866, "Russian/Cyrillic (KOI8-R)"),
    (20871, "IBM EBCDIC Icelandic"),
    (20880, "IBM EBCDIC Cyrillic Russian"),
    (20905, "IBM EBCDIC Turkish"),
    (20924, "IBM EBCDIC Latin 1/Open System with Euro"),
    (20932, "Japanese (JIS 0208-1990 and 0121-1990)"),
    (20936, "Simplified Chinese (GB2312)"),
    (20949, "Korean Wansung"),
    (21025, "IBM EBCDIC Cyrillic Serbian-Bulgarian"),
    (21027, "Extended Alpha Lowercase (deprecated)"),
    (21866, "Ukrainian/Cyrillic (KOI8-U)"),
    (28591, "ISO 8859-1 Latin 1 (Western European)"),
    (28592, "ISO 8859-2 (Central European)"),
    (28593, "ISO 8859-3 Latin 3"),
    (28594, "ISO 8859-4 Baltic"),
    (28595, "ISO 8859-5 Cyrillic"),
    (28596, "ISO 8859-6 Arabic"),
    (28597, "ISO 8859-7 Greek"),
    (28598, "ISO 8859-8 Hebrew (Visual)"),
    (28599, "ISO 8859-9 Turkish"),
    (28603, "ISO 8859-13 Estonian"),
    (28605, "ISO 8859-15 Latin 9"),
    (29001, "Europa 3"),
    (38598, "ISO 8859-8 Hebrew (Logical)"),
    (50220, "ISO 2022 Japanese with no halfwidth Katakana (JIS)"),
    (
        50221,
        "ISO 2022 Japanese with halfwidth Katakana (JIS-Allow 1 byte Kana)",
    ),
    (
        50222,
        "ISO 2022 Japanese JIS X 0201-1989 (JIS-Allow 1 byte Kana - SO/SI)",
    ),
    (50225, "ISO 2022 Korean"),
    (50227, "ISO 2022 Simplified Chinese"),
    (50229, "ISO 2022 Traditional Chinese"),
    (50930, "EBCDIC Japanese (Katakana) Extended"),
    (50931, "EBCDIC US-Canada and Japanese"),
    (50933, "EBCDIC Korean Extended and Korean"),
    (
        50935,
        "EBCDIC Simplified Chinese Extended and Simplified Chinese",
    ),
    (50936, "EBCDIC Simplified Chinese"),
    (50937, "EBCDIC US-Canada and Traditional Chinese"),
    (50939, "EBCDIC Japanese (Latin) Extended and Japanese"),
    (51932, "EUC Japanese"),
    (51936, "EUC Simplified Chinese"),
    (51949, "EUC Korean"),
    (51950, "EUC Traditional Chinese"),
    (52936, "HZ-GB2312 Simplified Chinese"),
    (
        54936,
        "Windows XP and later: GB18030 Simplified Chinese (4 byte)",
    ),
    (57002, "ISCII Devanagari"),
    (57003, "ISCII Bengali"),
    (57004, "ISCII Tamil"),
    (57005, "ISCII Telugu"),
    (57006, "ISCII Assamese"),
    (57007, "ISCII Oriya"),
    (57008, "ISCII Kannada"),
    (57009, "ISCII Malayalam"),
    (57010, "ISCII Gujarati"),
    (57011, "ISCII Punjabi"),
    (65000, "Unicode (UTF-7)"),
    (65001, "Unicode (UTF-8)"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_times_and_dictionary_names() {
        // 2007-02-09 16:23:23 UTC, as the reference prints the fixture's CreateDate
        assert_eq!(unix_time(1_171_038_203.4), "2007:02:09 16:23:23");
        assert_eq!(unix_time(1_171_038_203.6), "2007:02:09 16:23:24");
        assert_eq!(unix_time(-86400.0), "1969:12:31 00:00:00");
        assert_eq!(time_span(266.0), "4.4 minutes");
        assert_eq!(tag_name("custom text!"), "CustomText");
    }
}
