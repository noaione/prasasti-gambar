//! Medical Research Council image headers and FEI microscope records.

mod fei;

use std::io::{Read, Seek, SeekFrom};

use super::blocks;
use crate::{ByteOrder, Diagnostic, Group, Metadata, ReadOptions, Tag, Value, number};

const LITTLE: ByteOrder = ByteOrder::Little;
const AXES: &[(u32, &str)] = &[(1, "X"), (2, "Y"), (3, "Z")];

pub(super) fn detect(head: &[u8]) -> bool {
    head.get(208..212)
        .is_some_and(|magic| matches!(magic, b"MAP " | b"MAP\0"))
        && head
            .get(212..216)
            .is_some_and(|stamp| matches!(stamp, b"DD\0\0" | b"DA\0\0" | b"\x11\x11\0\0"))
        && head[64..76]
            .as_chunks::<4>()
            .0
            .iter()
            .all(|axis| (1..=3).contains(&LITTLE.u32(axis)))
}

pub(super) fn read(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
) -> Result<Metadata, crate::Error> {
    let end = input.seek(SeekFrom::End(0))?;
    let mut budget = options.max_metadata_bytes;
    let bytes = blocks::bytes(input, 0..1024, &mut budget)?;
    let header = |word| LITTLE.u32(&bytes[word * 4..]);
    let mut output = blocks::file("MRC", "MRC", "image/x-mrc");

    for (word, name) in ["ImageWidth", "ImageHeight", "ImageDepth", "ImageMode"]
        .into_iter()
        .enumerate()
    {
        let value = header(word);
        let display = (word == 3).then(|| {
            display_enum(
                value,
                &[
                    (0, "8-bit signed integer"),
                    (1, "16-bit signed integer"),
                    (2, "32-bit signed real"),
                    (3, "complex 16-bit integer"),
                    (4, "complex 32-bit real"),
                    (6, "16-bit unsigned integer"),
                ],
            )
        });
        push(&mut output, name, value.into(), display);
    }
    for (word, name) in [(4, "StartPoint"), (7, "GridSize")] {
        push(
            &mut output,
            name,
            vector((word..word + 3).map(|i| header(i).to_string())),
            None,
        );
    }
    for (i, name) in [
        "CellWidth",
        "CellHeight",
        "CellDepth",
        "CellAlpha",
        "CellBeta",
        "CellGamma",
    ]
    .into_iter()
    .enumerate()
    {
        push(&mut output, name, float(header(10 + i)).into(), None);
    }
    for (i, name) in ["ImageWidthAxis", "ImageHeightAxis", "ImageDepthAxis"]
        .into_iter()
        .enumerate()
    {
        let value = header(16 + i);
        push(
            &mut output,
            name,
            value.into(),
            Some(display_enum(value, AXES)),
        );
    }
    for (i, name) in ["DensityMin", "DensityMax", "DensityMean"]
        .into_iter()
        .enumerate()
    {
        push(&mut output, name, float(header(19 + i)).into(), None);
    }
    let extended = u64::from(header(23));
    let kind = text(&bytes[104..108]);
    push(&mut output, "SpaceGroupNumber", header(22).into(), None);
    push(
        &mut output,
        "ExtendedHeaderSize",
        Value::Unsigned(extended),
        None,
    );
    push(
        &mut output,
        "ExtendedHeaderType",
        kind.as_ref().into(),
        None,
    );
    push(&mut output, "MRCVersion", header(27).into(), None);
    let origin = vector((49..52).map(|i| number::perl(float(header(i)))));
    push(&mut output, "Origin", origin, None);
    let stamp = &bytes[212..216];
    push(
        &mut output,
        "MachineStamp",
        vector(stamp.iter().map(u8::to_string)),
        Some(
            stamp
                .iter()
                .map(|byte| format!("0x{byte:02x}"))
                .collect::<Vec<_>>()
                .join(" "),
        ),
    );
    push(&mut output, "RMSDeviation", float(header(54)).into(), None);
    let labels = header(55);
    push(&mut output, "NumberOfLabels", labels.into(), None);
    for i in 0..labels.min(10) as usize {
        let at = 224 + i * 80;
        push(
            &mut output,
            &format!("Label{i}"),
            text(&bytes[at..at + 80]).as_ref().into(),
            None,
        );
    }
    if extended != 0 && matches!(kind.as_ref(), "FEI1" | "FEI2") {
        extended_headers(
            input,
            end,
            extended,
            u64::from(header(2)),
            &mut budget,
            &mut output,
            options,
        )?;
    }
    Ok(output)
}

fn extended_headers(
    input: &mut (impl Read + Seek),
    end: u64,
    extended: u64,
    count: u64,
    budget: &mut u64,
    output: &mut Metadata,
    options: &ReadOptions,
) -> Result<(), crate::Error> {
    if end < 1028 {
        warning(output, 1024, "Error reading extended header");
        return Ok(());
    }
    let size = u64::from(LITTLE.u32(&blocks::bytes(input, 1024..1028, budget)?));
    if size < 4 || size.saturating_mul(count) > extended {
        warning(output, 1024, "Corrupted extended header");
        return Ok(());
    }
    let frames = if options.extract_mrc_frames {
        count.max(1)
    } else {
        1
    };
    for i in 0..frames {
        let at = 1024 + i * size;
        if at + size > end {
            warning(output, at, &format!("Error reading extended header {i}"));
            return Ok(());
        }
        let data = blocks::bytes(input, at..at + size, budget)?;
        let first = output.tags.len();
        fei(&data, output);
        if i != 0 {
            for tag in &mut output.tags[first..] {
                tag.document = Some(vec![i as usize].into_boxed_slice());
            }
        }
    }
    if frames < count {
        warning(
            output,
            1024,
            "[minor] Use the ExtractEmbedded option to read metadata for all frames",
        );
    }
    Ok(())
}

struct Field(
    usize,
    &'static str,
    Kind,
    u32,
    &'static [(u32, &'static str)],
);

#[derive(Clone, Copy)]
enum Kind {
    U8,
    U32,
    Mask,
    Double,
    Days,
    Timestamp,
    Text16,
    Text80,
}

fn fei(data: &[u8], output: &mut Metadata) {
    let mut mask = 0;
    for &Field(offset, name, kind, condition, labels) in fei::FIELDS {
        let length = match kind {
            Kind::U8 => 1,
            Kind::U32 | Kind::Mask => 4,
            Kind::Double | Kind::Days | Kind::Timestamp => 8,
            Kind::Text16 => 16,
            Kind::Text80 => 80,
        };
        let Some(bytes) = data.get(offset..offset + length) else {
            continue;
        };
        if condition != 0 && mask & condition == 0 {
            continue;
        }
        let mut display = None;
        let value: Value = match kind {
            Kind::Mask => {
                mask = LITTLE.u32(bytes);
                display = Some(format!("0x{mask:08x}"));
                mask.into()
            }
            Kind::U32 => LITTLE.u32(bytes).into(),
            Kind::U8 => u32::from(bytes[0]).into(),
            Kind::Double | Kind::Days => {
                let value = f64::from_le_bytes(bytes.try_into().expect("double"));
                if matches!(kind, Kind::Days) {
                    number::unix_time((value - 25569.0) * 86400.0).into()
                } else {
                    value.into()
                }
            }
            Kind::Timestamp => {
                let micros = i64::from_le_bytes(bytes.try_into().expect("timestamp"));
                let Ok(time) = jiff::Timestamp::from_microsecond(micros) else {
                    continue;
                };
                format!(
                    "{}.{:06}Z",
                    number::unix_time(time.as_second() as f64),
                    micros.rem_euclid(1_000_000)
                )
                .into()
            }
            Kind::Text16 | Kind::Text80 => text(bytes).as_ref().into(),
        };
        if !labels.is_empty()
            && let Some(number) = value.as_u64()
        {
            display = Some(display_enum(number as u32, labels));
        }
        push(output, name, value, display);
    }
}

fn float(raw: u32) -> f64 {
    f64::from(f32::from_bits(raw))
}

fn vector(values: impl Iterator<Item = String>) -> Value {
    values.collect::<Vec<_>>().join(" ").into()
}

fn text(bytes: &[u8]) -> std::borrow::Cow<'_, str> {
    String::from_utf8_lossy(bytes.split(|byte| *byte == 0).next().unwrap_or_default())
}

fn display_enum(value: u32, labels: &[(u32, &str)]) -> String {
    labels
        .iter()
        .find_map(|&(code, label)| (code == value).then_some(label))
        .map_or_else(|| format!("Unknown ({value})"), str::to_owned)
}

fn push(output: &mut Metadata, name: &str, value: Value, display: Option<String>) {
    let mut tag = Tag::new(Group::File, name, value);
    tag.display = display;
    output.tags.push(tag);
}

fn warning(output: &mut Metadata, offset: u64, message: &str) {
    output.diagnostics.push(Diagnostic {
        offset,
        message: message.into(),
        location: None,
    });
}
