//! Sony DSC-F1 PMP: a 124-byte header in front of a JPEG image.

use std::io::{Cursor, Read, Seek, SeekFrom};

use super::{blocks, jpeg};
use crate::{ByteOrder, Error, Group, Metadata, ReadOptions, Tag, Value, xmp};

const HEADER: u64 = 124;

pub(super) fn detect(head: &[u8; 128]) -> bool {
    head[8..12] == [0, 0, 0, 0x7c] && head[124..] == [0xff, 0xd8, 0xff, 0xdb]
}

fn tag(output: &mut Metadata, name: &str, value: impl Into<Value>, display: Option<String>) {
    let mut tag = Tag::new(Group::Sony, name, value.into());
    tag.display = display;
    output.tags.push(tag);
}

fn label(value: u8, table: &[(u8, &str)]) -> String {
    table
        .iter()
        .find_map(|(id, name)| (*id == value).then(|| (*name).to_owned()))
        .unwrap_or_else(|| format!("Unknown ({value})"))
}

pub(super) fn read(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
) -> Result<Metadata, Error> {
    let mut budget = options.max_metadata_bytes;
    let end = input.seek(SeekFrom::End(0))?;
    // shortcut: the whole JPEG is buffered like PGF's PNG, stream it if PMP files outgrow the metadata budget
    let file = blocks::bytes(input, 0..end, &mut budget)?;
    let (header, image) = file.split_at(HEADER as usize);
    let order = ByteOrder::Big;
    let mut output = blocks::file("PMP", "PMP", "image/x-sony-pmp");
    output.tags.extend(
        [("Make", "Sony"), ("Model", "DSC-F1")]
            .map(|(name, value)| Tag::new(Group::ExifTool, name, value.into())),
    );

    let mut bounded = options.clone();
    bounded.max_metadata_bytes = budget;
    let jpeg = jpeg::read(&mut Cursor::new(image), &bounded)?;
    // the JPEG's own file type tags give way to PMP's, and composites are made once at the end
    let embedded: Vec<_> = jpeg
        .tags
        .into_iter()
        .skip(3)
        .filter(|tag| tag.group != Group::Composite)
        .collect();
    let (file_tags, rest): (Vec<_>, Vec<_>) = embedded
        .into_iter()
        .partition(|tag| tag.group == Group::File);
    output.tags.extend(file_tags);
    output
        .diagnostics
        .extend(jpeg.diagnostics.into_iter().map(|mut diagnostic| {
            diagnostic.offset += HEADER;
            diagnostic
        }));

    let start = order.u32(&header[8..]);
    let length = order.u32(&header[12..]);
    tag(&mut output, "JpgFromRawStart", start, None);
    tag(&mut output, "JpgFromRawLength", length, None);
    tag(
        &mut output,
        "SonyImageWidth",
        u32::from(order.u16(&header[22..])),
        None,
    );
    tag(
        &mut output,
        "SonyImageHeight",
        u32::from(order.u16(&header[24..])),
        None,
    );
    let orientation = header[27];
    tag(
        &mut output,
        "Orientation",
        u32::from(orientation),
        Some(label(
            orientation,
            &[
                (0, "Horizontal (normal)"),
                (1, "Rotate 270 CW"),
                (2, "Rotate 180"),
                (3, "Rotate 90 CW"),
            ],
        )),
    );
    let quality = header[29];
    tag(
        &mut output,
        "ImageQuality",
        u32::from(quality),
        Some(label(
            quality,
            &[(8, "Snap Shot"), (23, "Standard"), (51, "Fine")],
        )),
    );
    let comment = &header[52..71];
    let comment = &comment[..comment.iter().position(|&b| b == 0).unwrap_or(19)];
    tag(
        &mut output,
        "Comment",
        String::from_utf8_lossy(comment).into_owned(),
        None,
    );
    for (name, at) in [("DateTimeOriginal", 76), ("ModifyDate", 84)] {
        let [year, month, day, hour, minute, second] =
            std::array::from_fn(|index| u32::from(header[at + index]));
        let year = year + if year < 70 { 2000 } else { 1900 };
        tag(
            &mut output,
            name,
            format!("{year:04}:{month:02}:{day:02} {hour:02}:{minute:02}:{second:02}"),
            None,
        );
    }
    let signed = |at: usize| order.u16(&header[at..]) as i16;
    let exposure = signed(102);
    if exposure > 0 {
        let seconds = 2f64.powf(-f64::from(exposure) / 100.0);
        tag(
            &mut output,
            "ExposureTime",
            Value::Float(seconds),
            Some(xmp::print_exposure_time(seconds)),
        );
    }
    let fnumber = signed(106);
    if fnumber > 0 {
        tag(
            &mut output,
            "FNumber",
            Value::Float(f64::from(fnumber) / 100.0),
            None,
        );
    }
    let compensation = signed(108);
    if compensation != -1 && compensation != i16::MIN {
        tag(
            &mut output,
            "ExposureCompensation",
            Value::Float(f64::from(compensation) / 100.0),
            None,
        );
    }
    let focal = signed(112);
    if focal > 0 {
        let millimeters = f64::from(focal) / 100.0;
        tag(
            &mut output,
            "FocalLength",
            Value::Float(millimeters),
            Some(format!("{millimeters:.1} mm")),
        );
    }
    let flash = header[118];
    tag(
        &mut output,
        "Flash",
        u32::from(flash),
        Some(label(flash, &[(0, "No Flash"), (1, "Fired")])),
    );
    let range = usize::try_from(start)
        .ok()
        .zip(usize::try_from(length).ok())
        .and_then(|(start, length)| file.get(start..start.checked_add(length)?));
    if let Some(range) = range {
        tag(
            &mut output,
            "JpgFromRaw",
            Value::Bytes(range.to_vec()),
            None,
        );
    }
    output.tags.extend(rest);
    Ok(output)
}
