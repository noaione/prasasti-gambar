use crate::Value;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Format {
    Int,
    Digits,
    Text,
    Binary,
}

use Format::{Binary, Digits, Int, Text};

/// (record, dataset, name, format, list, minimum length, maximum length)
pub(super) type Dataset = (u8, u8, &'static str, Format, bool, usize, usize);

// IPTC IIM 4.2 dataset names as ExifTool 13.64 spells them.
pub(super) const DATASETS: &[Dataset] = &[
    (1, 0, "EnvelopeRecordVersion", Int, false, 2, 2),
    (1, 5, "Destination", Text, true, 0, 1024),
    (1, 20, "FileFormat", Int, false, 2, 2),
    (1, 22, "FileVersion", Int, false, 2, 2),
    (1, 30, "ServiceIdentifier", Text, false, 0, 10),
    (1, 40, "EnvelopeNumber", Digits, false, 8, 8),
    (1, 50, "ProductID", Text, true, 0, 32),
    (1, 60, "EnvelopePriority", Digits, false, 1, 1),
    (1, 70, "DateSent", Digits, false, 8, 8),
    (1, 80, "TimeSent", Text, false, 11, 11),
    (1, 90, "CodedCharacterSet", Text, false, 0, 32),
    (1, 100, "UniqueObjectName", Text, false, 14, 80),
    (1, 120, "ARMIdentifier", Int, false, 2, 2),
    (1, 122, "ARMVersion", Int, false, 2, 2),
    (2, 0, "ApplicationRecordVersion", Int, false, 2, 2),
    (2, 3, "ObjectTypeReference", Text, false, 3, 67),
    (2, 4, "ObjectAttributeReference", Text, true, 4, 68),
    (2, 5, "ObjectName", Text, false, 0, 64),
    (2, 7, "EditStatus", Text, false, 0, 64),
    (2, 8, "EditorialUpdate", Digits, false, 2, 2),
    (2, 10, "Urgency", Digits, false, 1, 1),
    (2, 12, "SubjectReference", Text, true, 13, 236),
    (2, 15, "Category", Text, false, 0, 3),
    (2, 20, "SupplementalCategories", Text, true, 0, 32),
    (2, 22, "FixtureIdentifier", Text, false, 0, 32),
    (2, 25, "Keywords", Text, true, 0, 64),
    (2, 26, "ContentLocationCode", Text, true, 3, 3),
    (2, 27, "ContentLocationName", Text, true, 0, 64),
    (2, 30, "ReleaseDate", Digits, false, 8, 8),
    (2, 35, "ReleaseTime", Text, false, 11, 11),
    (2, 37, "ExpirationDate", Digits, false, 8, 8),
    (2, 38, "ExpirationTime", Text, false, 11, 11),
    (2, 40, "SpecialInstructions", Text, false, 0, 256),
    (2, 42, "ActionAdvised", Digits, false, 2, 2),
    (2, 45, "ReferenceService", Text, true, 0, 10),
    (2, 47, "ReferenceDate", Digits, true, 8, 8),
    (2, 50, "ReferenceNumber", Digits, true, 8, 8),
    (2, 55, "DateCreated", Digits, false, 8, 8),
    (2, 60, "TimeCreated", Text, false, 11, 11),
    (2, 62, "DigitalCreationDate", Digits, false, 8, 8),
    (2, 63, "DigitalCreationTime", Text, false, 11, 11),
    (2, 65, "OriginatingProgram", Text, false, 0, 32),
    (2, 70, "ProgramVersion", Text, false, 0, 10),
    (2, 75, "ObjectCycle", Text, false, 1, 1),
    (2, 80, "By-line", Text, true, 0, 32),
    (2, 85, "By-lineTitle", Text, true, 0, 32),
    (2, 90, "City", Text, false, 0, 32),
    (2, 92, "Sub-location", Text, false, 0, 32),
    (2, 95, "Province-State", Text, false, 0, 32),
    (2, 100, "Country-PrimaryLocationCode", Text, false, 3, 3),
    (2, 101, "Country-PrimaryLocationName", Text, false, 0, 64),
    (2, 103, "OriginalTransmissionReference", Text, false, 0, 32),
    (2, 105, "Headline", Text, false, 0, 256),
    (2, 110, "Credit", Text, false, 0, 32),
    (2, 115, "Source", Text, false, 0, 32),
    (2, 116, "CopyrightNotice", Text, false, 0, 128),
    (2, 118, "Contact", Text, true, 0, 128),
    (2, 120, "Caption-Abstract", Text, false, 0, 2000),
    (2, 121, "LocalCaption", Text, false, 0, 256),
    (2, 122, "Writer-Editor", Text, true, 0, 32),
    (2, 125, "RasterizedCaption", Binary, false, 7360, 7360),
    (2, 130, "ImageType", Text, false, 2, 2),
    (2, 131, "ImageOrientation", Text, false, 1, 1),
    (2, 135, "LanguageIdentifier", Text, false, 2, 3),
    (2, 150, "AudioType", Text, false, 2, 2),
    (2, 151, "AudioSamplingRate", Digits, false, 6, 6),
    (2, 152, "AudioSamplingResolution", Digits, false, 2, 2),
    (2, 153, "AudioDuration", Digits, false, 6, 6),
    (2, 154, "AudioOutcue", Text, false, 0, 64),
    (2, 184, "JobID", Text, false, 0, 64),
    (2, 185, "MasterDocumentID", Text, false, 0, 256),
    (2, 186, "ShortDocumentID", Text, false, 0, 64),
    (2, 187, "UniqueDocumentID", Text, false, 0, 128),
    (2, 188, "OwnerID", Text, false, 0, 128),
    (2, 200, "ObjectPreviewFileFormat", Int, false, 2, 2),
    (2, 201, "ObjectPreviewFileVersion", Int, false, 2, 2),
    (2, 202, "ObjectPreviewData", Binary, false, 0, 256000),
    (2, 221, "Prefs", Text, false, 0, 64),
    (2, 225, "ClassifyState", Text, false, 0, 64),
    (2, 228, "SimilarityIndex", Text, false, 0, 32),
    (2, 230, "DocumentNotes", Text, false, 0, 1024),
    (2, 231, "DocumentHistory", Text, false, 0, 256),
    (2, 232, "ExifCameraInfo", Text, false, 0, 4096),
    (2, 255, "CatalogSets", Text, true, 0, 256),
];

const FILE_FORMATS: &[&str] = &[
    "No ObjectData",
    "IPTC-NAA Digital Newsphoto Parameter Record",
    "IPTC7901 Recommended Message Format",
    "Tagged Image File Format (Adobe/Aldus Image data)",
    "Illustrator (Adobe Graphics data)",
    "AppleSingle (Apple Computer Inc)",
    "NAA 89-3 (ANPA 1312)",
    "MacBinary II",
    "IPTC Unstructured Character Oriented File Format (UCOFF)",
    "United Press International ANPA 1312 variant",
    "United Press International Down-Load Message",
    "JPEG File Interchange (JFIF)",
    "Photo-CD Image-Pac (Eastman Kodak)",
    "Bit Mapped Graphics File [.BMP] (Microsoft)",
    "Digital Audio File [.WAV] (Microsoft & Creative Labs)",
    "Audio plus Moving Video [.AVI] (Microsoft)",
    "PC DOS/Windows Executable Files [.COM][.EXE]",
    "Compressed Binary File [.ZIP] (PKWare Inc)",
    "Audio Interchange File Format AIFF (Apple Computer Inc)",
    "RIFF Wave (Microsoft Corporation)",
    "Freehand (Macromedia/Aldus)",
    "Hypertext Markup Language [.HTML] (The Internet Society)",
    "MPEG 2 Audio Layer 2 (Musicom), ISO/IEC",
    "MPEG 2 Audio Layer 3, ISO/IEC",
    "Portable Document File [.PDF] Adobe",
    "News Industry Text Format (NITF)",
    "Tape Archive [.TAR]",
    "Tidningarnas Telegrambyra NITF version (TTNITF DTD)",
    "Ritzaus Bureau NITF version (RBNITF DTD)",
    "Corel Draw [.CDR]",
];

pub(super) fn dataset(record: u8, id: u8) -> Option<&'static Dataset> {
    DATASETS
        .iter()
        .find(|entry| entry.0 == record && entry.1 == id)
}

fn priority(value: &str) -> Option<String> {
    let suffix = match value {
        "0" => " (reserved)",
        "1" => " (most urgent)",
        "5" => " (normal urgency)",
        "8" => " (least urgent)",
        "9" => " (user-defined priority)",
        "2" | "3" | "4" | "6" | "7" => "",
        _ => return None,
    };
    Some(format!("{value}{suffix}"))
}

pub(super) fn display(record: u8, id: u8, value: &Value) -> Option<String> {
    let text = value.to_string();
    let known = match (record, id) {
        (1, 20) | (2, 200) => value
            .as_u64()
            .and_then(|index| FILE_FORMATS.get(usize::try_from(index).ok()?))
            .map(|name| (*name).to_owned()),
        (1, 60) | (2, 10) => priority(&text),
        (2, 8) => (text == "01").then(|| "Additional language".into()),
        (2, 42) => match text.as_str() {
            "01" => Some("Object Kill"),
            "02" => Some("Object Replace"),
            "03" => Some("Object Append"),
            "04" => Some("Object Reference"),
            _ => None,
        }
        .map(Into::into),
        (2, 75) => match text.as_str() {
            "a" => Some("Morning"),
            "b" => Some("Both Morning and Evening"),
            "p" => Some("Evening"),
            _ => None,
        }
        .map(Into::into),
        (2, 131) => match text.as_str() {
            "L" => Some("Landscape"),
            "P" => Some("Portrait"),
            "S" => Some("Square"),
            _ => None,
        }
        .map(Into::into),
        (2, 221) => return prefs(&text),
        _ => return None,
    };
    Some(known.unwrap_or_else(|| format!("Unknown ({text})")))
}

/// Photo Mechanic preferences: `tagged:class:rating:frame`.
fn prefs(text: &str) -> Option<String> {
    let mut parts = text.splitn(4, ':').map(str::trim_start);
    let [tagged, class, rating, frame] =
        [parts.next()?, parts.next()?, parts.next()?, parts.next()?];
    let number = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    let frame = frame.split_whitespace().next().unwrap_or("");
    (number(tagged) && number(class) && number(rating))
        .then(|| format!("Tagged:{tagged}, ColorClass:{class}, Rating:{rating}, FrameNum:{frame}"))
}

/// Finds a dataset by its tag name, ignoring ASCII case.
pub(super) fn by_name(name: &str) -> Option<&'static Dataset> {
    DATASETS
        .iter()
        .find(|entry| entry.2.eq_ignore_ascii_case(name))
}

/// Dates are digits in `YYYYMMDD` form; the reference converts them on read.
pub(super) fn is_date(record: u8, id: u8) -> bool {
    matches!((record, id), (1, 70) | (2, 30 | 37 | 47 | 55 | 62))
}

/// Times are text in `HHMMSS+HHMM` form; the reference converts them on read.
pub(super) fn is_time(record: u8, id: u8) -> bool {
    matches!((record, id), (1, 80) | (2, 35 | 38 | 60 | 63))
}
