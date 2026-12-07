//! Test adapter for exchanging native JPEG observations with the reference harness.

use std::error::Error;
use std::fs::{self, File};
use std::io::{self, Write};

use prasasti_gambar::{
    Edit, EditPlan, Group, Metadata, Rational, TagSelector, Value, WriteOptions, read_path, rewrite,
};
use serde_json::{Value as Json, json};

fn text<'a>(value: &'a Json, key: &str) -> Result<&'a str, Box<dyn Error>> {
    value[key]
        .as_str()
        .ok_or_else(|| format!("expected a string for {key}").into())
}

fn selector(value: &Json) -> Result<TagSelector, Box<dyn Error>> {
    let name = text(value, "name")?;
    let group = match value["group"].as_str() {
        None => return Ok(TagSelector::named(name)),
        Some("File") => Group::File,
        Some("System") => Group::System,
        Some("DICOM") => Group::Dicom,
        Some("ITC") => Group::Itc,
        Some("Lytro") => Group::Lytro,
        Some("FLIR") => Group::Flir,
        Some("XML") => Group::Xml,
        Some("IFD0") => Group::Ifd0,
        Some("IFD1") => Group::Ifd1,
        Some("SubIFD") => Group::SubIfd,
        Some("ExifIFD") => Group::ExifIfd,
        Some("GPS") => Group::Gps,
        Some("JFXX") => Group::Jfxx,
        Some("JFIF") => Group::Jfif,
        Some("MakerNotes") => Group::MakerNotes,
        Some("SigmaRaw") => Group::SigmaRaw,
        Some("IPTC") => Group::Iptc,
        Some("Photoshop") => Group::Photoshop,
        Some("PNG") => Group::Png,
        Some("Jpeg2000") => Group::Jpeg2000,
        Some("QuickTime") => Group::QuickTime,
        Some("Mini") => Group::Mini,
        Some("Trailer") => Group::Trailer,
        Some("PhotoMechanic") => Group::PhotoMechanic,
        Some("MIE") => Group::Mie,
        Some("PostScript") => Group::PostScript,
        Some("PDF") => Group::Pdf,
        Some("PDF-update") => Group::PdfUpdate,
        Some("XMP") => Group::Xmp,
        Some(other) => return Err(format!("unsupported group {other}").into()),
    };
    Ok(TagSelector::qualified(group, name))
}

fn parse_value(input: &Json) -> Result<Value, Box<dyn Error>> {
    if let Some(path) = input["file"].as_str() {
        return Ok(Value::Bytes(fs::read(path)?));
    }
    if let Some(source) = input["source_tag"].as_object() {
        let path = source["path"].as_str().ok_or("expected source tag path")?;
        let name = source["name"].as_str().ok_or("expected source tag name")?;
        let mut options = prasasti_gambar::ReadOptions::default();
        options.extract_geo_tiff_blocks = true;
        let metadata = read_path(path, &options)?;
        return metadata
            .get(&TagSelector::named(name))
            .map(|tag| tag.value().clone())
            .ok_or_else(|| format!("missing source tag {name}").into());
    }
    // a structure keeps its field order, as in the observations
    if let Some(fields) = input["fields"].as_array() {
        let fields = fields
            .iter()
            .map(|pair| match pair.as_array().map(Vec::as_slice) {
                Some([key, value]) => Ok((
                    key.as_str().ok_or("expected a field name")?.to_owned(),
                    parse_value(value)?,
                )),
                _ => Err("expected [field, value]".into()),
            })
            .collect::<Result<_, Box<dyn Error>>>()?;
        return Ok(Value::Struct(fields));
    }
    if let Some(text) = input.as_str() {
        return Ok(text.into());
    }
    if let Some(number) = input.as_i64() {
        return Ok(Value::Signed(number));
    }
    if let Some(values) = input.as_array() {
        return Ok(Value::List(
            values.iter().map(parse_value).collect::<Result<_, _>>()?,
        ));
    }
    if let Some([num, den]) = input["rational"].as_array().map(Vec::as_slice)
        && let (Some(num), Some(den)) = (num.as_i64(), den.as_i64())
    {
        return Ok(Rational::new(num, den).into());
    }
    Err("unsupported test edit value".into())
}

fn parse_edit(input: &Json) -> Result<Edit, Box<dyn Error>> {
    match text(input, "edit")? {
        "set" => Ok(Edit::set(selector(input)?, parse_value(&input["value"])?)),
        "remove" => Ok(Edit::remove(selector(input)?)),
        // the reference's `-TAG+=VALUE` and `-TAG-=VALUE`
        "add" => Ok(Edit::add_items(
            selector(input)?,
            parse_value(&input["value"])?,
        )),
        "delete" => Ok(Edit::remove_items(
            selector(input)?,
            parse_value(&input["value"])?,
        )),
        "clear" => Ok(Edit::ClearExif),
        "clear_all" => Ok(Edit::ClearAll),
        "copy" => {
            let path = text(input, "source")?;
            let image = read_path(path, &Default::default())?;
            for diagnostic in image.diagnostics() {
                eprintln!("Warning: {} - {path}", diagnostic.message);
            }
            let source = selector(&input["source_tag"])?;
            let tag = image
                .get(&source)
                .ok_or_else(|| format!("source tag not found: {source}"))?;
            Ok(Edit::copy(tag, selector(input)?))
        }
        _ => Err("unsupported test edit".into()),
    }
}

fn numeric(value: &Value) -> Json {
    match value {
        Value::List(values) => Json::Array(values.iter().map(numeric).collect()),
        Value::Rational(value) => json!(value.as_f64()),
        Value::Float(value) => json!(value),
        _ => json!(value.to_string()),
    }
}

/// Encodes lists and structures the way the harness stores the reference's.
fn structured(value: &Value, numeric_mode: bool) -> Json {
    match value {
        Value::List(items) => {
            json!({"list": items.iter().map(|item| structured(item, numeric_mode)).collect::<Vec<_>>()})
        }
        Value::Struct(fields) => json!({
            "fields": fields
                .iter()
                .map(|(name, item)| json!([name, structured(item, numeric_mode)]))
                .collect::<Vec<_>>()
        }),
        value if numeric_mode => numeric(value),
        value => json!(value.to_string()),
    }
}

/// The reference's JSON output drops every NUL from strings (`EscapeJSON`).
fn without_nul(json: &mut Json) {
    match json {
        Json::String(text) => text.retain(|ch| ch != '\0'),
        Json::Array(items) => items.iter_mut().for_each(without_nul),
        Json::Object(fields) => fields.values_mut().for_each(without_nul),
        _ => {}
    }
}

fn inspect(image: &Metadata, profile: &str) -> Json {
    let grouped = matches!(
        profile,
        "jpeg-grouped-display"
            | "jpeg-grouped-numeric"
            | "jpeg-flat-numeric"
            | "jpeg-unstructured-display"
            | "jpeg-unstructured-numeric"
            | "jpeg-duplicates-display"
            | "jpeg-duplicates-numeric"
            | "xisf-structured-display"
            | "xisf-structured-numeric"
    );
    let mut groups = Vec::new();
    let mut occurrences: Vec<_> = image.tags().iter().collect();
    if grouped && !profile.starts_with("jpeg-duplicates") {
        let mut preferred = std::collections::HashMap::new();
        for &tag in &occurrences {
            let key = (tag.family(), tag.location(), tag.name());
            preferred
                .entry(key)
                .and_modify(|previous: &mut &prasasti_gambar::Tag| {
                    // The reference promotes an existing zero-priority tag.
                    let current = match previous.priority() {
                        0 => 1,
                        priority => priority,
                    };
                    if tag.document_path() < previous.document_path()
                        || (tag.document_path() == previous.document_path()
                            && tag.priority() >= current)
                    {
                        *previous = tag;
                    }
                })
                .or_insert(tag);
        }
        occurrences.retain(|&tag| {
            std::ptr::eq(tag, preferred[&(tag.family(), tag.location(), tag.name())])
        });
    }
    if grouped {
        for tag in &occurrences {
            let group = (tag.family(), tag.location());
            if !groups.contains(&group) {
                groups.push(group);
            }
        }
        // the reference lists its own tags first, then File tags, then each
        // group path in the order it first found one
        occurrences.sort_by_key(|tag| {
            (
                tag.group() != Group::ExifTool,
                tag.group() != Group::File,
                groups
                    .iter()
                    .position(|&group| group == (tag.family(), tag.location())),
            )
        });
    }
    let mut tags = Vec::new();
    for tag in occurrences {
        if !grouped
            && !image
                .get(&TagSelector::named(tag.name()))
                .is_some_and(|selected| std::ptr::eq(tag, selected))
        {
            continue;
        }
        let key = if grouped {
            if tag.family() == tag.location() {
                format!("{}:{}", tag.location(), tag.name())
            } else {
                format!("{}:{}:{}", tag.family(), tag.location(), tag.name())
            }
        } else {
            tag.name().to_owned()
        };
        let numeric_mode = matches!(
            profile,
            "jpeg-grouped-numeric"
                | "jpeg-flat-numeric"
                | "jpeg-duplicates-numeric"
                | "jpeg-unstructured-numeric"
                | "xisf-structured-numeric"
        );
        let value = match tag.value() {
            // XMP keeps lists and structures, the reference's -struct output
            Value::Struct(_) if tag.group() == Group::Svg => structured(tag.value(), numeric_mode),
            Value::Struct(_) | Value::List(_)
                if tag.group() == Group::Xml && profile.starts_with("xisf-structured-") =>
            {
                structured(tag.value(), numeric_mode)
            }
            _ if tag.group() == Group::Xmp
                && (tag.is_list() || tag.printed_value() != Value::Text(tag.display_value())) =>
            {
                if numeric_mode {
                    structured(tag.value(), true)
                } else {
                    structured(&tag.printed_value(), false)
                }
            }
            // other multi-item list tags are arrays and one item is a scalar
            Value::List(_) if !numeric_mode && matches!(tag.printed_value(), Value::List(_)) => {
                structured(&tag.printed_value(), false)
            }
            Value::List(items)
                if tag.is_list() && (items.len() != 1 || tag.group() == Group::Jpeg2000) =>
            {
                json!({"list": items.iter().map(ToString::to_string).collect::<Vec<_>>()})
            }
            value if numeric_mode => numeric(value),
            _ => json!(tag.display_value()),
        };
        tags.push(json!([key, value]));
    }
    // the reference reports read warnings as tags of its own group, which
    // comes first in grouped output
    // while it reads a FLIR or SEQ file, the reference sets family 0 of
    // everything it finds to FLIR, its warnings included
    let flir = image
        .get(&TagSelector::named("FileType"))
        .is_some_and(|tag| matches!(tag.display_value().as_str(), "FLIR" | "SEQ"));
    let warning = if grouped && flir {
        "FLIR:ExifTool:Warning"
    } else if grouped {
        "ExifTool:Warning"
    } else {
        "Warning"
    };
    let warnings = image.diagnostics().iter().map(|item| match &item.location {
        // a warning filed under a group of its own, such as an MIE group
        Some(location) if grouped => json!([format!("ExifTool:{location}:Warning"), item.message]),
        _ => json!([warning, item.message]),
    });
    if grouped && flir {
        // with the FLIR group, after its last tag
        let at = tags
            .iter()
            .rposition(|tag| tag[0].as_str().is_some_and(|key| key.starts_with("FLIR:")))
            .map_or(0, |at| at + 1);
        tags.splice(at..at, warnings);
    } else if grouped {
        tags.splice(0..0, warnings);
    } else {
        tags.extend(warnings);
    }
    json!({"outcome": "read", "diagnostics": [], "tags": tags})
}

fn main() -> Result<(), Box<dyn Error>> {
    let request: Json = serde_json::from_reader(io::stdin().lock())?;
    let path = text(&request, "path")?;
    match text(&request, "operation")? {
        "read" => {
            let profile = text(&request, "profile")?;
            let mut options = prasasti_gambar::ReadOptions::default();
            options.unknown_tags = request["unknown_tags"].as_bool().unwrap_or_default();
            options.filesystem_tags = request["filesystem_tags"].as_bool().unwrap_or_default();
            options.extract_xisf_structures = profile.starts_with("xisf-structured-");
            if profile == "binary" {
                let selected = selector(&request["selector"])?;
                let xml = request["selector"]["name"].as_str() == Some("XML");
                options.extract_xml_blocks = xml;
                options.extract_geo_tiff_blocks = request["selector"]["name"]
                    .as_str()
                    .is_some_and(|name| name.starts_with("GeoTiff"));
                let image = read_path(path, &options)?;
                for diagnostic in image.diagnostics() {
                    eprintln!("Warning: {} - {path}", diagnostic.message);
                }
                let tags: Vec<_> = if xml {
                    image.select(&selected).collect()
                } else {
                    image.get(&selected).into_iter().collect()
                };
                for tag in tags {
                    match tag.binary_value() {
                        Ok(Some(bytes)) => io::stdout().lock().write_all(bytes)?,
                        Ok(None) => {}
                        Err(prasasti_gambar::Error::InvalidJpeg(message)) => {
                            eprintln!("Warning: [minor] {message} - {path}");
                        }
                        Err(error) => return Err(error.into()),
                    }
                }
            } else {
                let image = read_path(path, &options)?;
                let mut tags = inspect(&image, profile);
                without_nul(&mut tags);
                serde_json::to_writer(io::stdout().lock(), &tags)?;
            }
        }
        "write" => {
            let edits: EditPlan = request["edits"]
                .as_array()
                .ok_or("expected edits")?
                .iter()
                .map(parse_edit)
                .collect::<Result<_, _>>()?;
            let mut input = File::open(path)?;
            let mut output = Vec::new();
            // the reference names itself as the XMP toolkit; matching it keeps
            // the output bytes comparable
            let mut options = WriteOptions::default();
            options.xmp_toolkit = Some("Image::ExifTool 13.64".into());
            options.wrap_jxl_codestream =
                request["wrap_jxl_codestream"].as_bool().unwrap_or_default();
            let report = match rewrite(&mut input, &mut output, &edits, &options) {
                Ok(report) => report,
                Err(prasasti_gambar::Error::UnsafeRewrite("read-only raster image"))
                    if output.is_empty() =>
                {
                    let metadata = read_path(path, &Default::default())?;
                    let kind = metadata
                        .get(&TagSelector::named("FileType"))
                        .ok_or("missing raster type")?;
                    let mut kind = kind.display_value();
                    if kind == "XML" && path.to_ascii_lowercase().ends_with(".newer") {
                        kind = "NEWER".to_owned();
                    }
                    // the reference names the type the extension gives
                    if kind == "FLIR" && path.to_ascii_lowercase().ends_with(".fff") {
                        kind = "FFF".to_owned();
                    }
                    if kind == "DICOM" {
                        kind = std::path::Path::new(path)
                            .extension()
                            .and_then(|extension| extension.to_str())
                            .map(str::to_ascii_uppercase)
                            .filter(|extension| {
                                matches!(extension.as_str(), "ACR" | "DC3" | "DCM" | "DIC" | "DICM")
                            })
                            .unwrap_or_else(|| "DCM".to_owned());
                    }
                    eprintln!("Error: Writing of {kind} files is not yet supported - {path}");
                    serde_json::to_writer(io::stdout().lock(), &json!("rejected"))?;
                    return Ok(());
                }
                Err(prasasti_gambar::Error::UnsafeRewrite(
                    message @ ("Can't delete all meta information from MIE file"
                    | "Can't currently write msf3 files"
                    | "File contains no previous ExifTool update"),
                )) => {
                    eprintln!("Error: {message} - {path}");
                    serde_json::to_writer(io::stdout().lock(), &json!("rejected"))?;
                    return Ok(());
                }
                Err(error) => return Err(error.into()),
            };
            fs::write(text(&request, "output")?, output)?;
            for warning in report.warnings() {
                // ExifTool prints IPTC digit validation before opening the target.
                if warning.starts_with("[Minor] IPTC:") {
                    eprintln!("Warning: {warning}");
                } else {
                    eprintln!("Warning: {warning} - {path}");
                }
            }
            serde_json::to_writer(io::stdout().lock(), &json!(report.changed()))?;
        }
        _ => return Err("unsupported test operation".into()),
    }
    Ok(())
}
