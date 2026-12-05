//! GeoTIFF keys stored in the directory, double and ASCII fields.

use crate::{ByteOrder, Diagnostic, Group, Metadata, Tag, Value};

use super::{Directory, Kind, geotiff_catalog::KEYS};

const DIRECTORY: u16 = 0x87af;
const DOUBLE: u16 = 0x87b0;
const ASCII: u16 = 0x87b1;

pub(super) fn extract(
    directory: &Directory<'_>,
    order: ByteOrder,
    base: u64,
    output: &mut Metadata,
    expose_blocks: bool,
) {
    let Some(keys) = directory.entry(DIRECTORY) else {
        return;
    };
    let bytes = keys.data.as_ref();
    let double = directory.entry(DOUBLE);
    let ascii = directory.entry(ASCII);
    if expose_blocks {
        for (name, entry, mark) in [
            ("GeoTiffDirectory", Some(keys), true),
            ("GeoTiffDoubleParams", double, true),
            ("GeoTiffAsciiParams", ascii, false),
        ] {
            if let Some(entry) = entry {
                let mut data = entry.data.to_vec();
                if mark {
                    data.extend(match order {
                        ByteOrder::Little => b"II",
                        ByteOrder::Big => b"MM",
                    });
                }
                output
                    .tags
                    .push(Tag::new(directory.group, name, Value::Bytes(data)));
            }
        }
    }
    let Some(header) = bytes.get(..8) else {
        warn(output, base, "Bad GeoTIFF directory");
        return;
    };
    let count = usize::from(order.u16(&header[6..]));
    let Some(records) = bytes.get(8..8 * (count + 1)) else {
        warn(output, base, "Bad GeoTIFF directory");
        return;
    };
    let version = format!(
        "{}.{}.{}",
        order.u16(header),
        order.u16(&header[2..]),
        order.u16(&header[4..])
    );
    output
        .tags
        .push(Tag::new(Group::GeoTiff, "GeoTiffVersion", version.into()));
    for record in records.as_chunks::<8>().0 {
        let id = order.u16(record);
        let Ok(found) = KEYS.binary_search_by_key(&id, |key| key.0) else {
            continue;
        };
        let (_, name, labels) = KEYS[found];
        let location = order.u16(&record[2..]);
        let count = usize::from(order.u16(&record[4..]));
        let offset = usize::from(order.u16(&record[6..]));
        let value = if location == 0 {
            (offset as u32).into()
        } else {
            let (kind, source, label) = match location {
                DIRECTORY => (Kind::Short, Some(bytes), "int16u"),
                DOUBLE => (
                    Kind::Double,
                    double.map(|entry| entry.data.as_ref()),
                    "double",
                ),
                ASCII => (
                    Kind::Ascii,
                    ascii.map(|entry| entry.data.as_ref()),
                    "string",
                ),
                _ => {
                    warn(
                        output,
                        base,
                        format!("Unknown GeoTiff location ({location}) for {name}"),
                    );
                    continue;
                }
            };
            let size = kind.width();
            let Some(data) =
                source.and_then(|bytes| bytes.get(offset * size..(offset + count) * size))
            else {
                warn(output, base, format!("Missing {label} data for {name}"));
                continue;
            };
            if matches!(kind, Kind::Ascii) {
                let raw = data.strip_suffix(b"|").unwrap_or(data);
                Kind::Ascii.decode(raw, order)
            } else {
                match kind.decode(data, order) {
                    Value::List(values) => values
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join(" ")
                        .into(),
                    value => value,
                }
            }
        };
        let index = value
            .as_u64()
            .and_then(|number| u16::try_from(number).ok())
            .and_then(|number| labels.binary_search_by_key(&number, |(key, _)| *key).ok());
        let mut tag = Tag::new(Group::GeoTiff, name, value);
        tag.display = index.map(|index| labels[index].1.to_owned());
        output.tags.push(tag);
    }
}

fn warn(output: &mut Metadata, offset: u64, message: impl Into<String>) {
    output.diagnostics.push(Diagnostic {
        location: None,
        offset,
        message: message.into(),
    });
}
