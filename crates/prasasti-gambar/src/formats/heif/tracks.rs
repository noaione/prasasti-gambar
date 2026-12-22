//! Movie and picture-track headers shared by the HEIF sequence brands.

use std::io::{Read, Seek};

use super::{blocks, boxes, quicktime, text};
use crate::{Diagnostic, Error, Metadata, Value, exif, number};

const SHORT: Error = Error::InvalidContainer("truncated QuickTime track header");
const EPOCH: u64 = 2_082_844_800;

fn word(data: &[u8], at: usize) -> u32 {
    boxes::u32be(&data[at..])
}

fn half(data: &[u8], at: usize) -> u32 {
    u16::from_be_bytes([data[at], data[at + 1]]).into()
}

fn fixed(value: u32) -> f64 {
    f64::from(value as i32) / 65536.0
}

fn matrix(data: &[u8]) -> String {
    (0..9)
        .map(|index| {
            let value = word(data, index * 4);
            number::perl(if index % 3 == 2 {
                f64::from(value as i32) / 1073741824.0
            } else {
                fixed(value)
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn duration(value: u64, scale: u32) -> f64 {
    value as f64 / f64::from(scale.max(1))
}

struct Header<'a> {
    version: u32,
    created: u64,
    modified: u64,
    value: u32,
    ticks: u64,
    rest: &'a [u8],
}

impl<'a> Header<'a> {
    fn parse(data: &'a [u8], track: bool, remainder: usize) -> Result<Self, Error> {
        let version = u32::from(*data.first().ok_or(SHORT)?);
        let width = match version {
            0 => 4,
            1 => 8,
            _ => return Err(Error::InvalidContainer("unknown QuickTime header version")),
        };
        let value = 4 + width * 2;
        let ticks = value + if track { 8 } else { 4 };
        let end = ticks + width;
        let rest = data
            .get(end..)
            .filter(|tail| tail.len() >= remainder)
            .ok_or(SHORT)?;
        let time = |at| {
            let mut bytes = [0; 8];
            bytes[8 - width..].copy_from_slice(&data[at..at + width]);
            u64::from_be_bytes(bytes)
        };
        Ok(Self {
            version,
            created: time(4),
            modified: time(4 + width),
            value: word(data, value),
            ticks: time(ticks),
            rest,
        })
    }

    fn dates(&self, tags: &mut Tags<'_>, names: [&str; 2]) {
        for (name, time) in names.into_iter().zip([self.created, self.modified]) {
            let date = if time == 0 {
                "0000:00:00 00:00:00".into()
            } else {
                if time < EPOCH
                    && !tags.output.diagnostics.iter().any(|warning| {
                        warning.message == "Patched incorrect time zero for QuickTime date/time tag"
                    })
                {
                    tags.output.diagnostics.push(Diagnostic {
                        offset: 0,
                        location: None,
                        message: "Patched incorrect time zero for QuickTime date/time tag".into(),
                    });
                }
                match time.checked_sub(EPOCH).unwrap_or(time) {
                    0 => "1970:01:01 00:00:00".into(),
                    seconds if seconds <= 253_402_300_799 => number::unix_time(seconds as f64),
                    _ => continue,
                }
            };
            tags.add(name, date);
        }
    }
}

struct Tags<'a> {
    output: &'a mut Metadata,
    location: Option<&'a str>,
}

impl Tags<'_> {
    fn add(&mut self, name: &str, value: impl Into<Value>) {
        quicktime(self.output, self.location, name, value, None);
    }

    fn display(&mut self, name: &str, value: impl Into<Value>, display: &str) {
        quicktime(self.output, self.location, name, value, Some(display));
    }

    fn volume(&mut self, name: &str, value: u32) {
        let value = f64::from(value) / 256.0;
        self.display(name, value, &format!("{:.2}%", value * 100.0));
    }

    fn duration(&mut self, name: &str, ticks: u64, scale: u32) {
        if scale == 0 {
            self.add(name, Value::Unsigned(ticks));
        } else {
            let time = duration(ticks, scale);
            self.display(name, time, &blocks::duration(time));
        }
    }
}

fn movie_header(data: &[u8], tags: &mut Tags<'_>) -> Result<(u32, f64), Error> {
    let header = Header::parse(data, false, 80)?;
    let scale = header.value;
    let rest = header.rest;
    tags.add("MovieHeaderVersion", header.version);
    header.dates(tags, ["CreateDate", "ModifyDate"]);
    tags.add("TimeScale", scale);
    tags.duration("Duration", header.ticks, scale);
    tags.add("PreferredRate", fixed(word(rest, 0)));
    tags.volume("PreferredVolume", half(rest, 4));
    tags.add("MatrixStructure", matrix(&rest[16..52]));
    for (index, name) in [
        "PreviewTime",
        "PreviewDuration",
        "PosterTime",
        "SelectionTime",
        "SelectionDuration",
        "CurrentTime",
    ]
    .into_iter()
    .enumerate()
    {
        tags.duration(name, word(rest, 52 + index * 4).into(), scale);
    }
    tags.add("NextTrackID", word(rest, 76));
    Ok((scale, duration(header.ticks, scale)))
}

fn track_header(data: &[u8], tags: &mut Tags<'_>, scale: u32) -> Result<(), Error> {
    let header = Header::parse(data, true, 60)?;
    let rest = header.rest;
    tags.add("TrackHeaderVersion", header.version);
    header.dates(tags, ["TrackCreateDate", "TrackModifyDate"]);
    tags.add("TrackID", header.value);
    tags.duration("TrackDuration", header.ticks, scale);
    tags.add("TrackLayer", half(rest, 8));
    tags.volume("TrackVolume", half(rest, 12));
    tags.add("MatrixStructure", matrix(&rest[16..52]));
    for (name, at) in [("ImageWidth", 52), ("ImageHeight", 56)] {
        let value = word(rest, at);
        if value != 0 {
            // ExifTool accepts dimensions stored as integers as well as 16.16 values.
            tags.add(
                name,
                if value & 0xfff00000 != 0 {
                    value >> 16
                } else {
                    value
                },
            );
        }
    }
    Ok(())
}

fn media_header(data: &[u8], tags: &mut Tags<'_>) -> Result<(), Error> {
    let header = Header::parse(data, false, 2)?;
    tags.add("MediaHeaderVersion", header.version);
    header.dates(tags, ["MediaCreateDate", "MediaModifyDate"]);
    tags.add("MediaTimeScale", header.value);
    tags.duration("MediaDuration", header.ticks, header.value);
    match half(header.rest, 0) {
        0 => {}
        language @ (1..=0x3ff | 0x7fff) => tags.add("MediaLanguageCode", language),
        language => {
            let code = [10, 5, 0].map(|shift| ((language >> shift) & 31) as u8 + b'`');
            tags.add("MediaLanguageCode", text(&code));
        }
    }
    Ok(())
}

pub(super) fn description(data: &[u8]) -> Option<String> {
    let data = data.get(24..)?;
    let data = match data.split_first() {
        Some((&len, rest)) if len < 32 && usize::from(len) <= rest.len() => {
            &rest[..usize::from(len)]
        }
        _ => data.split(|&byte| byte == 0).next()?,
    };
    (!data.is_empty()).then(|| text(data))
}

fn handler(data: &[u8], tags: &mut Tags<'_>) -> Result<(), Error> {
    let kind = data.get(8..12).ok_or(SHORT)?;
    match kind {
        b"pict" => tags.display("HandlerType", text(kind), "Picture"),
        b"vide" => tags.display("HandlerType", text(kind), "Video Track"),
        b"soun" => tags.display("HandlerType", text(kind), "Audio Track"),
        b"meta" => tags.display("HandlerType", text(kind), "NRT Metadata"),
        _ => tags.add("HandlerType", text(kind)),
    }
    if let Some(vendor) = data.get(12..16).filter(|bytes| *bytes != [0; 4]) {
        tags.add("HandlerVendorID", text(vendor));
    }
    if let Some(name) = description(data) {
        tags.add("HandlerDescription", name);
    }
    Ok(())
}

fn read_track(
    input: &mut (impl Read + Seek),
    parent: &boxes::BoxHeader,
    tags: &mut Tags<'_>,
    scale: u32,
    budget: &mut u64,
    describe: bool,
) -> Result<(), Error> {
    for item in boxes::scan(input, parent.data.clone())? {
        match (&parent.id, &item.id) {
            (b"trak", b"mdia") | (b"mdia", b"minf") | (b"minf", b"stbl") => {
                read_track(input, &item, tags, scale, budget, describe)?;
            }
            (b"trak", b"tkhd") => {
                track_header(&blocks::bytes(input, item.data, budget)?, tags, scale)?
            }
            (b"mdia", b"mdhd") => media_header(&blocks::bytes(input, item.data, budget)?, tags)?,
            (b"mdia", b"hdlr") => handler(&blocks::bytes(input, item.data, budget)?, tags)?,
            (b"minf", b"vmhd") => {
                let data = blocks::bytes(input, item.data, budget)?;
                if data.len() < 12 {
                    return Err(SHORT);
                }
                let mode = half(&data, 4);
                if mode == 0 {
                    tags.display("GraphicsMode", mode, "srcCopy");
                } else {
                    tags.add("GraphicsMode", mode);
                }
                tags.add(
                    "OpColor",
                    format!("{} {} {}", half(&data, 6), half(&data, 8), half(&data, 10)),
                );
            }
            (b"stbl", b"stsd") if describe => {
                // A picture track exposes the sample-entry FourCC. Its codec
                // configuration is available through the primary item's properties.
                let end = (item.data.start + 16).min(item.data.end);
                let data = blocks::bytes(input, item.data.start..end, budget)?;
                if data.len() >= 16 && word(&data, 4) != 0 {
                    tags.add("OtherFormat", text(&data[12..16]));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Adds what a track's samples say, after the track's headers; the last
/// argument is the track's group, as `Track1`.
pub(in crate::formats) type Samples<'a, R> =
    dyn FnMut(&mut R, &boxes::BoxHeader, &mut Metadata, &str, &mut u64) -> Result<(), Error> + 'a;

/// The movie header and the tracks of a `moov` box, and the movie's seconds.
/// With `samples`, sample descriptions are left to it.
pub(in crate::formats) fn read<R: Read + Seek>(
    input: &mut R,
    item: &boxes::BoxHeader,
    output: &mut Metadata,
    budget: &mut u64,
    mut samples: Option<&mut Samples<'_, R>>,
) -> Result<f64, Error> {
    let children = boxes::scan(input, item.data.clone())?;
    let (scale, seconds) = if let Some(header) = children.iter().find(|child| &child.id == b"mvhd")
    {
        movie_header(
            &blocks::bytes(input, header.data.clone(), budget)?,
            &mut Tags {
                output,
                location: None,
            },
        )?
    } else {
        (0, 0.0)
    };
    for (index, track) in children
        .iter()
        .filter(|child| &child.id == b"trak")
        .enumerate()
    {
        let location = format!("Track{}", index + 1);
        let first = output.tags.len();
        read_track(
            input,
            track,
            &mut Tags {
                output,
                location: Some(&location),
            },
            scale,
            budget,
            samples.is_none(),
        )?;
        if let Some(samples) = &mut samples {
            samples(input, track, output, &location, budget)?;
        }
        for tag in &mut output.tags[first..] {
            tag.priority = 0;
        }
    }
    Ok(seconds)
}

pub(super) fn bitrate(output: &mut Metadata, bytes: u64, seconds: f64) {
    output.tags.extend(exif::bitrate(bytes, seconds));
}
