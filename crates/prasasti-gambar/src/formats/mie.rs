//! Reads MIE documents the way the reference's `ProcessMIE` and
//! `ProcessMIEGroup` do: element by element, so a damaged element keeps the
//! tags read before it.

use std::collections::HashMap;

use crate::formats::blocks::decompress;
use crate::{Group, Metadata, ReadOptions, Tag, Value, exif, icc, xmp};

/// The reference's MIE tag tables.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Table {
    Main,
    Meta,
    Doc,
    Geo,
    Gps,
    Utm,
    Image,
    Preview,
    Thumbnail,
    Audio,
    Video,
    Camera,
    Orient,
    Lens,
    Extender,
    Flash,
    MakerNotes,
    Canon,
    Unknown,
}

impl Table {
    fn group(self) -> &'static str {
        match self {
            Self::Main => "MIE-Main",
            Self::Meta => "MIE-Meta",
            Self::Doc => "MIE-Doc",
            Self::Geo => "MIE-Geo",
            Self::Gps => "MIE-GPS",
            Self::Utm => "MIE-UTM",
            Self::Image => "MIE-Image",
            Self::Preview => "MIE-Preview",
            Self::Thumbnail => "MIE-Thumbnail",
            Self::Audio => "MIE-Audio",
            Self::Video => "MIE-Video",
            Self::Camera => "MIE-Camera",
            Self::Orient => "MIE-Orient",
            Self::Lens => "MIE-Lens",
            Self::Extender => "MIE-Extender",
            Self::Flash => "MIE-Flash",
            Self::MakerNotes => "MIE-MakerNotes",
            Self::Canon => "MIE-Canon",
            Self::Unknown => "MIE-Unknown",
        }
    }
}

/// What an element holds besides a plain value.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Plain,
    Group(Table),
    Exif,
    Xmp,
    Iptc,
    Icc,
    /// ID3 and Canon VRD blocks, which have no reader here.
    Skipped,
    Binary,
    /// A preview whose first byte the reference repairs.
    Image,
}

#[derive(Clone, Copy, PartialEq)]
enum Print {
    None,
    /// `tr/ /x/`, for sizes and resolutions.
    Size,
    Duration,
    Exposure,
    Latitude,
    Longitude,
    Lookup(&'static [(i64, &'static str)]),
    /// `LimitLongValues`, for tags the tables do not know.
    Limit,
}

struct Info {
    name: String,
    kind: Kind,
    print: Print,
    /// A writable format other than `string`, which takes no language.
    numeric: bool,
}

const NO_YES: &[(i64, &str)] = &[(0, "No"), (1, "Yes")];
const DIFFERENTIAL: &[(i64, &str)] = &[(0, "No Correction"), (1, "Differential Corrected")];
const MEASURE_MODE: &[(i64, &str)] = &[(2, "2-D"), (3, "3-D")];

/// The table entry for `tag`: its name, kind, print conversion and whether
/// it has a numeric writable format.
fn lookup(table: Table, tag: &str) -> Option<Info> {
    use Kind::{Binary, Group as Sub, Image, Plain};
    use Print::{Exposure, Latitude, Longitude, Lookup, Size};
    let (name, kind, print, numeric): (&str, Kind, Print, bool) = match (table, tag) {
        (Table::Main, "0Type") => ("SubfileType", Plain, Print::None, false),
        (Table::Main, "0Vers") => ("MIEVersion", Plain, Print::None, false),
        (Table::Main, "1Directory") => ("SubfileDirectory", Plain, Print::None, false),
        (Table::Main, "1Name") => ("SubfileName", Plain, Print::None, false),
        (Table::Main, "2MIME") => ("SubfileMIMEType", Plain, Print::None, false),
        (Table::Main, "Meta") => ("Meta", Sub(Table::Meta), Print::None, false),
        (Table::Main, "data") => ("SubfileData", Binary, Print::None, true),
        (Table::Main, "rsrc") => ("SubfileResource", Binary, Print::None, true),
        (Table::Main, "zmd5") => ("MD5Digest", Plain, Print::None, false),
        (Table::Main, "zmie") => ("TrailerSignature", Plain, Print::None, true),
        (Table::Meta, "Audio") => ("Audio", Sub(Table::Audio), Print::None, false),
        (Table::Meta, "Camera") => ("Camera", Sub(Table::Camera), Print::None, false),
        (Table::Meta, "Document") => ("Document", Sub(Table::Doc), Print::None, false),
        (Table::Meta, "EXIF") => ("EXIF", Kind::Exif, Print::None, false),
        (Table::Meta, "Geo") => ("Geo", Sub(Table::Geo), Print::None, false),
        (Table::Meta, "ICCProfile") => ("ICC_Profile", Kind::Icc, Print::None, false),
        (Table::Meta, "ID3") => ("ID3", Kind::Skipped, Print::None, false),
        (Table::Meta, "IPTC") => ("IPTC", Kind::Iptc, Print::None, false),
        (Table::Meta, "Image") => ("Image", Sub(Table::Image), Print::None, false),
        (Table::Meta, "MakerNotes") => ("MakerNotes", Sub(Table::MakerNotes), Print::None, false),
        (Table::Meta, "Preview") => ("Preview", Sub(Table::Preview), Print::None, false),
        (Table::Meta, "Thumbnail") => ("Thumbnail", Sub(Table::Thumbnail), Print::None, false),
        (Table::Meta, "Video") => ("Video", Sub(Table::Video), Print::None, false),
        (Table::Meta, "XMP") => ("XMP", Kind::Xmp, Print::None, false),
        (Table::Doc, "Author" | "Comment" | "Contributors" | "Copyright" | "Keywords")
        | (Table::Doc, "References" | "Software" | "Title" | "URL")
        | (Table::Doc, "CreateDate" | "ModifyDate") => (tag, Plain, Print::None, false),
        (Table::Doc, "EMail") => ("Email", Plain, Print::None, false),
        (Table::Doc, "OriginalDate") => ("DateTimeOriginal", Plain, Print::None, false),
        (Table::Doc, "Phone") => ("PhoneNumber", Plain, Print::None, false),
        (Table::Geo, "Address" | "City" | "Country" | "PostalCode" | "State") => {
            (tag, Plain, Print::None, false)
        }
        (Table::Geo, "GPS") => ("GPS", Sub(Table::Gps), Print::None, false),
        (Table::Geo, "UTM") => ("UTM", Sub(Table::Utm), Print::None, false),
        (Table::Gps, "Altitude") => ("GPSAltitude", Plain, Print::None, true),
        (Table::Gps, "Bearing") => ("GPSDestBearing", Plain, Print::None, true),
        (Table::Gps, "Datum") => ("GPSMapDatum", Plain, Print::None, false),
        (Table::Gps, "Differential") => ("GPSDifferential", Plain, Lookup(DIFFERENTIAL), true),
        (Table::Gps, "Distance") => ("GPSDestDistance", Plain, Print::None, true),
        (Table::Gps, "Heading") => ("GPSTrack", Plain, Print::None, true),
        (Table::Gps, "Latitude") => ("GPSLatitude", Plain, Latitude, true),
        (Table::Gps, "Longitude") => ("GPSLongitude", Plain, Longitude, true),
        (Table::Gps, "MeasureMode") => ("GPSMeasureMode", Plain, Lookup(MEASURE_MODE), true),
        (Table::Gps, "Satellites") => ("GPSSatellites", Plain, Print::None, false),
        (Table::Gps, "Speed") => ("GPSSpeed", Plain, Print::None, true),
        (Table::Gps, "DateTime") => ("GPSDateTime", Plain, Print::None, false),
        (Table::Utm, "Datum") => ("UTMMapDatum", Plain, Print::None, false),
        (Table::Utm, "Easting") => ("UTMEasting", Plain, Print::None, false),
        (Table::Utm, "Northing") => ("UTMNorthing", Plain, Print::None, false),
        (Table::Utm, "Zone") => ("UTMZone", Plain, Print::None, true),
        (Table::Image, "0Type") => ("FullSizeImageType", Plain, Print::None, false),
        (Table::Image, "1Name") => ("FullSizeImageName", Plain, Print::None, false),
        (Table::Image, "BitDepth") => ("BitDepth", Plain, Print::None, true),
        (Table::Image, "ColorSpace") => ("ColorSpace", Plain, Print::None, false),
        (Table::Image, "Components") => ("ComponentsConfiguration", Plain, Print::None, false),
        (Table::Image, "Compression") => ("CompressionRatio", Plain, Print::None, true),
        (Table::Image, "OriginalImageSize" | "ImageSize" | "Resolution") => {
            (tag, Plain, Size, true)
        }
        (Table::Image, "data") => ("FullSizeImage", Image, Print::None, true),
        (Table::Preview, "0Type") => ("PreviewImageType", Plain, Print::None, false),
        (Table::Preview, "1Name") => ("PreviewImageName", Plain, Print::None, false),
        (Table::Preview, "ImageSize") => ("PreviewImageSize", Plain, Size, true),
        (Table::Preview, "data") => ("PreviewImage", Image, Print::None, true),
        (Table::Thumbnail, "0Type") => ("ThumbnailImageType", Plain, Print::None, false),
        (Table::Thumbnail, "1Name") => ("ThumbnailImageName", Plain, Print::None, false),
        (Table::Thumbnail, "ImageSize") => ("ThumbnailImageSize", Plain, Size, true),
        (Table::Thumbnail, "data") => ("ThumbnailImage", Image, Print::None, true),
        (Table::Audio, "0Type") => ("RelatedAudioFileType", Plain, Print::None, false),
        (Table::Audio, "1Name") => ("RelatedAudioFileName", Plain, Print::None, false),
        (Table::Audio, "SampleBits" | "Channels" | "SampleRate") => (tag, Plain, Print::None, true),
        (Table::Audio, "Compression") => ("AudioCompression", Plain, Print::None, false),
        (Table::Audio | Table::Video, "Duration") => ("Duration", Plain, Print::Duration, true),
        (Table::Audio, "data") => ("RelatedAudioFile", Binary, Print::None, true),
        (Table::Video, "0Type") => ("RelatedVideoFileType", Plain, Print::None, false),
        (Table::Video, "1Name") => ("RelatedVideoFileName", Plain, Print::None, false),
        (Table::Video, "Codec") => ("Codec", Plain, Print::None, false),
        (Table::Video, "data") => ("RelatedVideoFile", Binary, Print::None, true),
        (Table::Camera, "Brightness" | "ColorTemperature" | "ColorBalance" | "Contrast")
        | (Table::Camera, "DigitalZoom" | "ISO" | "ISOSetting" | "ImageNumber")
        | (Table::Camera, "MeasuredEV" | "Saturation" | "SensorSize" | "Sharpness") => {
            (tag, Plain, Print::None, true)
        }
        (Table::Camera, "ExposureComp") => ("ExposureCompensation", Plain, Print::None, true),
        (Table::Camera, "ExposureTime") => ("ExposureTime", Plain, Exposure, true),
        // the reference spreads its Off/On hash into the tag, not a print conversion
        (Table::Camera, "ImageStabilization") => (tag, Plain, Print::None, true),
        (Table::Camera, "ExposureMode" | "FirmwareVersion" | "FocusMode" | "ImageQuality")
        | (Table::Camera, "Make" | "Model" | "OwnerName" | "SerialNumber" | "ShootingMode") => {
            (tag, Plain, Print::None, false)
        }
        (Table::Camera, "Flash") => ("Flash", Sub(Table::Flash), Print::None, false),
        (Table::Camera, "Lens") => ("Lens", Sub(Table::Lens), Print::None, false),
        (Table::Camera, "Orientation") => ("Orientation", Sub(Table::Orient), Print::None, false),
        (Table::Orient, "Azimuth" | "Declination" | "Elevation" | "RightAscension")
        | (Table::Orient, "Rotation") => (tag, Plain, Print::None, true),
        (Table::Lens, "Extender") => ("Extender", Sub(Table::Extender), Print::None, false),
        (Table::Lens, "FNumber" | "FocalLength" | "FocusDistance" | "MaxAperture")
        | (Table::Lens, "MaxApertureAtMaxFocal" | "MaxFocalLength" | "MinAperture")
        | (Table::Lens, "MinFocalLength" | "OpticalZoom") => (tag, Plain, Print::None, true),
        (Table::Lens, "Make") => ("LensMake", Plain, Print::None, false),
        (Table::Lens, "Model") => ("LensModel", Plain, Print::None, false),
        (Table::Lens, "SerialNumber") => ("LensSerialNumber", Plain, Print::None, false),
        (Table::Extender, "Magnification") => ("ExtenderMagnification", Plain, Print::None, true),
        (Table::Extender, "Make") => ("ExtenderMake", Plain, Print::None, false),
        (Table::Extender, "Model") => ("ExtenderModel", Plain, Print::None, false),
        (Table::Extender, "SerialNumber") => ("ExtenderSerialNumber", Plain, Print::None, false),
        (Table::Flash, "ExposureComp") => ("FlashExposureComp", Plain, Print::None, true),
        (Table::Flash, "Fired") => ("FlashFired", Plain, Lookup(NO_YES), true),
        (Table::Flash, "GuideNumber") => ("FlashGuideNumber", Plain, Print::None, false),
        (Table::Flash, "Make") => ("FlashMake", Plain, Print::None, false),
        (Table::Flash, "Mode") => ("FlashMode", Plain, Print::None, false),
        (Table::Flash, "Model") => ("FlashModel", Plain, Print::None, false),
        (Table::Flash, "SerialNumber") => ("FlashSerialNumber", Plain, Print::None, false),
        (Table::Flash, "Type") => ("FlashType", Plain, Print::None, false),
        (Table::MakerNotes, "Canon") => ("Canon", Sub(Table::Canon), Print::None, false),
        (
            Table::MakerNotes,
            "Casio" | "FujiFilm" | "Kodak" | "KonicaMinolta" | "Nikon" | "Olympus" | "Panasonic"
            | "Pentax" | "Ricoh" | "Sigma" | "Sony",
        ) => (tag, Sub(Table::Unknown), Print::None, false),
        // Canon VRD is camera work, which is paused
        (Table::Canon, "VRD") => ("CanonVRD", Kind::Skipped, Print::None, false),
        _ => return None,
    };
    Some(Info {
        name: name.to_owned(),
        kind,
        print,
        numeric,
    })
}

/// The reference's MIE format names, by format code without its
/// compression bit.
fn format_name(code: u8) -> &'static str {
    match code & 0xfb {
        0x10 | 0x18 => "MIE",
        0x20 => "string",
        0x28 => "utf8",
        0x29 => "utf16",
        0x2a => "utf32",
        0x30 => "string_list",
        0x38 => "utf8_list",
        0x39 => "utf16_list",
        0x3a => "utf32_list",
        0x40 => "int8u",
        0x41 => "int16u",
        0x42 => "int32u",
        0x43 => "int64u",
        0x48 => "int8s",
        0x49 => "int16s",
        0x4a => "int32s",
        0x4b => "int64s",
        0x52 => "rational32u",
        0x53 => "rational64u",
        0x5a => "rational32s",
        0x5b => "rational64s",
        0x61 => "fixed16u",
        0x62 => "fixed32u",
        0x69 => "fixed16s",
        0x6a => "fixed32s",
        0x72 => "float",
        0x73 => "double",
        0x80 => "free",
        _ => "undef",
    }
}

/// The reference's `MakeTagName` cleanup for a tag added at run time.
fn clean_name(tag: &str) -> String {
    let mut name: String = tag
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .collect();
    if let Some(first) = name.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    if name.len() < 2 || name.starts_with(|c: char| c == '-' || c.is_ascii_digit()) {
        name.insert_str(0, "Tag");
    }
    name
}

/// Text as the reference leaves it: UTF-8 when it is, else ISO 8859-1.
fn text(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(_) => bytes.iter().map(|&byte| char::from(byte)).collect(),
    }
}

/// A value as the reference's `ReadMIEValue` returns it: empty when the
/// data holds no whole number, a list for the `_list` string formats.
fn read_value(data: &[u8], format: &str, big: bool) -> Value {
    let base = format.strip_suffix("_list").unwrap_or(format);
    if matches!(base, "string" | "utf8" | "utf16" | "utf32") {
        let mut value = match base {
            "utf16" | "utf32" => {
                let width = if base == "utf16" { 2 } else { 4 };
                data.chunks_exact(width)
                    .filter_map(|unit| {
                        let fold = |sum: u32, byte: &u8| sum << 8 | u32::from(*byte);
                        char::from_u32(if big {
                            unit.iter().fold(0, fold)
                        } else {
                            unit.iter().rev().fold(0, fold)
                        })
                    })
                    .collect()
            }
            _ => text(data),
        };
        if format.ends_with("_list") {
            return Value::List(
                value
                    .split('\0')
                    .map(|item| Value::Text(item.to_owned()))
                    .collect(),
            );
        }
        if let Some(nul) = value.find('\0') {
            value.truncate(nul);
        }
        return Value::Text(value);
    }
    let size = match format {
        "int8u" | "int8s" => 1,
        "int16u" | "int16s" | "fixed16u" | "fixed16s" => 2,
        "int32u" | "int32s" | "rational32u" | "rational32s" | "fixed32u" | "fixed32s" | "float" => {
            4
        }
        "int64u" | "int64s" | "rational64u" | "rational64s" | "double" => 8,
        // undef and free read as strings unless the table marks them binary
        _ => return Value::Text(text(data)),
    };
    let count = data.len() / size;
    if count == 0 {
        return Value::Text(String::new());
    }
    let uint = |bytes: &[u8]| -> u64 {
        let fold = |sum: u64, byte: &u8| sum << 8 | u64::from(*byte);
        if big {
            bytes.iter().fold(0, fold)
        } else {
            bytes.iter().rev().fold(0, fold)
        }
    };
    let sint = |bytes: &[u8]| -> i64 {
        let bits = 64 - 8 * bytes.len() as u32;
        ((uint(bytes) << bits) as i64) >> bits
    };
    let ratio = |numerator: f64, denominator: f64| {
        if denominator == 0.0 {
            Value::Text(if numerator == 0.0 { "undef" } else { "inf" }.into())
        } else {
            float(&crate::number::general(numerator / denominator, 10))
        }
    };
    let values: Vec<Value> = data
        .chunks_exact(size)
        .take(count)
        .map(|item| match format {
            "int8u" | "int16u" | "int32u" | "int64u" => Value::Unsigned(uint(item)),
            "int8s" | "int16s" | "int32s" | "int64s" => Value::Signed(sint(item)),
            "rational32u" | "rational64u" => {
                let half = size / 2;
                ratio(uint(&item[..half]) as f64, uint(&item[half..]) as f64)
            }
            "rational32s" | "rational64s" => {
                let half = size / 2;
                ratio(sint(&item[..half]) as f64, sint(&item[half..]) as f64)
            }
            "fixed16u" => {
                Value::Float(((uint(item) as f64 / 256.0) * 1000.0 + 0.5).trunc() / 1000.0)
            }
            "fixed16s" => {
                let value = sint(item) as f64 / 256.0;
                Value::Float(
                    (value * 1000.0 + if value < 0.0 { -0.5 } else { 0.5 }).trunc() / 1000.0,
                )
            }
            "fixed32u" => Value::Float(((uint(item) as f64 / 65536.0) * 1e5 + 0.5).trunc() / 1e5),
            "fixed32s" => {
                let value = sint(item) as f64 / 65536.0;
                Value::Float((value * 1e5 + if value > 0.0 { 0.5 } else { -0.5 }).trunc() / 1e5)
            }
            "float" => Value::Float(f64::from(f32::from_bits(uint(item) as u32))),
            _ => Value::Float(f64::from_bits(uint(item))),
        })
        .collect();
    if values.len() == 1 {
        values.into_iter().next().expect("one value")
    } else {
        // the reference joins several numbers with spaces
        Value::Text(
            values
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(" "),
        )
    }
}

fn float(text: &str) -> Value {
    text.parse()
        .map_or_else(|_| Value::Text(text.into()), Value::Float)
}

/// The reference's `ToDegrees($val, 1)`: the first three numbers as degrees,
/// minutes and seconds, negative for a trailing S or W.
pub(crate) fn to_degrees(value: &str) -> Option<f64> {
    if value
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|word| word == "inf" || word == "undef")
    {
        return None;
    }
    static NUMBER: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"[+-]?(?:\d+\.?\d*|\.\d+)(?:[Ee][+-]\d+)?").expect("number pattern")
    });
    let mut numbers = NUMBER
        .find_iter(value)
        .filter_map(|m| m.as_str().parse::<f64>().ok());
    let degrees = numbers.next()?;
    let minutes = numbers.next().unwrap_or(0.0);
    let seconds = numbers.next().unwrap_or(0.0);
    let mut result = degrees + (minutes + seconds / 60.0) / 60.0;
    let tail = value.trim_end();
    let upper = tail.to_ascii_uppercase();
    let southwest = ["S", "SOUTH", "W", "WEST"].iter().any(|suffix| {
        upper.ends_with(suffix)
            && upper[..upper.len() - suffix.len()]
                .chars()
                .next_back()
                .is_some_and(|c| !c.is_ascii_uppercase())
    });
    if southwest {
        result = -result;
    }
    Some(result)
}

fn print_value(value: &Value, print: Print) -> Option<String> {
    let shown = value.to_string();
    match print {
        Print::None => None,
        Print::Size => Some(shown.replace(' ', "x")),
        Print::Limit => (shown.len() > 60).then(|| {
            let mut cut = 55;
            while !shown.is_char_boundary(cut) {
                cut -= 1;
            }
            format!("{}[...]", &shown[..cut])
        }),
        Print::Duration => {
            let time = value.as_f64().or_else(|| shown.parse().ok())?;
            Some(duration(time))
        }
        Print::Exposure => {
            let secs = value.as_f64().or_else(|| shown.parse().ok())?;
            Some(crate::xmp::print_exposure_time(secs))
        }
        Print::Latitude | Print::Longitude => {
            let degrees = value.as_f64()?;
            let (positive, negative) = if print == Print::Latitude {
                ('N', 'S')
            } else {
                ('E', 'W')
            };
            let letter = if degrees < 0.0 { negative } else { positive };
            Some(format!("{} {letter}", crate::exif::dms(degrees)))
        }
        Print::Lookup(table) => {
            let number = match value {
                Value::Unsigned(number) => i64::try_from(*number).ok(),
                Value::Signed(number) => Some(*number),
                _ => None,
            };
            Some(
                number
                    .and_then(|number| table.iter().find(|(key, _)| *key == number))
                    .map_or_else(
                        || format!("Unknown ({shown})"),
                        |(_, label)| (*label).to_owned(),
                    ),
            )
        }
    }
}

/// The reference's `ConvertDuration`.
fn duration(time: f64) -> String {
    if time == 0.0 {
        return "0 s".into();
    }
    let (sign, mut time) = if time > 0.0 { ("", time) } else { ("-", -time) };
    if time < 30.0 {
        return format!("{sign}{time:.2} s");
    }
    time += 0.5;
    let mut hours = (time / 3600.0).trunc();
    time -= hours * 3600.0;
    let minutes = (time / 60.0).trunc();
    time -= minutes * 60.0;
    let mut sign = sign.to_owned();
    if hours > 24.0 {
        let days = (hours / 24.0).trunc();
        hours -= days * 24.0;
        sign = format!("{sign}{days} days ");
    }
    format!("{sign}{hours}:{minutes:02}:{:02}", time.trunc())
}

/// The tags of each table that hold values, for writing by name.
const TAGS: &[(Table, &[&str])] = &[
    (
        Table::Main,
        &[
            "0Type",
            "0Vers",
            "1Directory",
            "1Name",
            "2MIME",
            "data",
            "rsrc",
            "zmd5",
            "zmie",
        ],
    ),
    (
        Table::Doc,
        &[
            "Author",
            "Comment",
            "Contributors",
            "Copyright",
            "CreateDate",
            "EMail",
            "Keywords",
            "ModifyDate",
            "OriginalDate",
            "Phone",
            "References",
            "Software",
            "Title",
            "URL",
        ],
    ),
    (
        Table::Geo,
        &["Address", "City", "Country", "PostalCode", "State"],
    ),
    (
        Table::Gps,
        &[
            "Altitude",
            "Bearing",
            "DateTime",
            "Datum",
            "Differential",
            "Distance",
            "Heading",
            "Latitude",
            "Longitude",
            "MeasureMode",
            "Satellites",
            "Speed",
        ],
    ),
    (Table::Utm, &["Datum", "Easting", "Northing", "Zone"]),
    (
        Table::Image,
        &[
            "0Type",
            "1Name",
            "BitDepth",
            "ColorSpace",
            "Components",
            "Compression",
            "ImageSize",
            "OriginalImageSize",
            "Resolution",
            "data",
        ],
    ),
    (Table::Preview, &["0Type", "1Name", "ImageSize", "data"]),
    (Table::Thumbnail, &["0Type", "1Name", "ImageSize", "data"]),
    (
        Table::Audio,
        &[
            "0Type",
            "1Name",
            "Channels",
            "Compression",
            "Duration",
            "SampleBits",
            "SampleRate",
            "data",
        ],
    ),
    (
        Table::Video,
        &["0Type", "1Name", "Codec", "Duration", "data"],
    ),
    (
        Table::Camera,
        &[
            "Brightness",
            "ColorBalance",
            "ColorTemperature",
            "Contrast",
            "DigitalZoom",
            "ExposureComp",
            "ExposureMode",
            "ExposureTime",
            "FirmwareVersion",
            "FocusMode",
            "ISO",
            "ISOSetting",
            "ImageNumber",
            "ImageQuality",
            "ImageStabilization",
            "Make",
            "MeasuredEV",
            "Model",
            "OwnerName",
            "Saturation",
            "SensorSize",
            "SerialNumber",
            "Sharpness",
            "ShootingMode",
        ],
    ),
    (
        Table::Orient,
        &[
            "Azimuth",
            "Declination",
            "Elevation",
            "RightAscension",
            "Rotation",
        ],
    ),
    (
        Table::Lens,
        &[
            "FNumber",
            "FocalLength",
            "FocusDistance",
            "Make",
            "MaxAperture",
            "MaxApertureAtMaxFocal",
            "MaxFocalLength",
            "MinAperture",
            "MinFocalLength",
            "Model",
            "OpticalZoom",
            "SerialNumber",
        ],
    ),
    (
        Table::Extender,
        &["Magnification", "Make", "Model", "SerialNumber"],
    ),
    (
        Table::Flash,
        &[
            "ExposureComp",
            "Fired",
            "GuideNumber",
            "Make",
            "Mode",
            "Model",
            "SerialNumber",
            "Type",
        ],
    ),
];

/// How the reference writes a tag: its `Writable` format, `Count` (`-1`
/// for any number of values), `Units`, and whether it is a list or a
/// date that shifts as time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Writable {
    pub format: &'static str,
    pub count: i32,
    pub units: &'static [&'static str],
    pub list: bool,
    pub time: bool,
    /// GPS coordinates, written through `ToDMS($val, 3)`.
    pub degrees: bool,
}

const DEGREES: &[&str] = &["deg", "deg{mag}"];

fn writable(table: Table, tag: &str) -> Writable {
    use Table::{Audio, Camera, Extender, Flash, Gps, Image, Lens, Main, Orient, Utm, Video};
    let mut info = Writable {
        format: "string",
        count: 1,
        units: &[],
        list: false,
        time: false,
        degrees: false,
    };
    info.format = match (table, tag) {
        (_, "data") | (Main, "rsrc" | "zmie") => "undef",
        (Gps, "Differential" | "MeasureMode") | (Audio, "Channels") => "int8u",
        (Camera, "ImageStabilization") | (Flash, "Fired") => "int8u",
        (Utm, "Zone") | (Camera, "Brightness" | "Contrast" | "Saturation" | "Sharpness") => "int8s",
        (Image, "BitDepth" | "ImageSize" | "OriginalImageSize") | (_, "ImageSize") => "int16u",
        (Audio, "SampleBits") | (Camera, "ISO" | "ISOSetting") => "int16u",
        (Audio, "SampleRate") | (Camera, "ColorTemperature" | "ImageNumber") => "int32u",
        (Image, "Compression") => "rational32u",
        (Gps, "Altitude" | "Bearing" | "Distance" | "Heading" | "Latitude" | "Longitude")
        | (Gps, "Speed")
        | (Camera, "ExposureComp" | "MeasuredEV")
        | (Orient, _)
        | (Extender, "Magnification")
        | (Flash, "ExposureComp") => "rational64s",
        (Image, "Resolution") | (Audio | Video, "Duration") => "rational64u",
        (Camera, "ColorBalance" | "DigitalZoom" | "ExposureTime" | "SensorSize") => "rational64u",
        (Lens, "Make" | "Model" | "SerialNumber") => "string",
        (Lens, _) => "rational64u",
        _ => "string",
    };
    info.count = match (table, tag) {
        (Gps, "Latitude" | "Longitude") | (_, "ImageSize" | "OriginalImageSize") => -1,
        (Image, "Resolution") => -1,
        (Camera, "ColorBalance") => 3,
        (Camera, "SensorSize") => 2,
        _ => 1,
    };
    info.units = match (table, tag) {
        (Gps, "Altitude") | (Lens, "FocusDistance") => &["m", "ft"],
        (Gps, "Bearing" | "Heading") | (Orient, "Azimuth") => DEGREES,
        (Gps, "Distance") => &["km", "mi", "nmi"],
        (Gps, "Speed") => &["km/h", "mi/h", "m/s", "kn"],
        (Image, "Resolution") => &["/in", "/cm", "/deg", "/arcmin", "/arcsec", ""],
        _ => &[],
    };
    info.list = matches!(
        (table, tag),
        (Table::Doc, "Contributors" | "Keywords" | "References")
    );
    info.time = matches!(
        (table, tag),
        (Table::Doc, "CreateDate" | "ModifyDate" | "OriginalDate") | (Gps, "DateTime")
    );
    info.degrees = matches!((table, tag), (Gps, "Latitude" | "Longitude"));
    info
}

/// A tag an edit names: its table, its tag id with any language suffix,
/// and how it is written.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Target {
    pub table: Table,
    pub id: String,
    pub info: Writable,
}

/// The tags `name` writes, in every table that has one by that name
/// (`Duration` is in two). `Err` when the name takes a language its tag
/// cannot hold.
pub(crate) fn targets(name: &str) -> Result<Vec<Target>, ()> {
    static LANGUAGE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"^(\w+)-([a-z]{2})[-_]([A-Z]{2})$").expect("language pattern")
    });
    let (base, language) = match LANGUAGE.captures(name) {
        Some(parts) => (
            parts.get(1).expect("group").as_str(),
            Some(format!("{}_{}", &parts[2], &parts[3])),
        ),
        None => (name, None),
    };
    let mut found = Vec::new();
    for (table, ids) in TAGS {
        for id in *ids {
            let Some(entry) = lookup(*table, id) else {
                continue;
            };
            if !entry.name.eq_ignore_ascii_case(base) {
                continue;
            }
            let info = writable(*table, id);
            let id = match &language {
                // the reference sets a locale on string tags only
                Some(_) if info.format != "string" => return Err(()),
                Some(language) => format!("{id}-{language}"),
                None => (*id).to_owned(),
            };
            found.push(Target {
                table: *table,
                id,
                info,
            });
        }
    }
    Ok(found)
}

/// The group holding `table` and the tag of its element there.
pub(crate) fn parent(table: Table) -> Option<(Table, &'static str)> {
    Some(match table {
        Table::Main | Table::Unknown => return None,
        Table::Meta => (Table::Main, "Meta"),
        Table::Doc => (Table::Meta, "Document"),
        Table::Geo => (Table::Meta, "Geo"),
        Table::Image => (Table::Meta, "Image"),
        Table::Preview => (Table::Meta, "Preview"),
        Table::Thumbnail => (Table::Meta, "Thumbnail"),
        Table::Audio => (Table::Meta, "Audio"),
        Table::Video => (Table::Meta, "Video"),
        Table::Camera => (Table::Meta, "Camera"),
        Table::MakerNotes => (Table::Meta, "MakerNotes"),
        Table::Gps => (Table::Geo, "GPS"),
        Table::Utm => (Table::Geo, "UTM"),
        Table::Orient => (Table::Camera, "Orientation"),
        Table::Lens => (Table::Camera, "Lens"),
        Table::Flash => (Table::Camera, "Flash"),
        Table::Extender => (Table::Lens, "Extender"),
        Table::Canon => (Table::MakerNotes, "Canon"),
    })
}

/// The table of an MIE group element `tag` in `table`, and whether the
/// reference gives it a directory name. Groups its tables do not list end
/// with the extended terminator of a top group.
pub(crate) fn child(table: Table, tag: &[u8]) -> (Table, bool) {
    let found = std::str::from_utf8(tag)
        .ok()
        .and_then(|tag| lookup(table, tag));
    match found.map(|info| info.kind) {
        Some(Kind::Group(table)) => (table, true),
        // a known tag stored as a group reads with the unknown table
        _ => (Table::Unknown, false),
    }
}

/// The reference's MIE format code for a format name.
pub(crate) fn format_code(name: &str) -> Option<u8> {
    (0..=0xffu8)
        .filter(|code| code & 0x04 == 0)
        .find(|code| format_name(*code) == name && (name != "undef" || *code == 0))
}

/// A value as the reference's `ReadMIEValue` reads it, for comparing with
/// values to delete: lists come apart at NUL.
pub(crate) fn raw_value(data: &[u8], format: u8, big: bool) -> Vec<String> {
    match read_value(data, format_name(format), big) {
        Value::List(items) => items.iter().map(ToString::to_string).collect(),
        value => vec![value.to_string()],
    }
}

/// Reads an IPTC block into the output; trailers number their IPTC groups.
pub(crate) type IptcReader<'a> = dyn FnMut(&[u8], &mut Metadata, &mut Vec<String>) + 'a;

/// The reader for one MIE trailer or file.
pub(crate) struct Reader<'a> {
    pub output: &'a mut Metadata,
    pub options: &'a ReadOptions,
    pub budget: &'a mut u64,
    /// Reads an IPTC block; trailers number their IPTC groups.
    pub iptc: &'a mut IptcReader<'a>,
    /// Each warning with the MIE group the reference files it under; the
    /// blocks MIE holds warn under their own groups.
    pub warnings: Vec<(String, Option<String>)>,
    counts: HashMap<String, usize>,
    /// The main group of the document being read.
    main: String,
}

impl<'a> Reader<'a> {
    pub fn new(
        output: &'a mut Metadata,
        options: &'a ReadOptions,
        budget: &'a mut u64,
        iptc: &'a mut IptcReader<'a>,
    ) -> Self {
        Self {
            output,
            options,
            budget,
            iptc,
            warnings: Vec::new(),
            counts: HashMap::new(),
            main: String::new(),
        }
    }

    /// Reads the documents of a trailer, which ends after the last one.
    /// Like the reference, damage between documents ends the trailer
    /// without a warning.
    pub fn trailer(&mut self, data: &[u8]) {
        let mut at = 0;
        while let Some(header) = data.get(at..at + 8) {
            if header[0] != b'~'
                || !matches!(header[1], 0x10 | 0x18)
                || header[2] != 4
                || &header[4..] != b"0MIE"
            {
                return;
            }
            at += 8;
            if header[3] > 252 {
                at += 1 << (256 - usize::from(header[3]));
            }
            if let Some(message) = self.group(data, &mut at, header[1] == 0x10, Table::Main, true) {
                // the main group is the current one once a group returns
                self.warnings.push((message, Some(self.main.clone())));
                return;
            }
        }
    }

    /// Reads the documents of a standalone file, which warns where the
    /// reference's `ProcessMIE` does when the file-level data goes wrong.
    pub fn file(&mut self, data: &[u8]) {
        let mut at = 0;
        let message = loop {
            let Some(header) = data.get(at..at + 8) else {
                if at == data.len() {
                    return;
                }
                break "Truncated MIE element header".to_owned();
            };
            if header[0] != b'~'
                || !matches!(header[1], 0x10 | 0x18)
                || header[2] != 4
                || &header[4..] != b"0MIE"
            {
                break if header[0] == b'~' {
                    "Non-standard file-level MIE element".to_owned()
                } else {
                    "Invalid MIE file-level data".to_owned()
                };
            }
            at += 8;
            if header[3] > 252 {
                at += 1 << (256 - usize::from(header[3]));
            }
            if let Some(message) = self.group(data, &mut at, header[1] == 0x10, Table::Main, true) {
                self.warnings.push((message, Some(self.main.clone())));
                return;
            }
        };
        self.warnings.push((message, None));
    }

    /// The family 1 group of the next group read from `table`.
    fn group_name(&mut self, table: Table) -> String {
        let n = self.counts.get("MIE-Main").copied().unwrap_or(0);
        let mut name = table.group().to_owned();
        if table == Table::Main {
            self.counts.insert(name.clone(), n + 1);
            if n + 1 > 1 {
                name = name.replacen("MIE-", &format!("MIE{}-", n + 1), 1);
            }
        } else {
            if n > 1 {
                name = name.replacen("MIE-", &format!("MIE{n}-"), 1);
            }
            let count = self.counts.entry(name.clone()).or_default();
            *count += 1;
            if *count > 1 {
                name = format!("{name}{count}");
            }
        }
        name
    }

    /// Reads the elements of a group from `at` up to its terminator, and
    /// returns the reference's message when it stops early.
    fn group(
        &mut self,
        data: &[u8],
        at: &mut usize,
        big: bool,
        table: Table,
        top: bool,
    ) -> Option<String> {
        let location = self.group_name(table);
        if table == Table::Main {
            self.main.clone_from(&location);
        }
        let warn = |reader: &mut Self, message: String| {
            reader.warnings.push((message, Some(location.clone())));
        };
        let mut last_tag = String::new();
        let mut mime = None;
        let mut ok = false;
        let mut message = None;
        while let Some(header) = data.get(*at..*at + 4) {
            *at += 4;
            if header[0] != b'~' {
                message = Some("Invalid sync byte".to_owned());
                break;
            }
            let (format, tag_len) = (header[1], usize::from(header[2]));
            let mut length = u64::from(header[3]);
            let mut tag = String::new();
            let mut units = None;
            if tag_len > 0 {
                let Some(raw) = data.get(*at..*at + tag_len) else {
                    break;
                };
                *at += tag_len;
                tag = text(raw);
                if tag < last_tag {
                    warn(self, format!("MIE tag '{tag}' out of sequence"));
                }
                last_tag.clone_from(&tag);
                if tag.ends_with(')')
                    && let Some(open) = tag.find('(')
                {
                    units = Some(tag[open + 1..tag.len() - 1].to_owned());
                    tag.truncate(open);
                }
            }
            if length > 252 {
                let count = 1 << (256 - length);
                let Some(bytes) = data.get(*at..*at + count) else {
                    break;
                };
                *at += count;
                let fold = |sum: u64, byte: &u8| sum << 8 | u64::from(*byte);
                length = if big {
                    bytes.iter().fold(0, fold)
                } else {
                    bytes.iter().rev().fold(0, fold)
                };
                if length > 0x7fff_ffff {
                    message = Some(format!(
                        "Can't read {tag} (DataLength > 2GB not yet supported)"
                    ));
                    break;
                }
            }
            let length = length as usize;
            if tag_len == 0 {
                *at += length;
                ok = true;
                break;
            }
            // the reference's GetTagInfo, then a locale, then a run-time tag
            let mut info = None;
            if format != 0x80 {
                info = lookup(table, &tag);
                if info.is_none() {
                    if !tag.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                        if let Some((base, code)) = language(&tag) {
                            info = lookup(table, base)
                                .filter(|base| !base.numeric)
                                .map(|base| Info {
                                    name: format!("{}-{code}", base.name),
                                    ..base
                                })
                                .or_else(|| Some(unknown(&tag)));
                        } else {
                            warn(self, "Invalid MIE tag name".into());
                        }
                    } else {
                        info = Some(unknown(&tag));
                    }
                }
            }
            let name = format_name(format);
            let compressed = format & 0x04 != 0;
            let mut value: Option<std::borrow::Cow<'_, [u8]>> = None;
            if info.is_some() || (name == "MIE" && compressed) {
                let Some(bytes) = data.get(*at..*at + length) else {
                    break;
                };
                *at += length;
                if compressed {
                    match decompress(bytes, self.budget) {
                        Ok(inflated) => value = Some(inflated.into()),
                        Err(_) => {
                            warn(self, format!("Error inflating {tag}"));
                            continue;
                        }
                    }
                } else {
                    value = Some(bytes.into());
                }
            }
            if name == "MIE" {
                let sub = match info.as_ref().map(|info| info.kind) {
                    Some(Kind::Group(sub)) => sub,
                    _ => Table::Unknown,
                };
                let sub_big = format & 0x08 == 0;
                let found = if length > 0 || compressed {
                    let bytes = value.unwrap_or_default();
                    self.group(&bytes, &mut 0, sub_big, sub, false)
                } else {
                    self.group(data, at, sub_big, sub, false)
                };
                if found.is_some() {
                    message = found;
                    break;
                }
                continue;
            }
            let (Some(info), Some(bytes)) = (info, value) else {
                // free space and invalid names are skipped
                *at += length;
                if *at > data.len() {
                    break;
                }
                continue;
            };
            let mut found = read_value(&bytes, name, big);
            if tag == "0Type" || tag == "2MIME" {
                mime = Some(found.to_string());
            }
            match info.kind {
                Kind::Exif => {
                    if let Err(error) = exif::extract(&bytes, 0, self.output, self.options) {
                        self.warnings.push((error.to_string(), None));
                    }
                    continue;
                }
                Kind::Xmp => {
                    let found = xmp::extract(&bytes, self.output);
                    self.warnings
                        .extend(found.into_iter().map(|message| (message, None)));
                    continue;
                }
                Kind::Icc => {
                    let found = icc::extract(&bytes, self.output, self.options.unknown_tags);
                    self.warnings
                        .extend(found.into_iter().map(|message| (message, None)));
                    continue;
                }
                Kind::Iptc => {
                    let mut found = Vec::new();
                    (self.iptc)(&bytes, self.output, &mut found);
                    self.warnings
                        .extend(found.into_iter().map(|message| (message, None)));
                    continue;
                }
                Kind::Skipped => continue,
                Kind::Binary => found = Value::Bytes(bytes.to_vec()),
                Kind::Image => {
                    let mut image = bytes.to_vec();
                    if image.get(1..4) == Some(b"\xd8\xff\xdb") {
                        image[0] = 0xff;
                    }
                    found = Value::Bytes(image);
                }
                Kind::Plain | Kind::Group(_) => {}
            }
            if let Some(units) = units {
                found = Value::Text(format!("{found}({units})"));
            }
            let list = matches!(found, Value::List(_));
            self.found(&location, info, found, list);
        }
        if top && let Some(mime) = mime {
            self.modify_mime(&mime);
        }
        if !ok && message.is_none() {
            message = Some("Unexpected end of file".into());
        }
        message
    }

    fn found(&mut self, location: &str, info: Info, value: Value, list: bool) {
        let value = match info.print {
            Print::Latitude | Print::Longitude => match value {
                Value::Text(ref text) => {
                    to_degrees(text).map_or(Value::Text(String::new()), Value::Float)
                }
                other => other,
            },
            _ => value,
        };
        let display = if list {
            None
        } else {
            print_value(&value, info.print)
        };
        let mut tag = Tag::new(Group::Mie, info.name, value);
        tag.location = Some(location.into());
        tag.list = list;
        tag.display = display;
        self.output.tags.push(tag);
    }

    /// The reference's `ModifyMimeType` for the type a main group names.
    fn modify_mime(&mut self, mime: &str) {
        let mime = if mime.contains('/') {
            mime.to_owned()
        } else if let Some(known) = super::mime_types::mime_type(mime) {
            known.to_owned()
        } else {
            return;
        };
        let Some(tag) = self
            .output
            .tags
            .iter_mut()
            .find(|tag| tag.group() == Group::File && tag.name() == "MIMEType")
        else {
            return;
        };
        let old = tag.value().to_string();
        let kind = old.split('/').nth(1).unwrap_or_default().to_owned();
        let mut parts = mime.split('/');
        let (major, minor) = (
            parts.next().unwrap_or_default(),
            parts.next().unwrap_or_default(),
        );
        let minor = minor.strip_prefix("x-").unwrap_or(minor);
        *tag = Tag::new(
            Group::File,
            "MIMEType",
            format!("{major}/{kind}-{minor}").into(),
        );
    }
}

/// A tag name with a locale, such as `Comment-de_DE`: its base and code.
fn language(tag: &str) -> Option<(&str, &str)> {
    let (base, code) = tag.rsplit_once('-')?;
    let bytes = code.as_bytes();
    let valid = !base.is_empty()
        && base.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && bytes.len() == 5
        && bytes[..2].iter().all(u8::is_ascii_lowercase)
        && bytes[2] == b'_'
        && bytes[3..].iter().all(u8::is_ascii_uppercase);
    valid.then_some((base, code))
}

/// A tag the table does not define, which the reference still extracts.
fn unknown(tag: &str) -> Info {
    Info {
        name: clean_name(tag),
        kind: Kind::Plain,
        print: Print::Limit,
        numeric: false,
    }
}

/// A standalone MIE file starts with its first document's `0MIE` group.
pub(crate) fn detect(head: &[u8]) -> bool {
    head.len() >= 8
        && head[0] == b'~'
        && matches!(head[1], 0x10 | 0x18)
        && head[2] == 4
        && &head[4..8] == b"0MIE"
}

/// Reads a standalone MIE file: every document, like a trailer, under the
/// reference's MIE file type.
pub(crate) fn read(
    input: &mut (impl std::io::Read + std::io::Seek),
    options: &ReadOptions,
) -> Result<Metadata, crate::Error> {
    let mut budget = options.max_metadata_bytes;
    let len = input.seek(std::io::SeekFrom::End(0))?;
    let data = super::blocks::bytes(input, 0..len, &mut budget)?;
    let mut output = super::blocks::file("MIE", "MIE", "application/x-mie");
    let (mut count, mut seen) = (0, false);
    let unknown_tags = options.unknown_tags;
    // the file's first IPTC block is its main one, with the digest
    let mut iptc = |data: &[u8], output: &mut Metadata, found: &mut Vec<String>| {
        if seen {
            found.extend(crate::iptc::extract_numbered(
                data,
                output,
                &mut count,
                unknown_tags,
            ));
        } else {
            seen = true;
            let digest = crate::photoshop::hex(&crate::photoshop::md5(data));
            output
                .tags
                .push(Tag::new(Group::File, "CurrentIPTCDigest", digest.into()));
            found.extend(crate::iptc::extract(data, output, unknown_tags));
        }
    };
    let mut reader = Reader::new(&mut output, options, &mut budget, &mut iptc);
    reader.file(&data);
    let warnings = std::mem::take(&mut reader.warnings);
    for (message, location) in warnings {
        output.diagnostics.push(crate::Diagnostic {
            offset: 0,
            message,
            location,
        });
    }
    crate::exif::composites(&mut output);
    Ok(output)
}

/// Rewrites a standalone MIE file, or creates one when there is no input,
/// as the reference's `ProcessMIE` does: every document is rewritten, and
/// the EXIF, IPTC, ICC and XMP edits go into its `Meta` group.
pub(crate) fn rewrite(
    input: Option<&mut (impl std::io::Read + std::io::Seek)>,
    output: &mut impl std::io::Write,
    edits: &[crate::Edit],
    options: &crate::WriteOptions,
) -> Result<crate::WriteReport, crate::Error> {
    use super::jpeg::mie as writer;
    use crate::{Edit, EditOutcome, iptc};

    if edits.iter().any(|edit| {
        edit.is_clear_all()
            || matches!(edit, Edit::Remove(selector)
                if selector.group == Some(Group::Mie) && selector.name.eq_ignore_ascii_case("All"))
    }) {
        return Err(crate::Error::UnsafeRewrite(
            "Can't delete all meta information from MIE file",
        ));
    }
    let data = match input {
        Some(input) => {
            let mut budget = crate::ReadOptions::default().max_metadata_bytes;
            let len = input.seek(std::io::SeekFrom::End(0))?;
            Some(super::blocks::bytes(input, 0..len, &mut budget)?)
        }
        None => None,
    };
    let takes_mie: Vec<usize> = (0..edits.len())
        .filter(|&index| writer::takes(&edits[index]))
        .collect();
    let secondary = |edit: &Edit| {
        edit.selector().is_some_and(|selector| {
            selector.group.is_none()
                && (exif::writes(selector)
                    || iptc::writes(selector)
                    || icc::writes(selector)
                    || xmp::writes(selector))
        })
    };
    let mie_edits: Vec<&Edit> = takes_mie.iter().map(|&index| &edits[index]).collect();
    let mie_secondary: Vec<bool> = mie_edits.iter().map(|edit| secondary(edit)).collect();
    let plan = writer::plan(&mie_edits, &mie_secondary)?;
    let iptc_indices: Vec<usize> = (0..edits.len())
        .filter(|&index| {
            edits[index]
                .selector()
                .is_some_and(|selector| iptc::writes(selector) && !exif::writes(selector))
        })
        .collect();
    let iptc_edits: Vec<&Edit> = iptc_indices.iter().map(|&index| &edits[index]).collect();
    let exif_indices: Vec<usize> = (0..edits.len())
        .filter(|&index| edits[index].selector().is_some_and(exif::writes))
        .collect();
    let exif_edits: Vec<Edit> = exif_indices
        .iter()
        .map(|&index| edits[index].clone())
        .collect();
    let xmp_indices: Vec<usize> = (0..edits.len())
        .filter(|&index| {
            edits[index].selector().is_some_and(|selector| {
                xmp::writes(selector) && !exif::writes(selector) && !iptc::writes(selector)
            })
        })
        .collect();
    let xmp_edits: Vec<&Edit> = xmp_indices.iter().map(|&index| &edits[index]).collect();
    let xmp_edit_only = vec![false; xmp_edits.len()];
    let toolkit = xmp::toolkit(options);
    let icc_indices: Vec<usize> = (0..edits.len())
        .filter(|&index| edits[index].selector().is_some_and(icc::writes))
        .collect();
    let icc_pairs: Vec<_> = icc_indices
        .iter()
        .filter_map(|&index| match &edits[index] {
            Edit::Set(selector, value) => Some((selector, Some(value))),
            Edit::Remove(selector) => Some((selector, None)),
            _ => None,
        })
        .collect();
    let (icc, _) = icc::apply(false, icc_pairs)?;
    let meta = writer::MetaEdits {
        icc,
        exif: &exif_edits,
        options,
        density: None,
        xmp: &xmp_edits,
        xmp_edit_only: &xmp_edit_only,
        toolkit: &toolkit,
    };
    let mut report = crate::WriteReport {
        outcomes: vec![EditOutcome::Absent; edits.len()],
        warnings: Vec::new(),
    };
    let mut iptc_applied = vec![false; iptc_edits.len()];
    let offset = options.iptc_time_offset_minutes;
    let rewritten = match &data {
        Some(data) => writer::edit(
            data,
            &iptc_edits,
            Some(&meta),
            &plan,
            &mut iptc_applied,
            offset,
            &mut report.warnings,
        )?,
        None => writer::create(
            &iptc_edits,
            Some(&meta),
            &plan,
            &mut iptc_applied,
            offset,
            &mut report.warnings,
        )?,
    };
    for (index, applied) in iptc_indices
        .iter()
        .zip(iptc_applied)
        .chain(takes_mie.iter().zip(plan.applied()))
    {
        if applied {
            report.outcomes[*index] = EditOutcome::Applied;
        }
    }
    // shortcut: the writer does not report which EXIF, ICC or XMP edit landed
    // in `Meta`, so they count as applied when the file changed; track them
    // per edit if a caller needs the finer outcome.
    let changed = data
        .as_deref()
        .map_or(!rewritten.is_empty(), |data| data != rewritten);
    if changed {
        for &index in exif_indices.iter().chain(&xmp_indices).chain(&icc_indices) {
            report.outcomes[index] = EditOutcome::Applied;
        }
    }
    if !changed || !report.changed() {
        if let Some(data) = &data {
            output.write_all(data)?;
        }
        return Ok(report);
    }
    output.write_all(&rewritten)?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_like_the_reference() {
        assert_eq!(duration(12.345), "12.35 s");
        assert_eq!(duration(3725.0), "1:02:05");
        assert_eq!(duration(-90000.0 * 1.2), "-1 days 6:00:00");
        assert_eq!(to_degrees("-40 -30"), Some(-40.5));
        assert_eq!(to_degrees("40 30 0.00 S"), Some(-40.5));
        assert_eq!(language("Comment-en_US"), Some(("Comment", "en_US")));
        assert_eq!(language("Comment-en-US"), None);
        assert_eq!(clean_name("1x"), "Tag1x");
    }
}
