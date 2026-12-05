//! GIF logical screen, extensions and lossless metadata rewrites.

use std::io::{self, Read, Seek, SeekFrom, Write};
use std::ops::Range;

use super::blocks::{self, Family};
use crate::{
    Edit, EditOutcome, Error, Group, Metadata, ReadOptions, Tag, Value, WriteOptions, WriteReport,
    exif, xmp,
};

const XMP: &[u8] = b"XMP DataXMP";
const ICC: &[u8] = b"ICCRGBG1012";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Image,
    Comment,
    Text,
    Control,
    Animation,
    Icc,
    Xmp,
    MidiControl,
    MidiSong,
    Jumbf,
    Other,
}

impl Kind {
    fn family(self) -> Option<Family> {
        match self {
            Self::Icc => Some(Family::Icc),
            Self::Xmp => Some(Family::Xmp),
            _ => None,
        }
    }
}

struct Block {
    kind: Kind,
    span: Range<u64>,
    data: Range<u64>,
}

pub(crate) fn detect(head: &[u8]) -> bool {
    head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a")
}

fn le16(data: &[u8]) -> u16 {
    u16::from_le_bytes(data[..2].try_into().expect("two bytes"))
}

fn table(flags: u8) -> u64 {
    if flags & 0x80 == 0 {
        0
    } else {
        6 << (flags & 7)
    }
}

fn byte(input: &mut impl Read) -> Result<u8, Error> {
    let mut byte = [0];
    input.read_exact(&mut byte)?;
    Ok(byte[0])
}

struct Gif {
    screen: [u8; 13],
    first: u64,
    blocks: Vec<Block>,
    trailer: Range<u64>,
}

fn scan(input: &mut (impl Read + Seek)) -> Result<Gif, Error> {
    let len = input.seek(SeekFrom::End(0))?;
    input.rewind()?;
    let mut screen = [0; 13];
    input.read_exact(&mut screen)?;
    let first = 13 + table(screen[10]);
    let mut blocks = Vec::new();
    let mut at = first;
    while at < len {
        input.seek(SeekFrom::Start(at))?;
        let marker = byte(input)?;
        if marker == 0x3b {
            return Ok(Gif {
                screen,
                first,
                blocks,
                trailer: at..len,
            });
        }
        let (kind, start) = match marker {
            0x2c => {
                let mut screen = [0; 9];
                input.read_exact(&mut screen)?;
                (Kind::Image, at + 11 + table(screen[8]))
            }
            0x21 => match byte(input)? {
                0xfe => (Kind::Comment, at + 2),
                0xf9 => (Kind::Control, at + 2),
                1 => (Kind::Text, at + 3 + u64::from(byte(input)?)),
                0xff => {
                    if byte(input)? == 11 {
                        let mut id = [0; 11];
                        input.read_exact(&mut id)?;
                        let kind = if id == XMP {
                            Kind::Xmp
                        } else if id == ICC {
                            Kind::Icc
                        } else if &id == b"NETSCAPE2.0" {
                            Kind::Animation
                        } else if &id == b"MIDICTRLJon" {
                            Kind::MidiControl
                        } else if &id == b"MIDISONGDm7" {
                            Kind::MidiSong
                        } else if &id == b"C2PA_GIF\x01\0\0" {
                            Kind::Jumbf
                        } else {
                            Kind::Other
                        };
                        (kind, at + 14)
                    } else {
                        (Kind::Other, at + 2)
                    }
                }
                _ => (Kind::Other, at + 2),
            },
            _ => return Err(Error::InvalidContainer("unexpected GIF block")),
        };
        let mut end = start;
        loop {
            if end >= len {
                return Err(Error::InvalidContainer("truncated GIF data sub-block"));
            }
            input.seek(SeekFrom::Start(end))?;
            let size = u64::from(byte(input)?);
            end += size + 1;
            if size == 0 {
                break;
            }
        }
        blocks.push(Block {
            kind,
            span: at..end,
            data: start..end - 1,
        });
        at = end;
    }
    Err(Error::InvalidContainer("missing GIF trailer"))
}

fn payload(
    input: &mut (impl Read + Seek),
    block: &Block,
    budget: &mut u64,
) -> Result<Vec<u8>, Error> {
    let data = blocks::bytes(input, block.data.clone(), budget)?;
    if block.kind == Kind::Xmp {
        let close = [
            b"<?xpacket end='w'?>".as_slice(),
            b"<?xpacket end='r'?>",
            b"<?xpacket end=\"w\"?>",
            b"<?xpacket end=\"r\"?>",
        ];
        let end = close
            .iter()
            .find_map(|close| {
                data.windows(close.len())
                    .position(|window| window == *close)
                    .map(|at| at + close.len())
            })
            .or_else(|| data.iter().position(|&byte| byte == 0))
            .unwrap_or(data.len());
        return Ok(data[..end].to_vec());
    }
    let mut out = Vec::new();
    let mut rest = data.as_slice();
    while let Some((&size, tail)) = rest.split_first() {
        let (chunk, remaining) = tail
            .split_at_checked(usize::from(size))
            .ok_or(Error::InvalidContainer("truncated GIF data sub-block"))?;
        out.extend(chunk);
        rest = remaining;
    }
    Ok(out)
}

fn add_tag(
    output: &mut Metadata,
    group: Group,
    name: &str,
    value: impl Into<Value>,
    print: Option<String>,
) {
    let mut tag = Tag::new(group, name, value.into());
    tag.display = print;
    output.tags.push(tag);
}

pub(crate) fn read(
    input: &mut (impl Read + Seek),
    options: &ReadOptions,
) -> Result<Metadata, Error> {
    let gif = scan(input)?;
    let mut output = blocks::file("GIF", "GIF", "image/gif");
    let group = Group::Gif;
    let screen = gif.screen;
    let flags = screen[10];
    add_tag(
        &mut output,
        group,
        "GIFVersion",
        String::from_utf8_lossy(&screen[3..6]).into_owned(),
        None,
    );
    for (name, value, print) in [
        ("ImageWidth", u32::from(le16(&screen[6..])), None),
        ("ImageHeight", u32::from(le16(&screen[8..])), None),
        (
            "HasColorMap",
            u32::from(flags >> 7),
            Some(if flags & 0x80 != 0 { "Yes" } else { "No" }.into()),
        ),
        (
            "ColorResolutionDepth",
            u32::from(((flags >> 4) & 7) + 1),
            None,
        ),
        ("BitsPerPixel", u32::from((flags & 7) + 1), None),
        ("BackgroundColor", u32::from(screen[11]), None),
    ] {
        add_tag(&mut output, group, name, value, print);
    }
    if screen[12] != 0 {
        let ratio = (f64::from(screen[12]) + 15.0) / 64.0;
        add_tag(
            &mut output,
            group,
            "PixelAspectRatio",
            Value::Float(ratio),
            None,
        );
    }
    let mut budget = options.max_metadata_bytes;
    let mut frames = 0;
    let mut duration = 0u64;
    let mut documents = 0;
    for block in &gif.blocks {
        match block.kind {
            Kind::Image => frames += 1,
            Kind::Other => {}
            kind => {
                let data = payload(input, block, &mut budget)?;
                if let Some(family) = kind.family() {
                    family.extract(&data, block.data.start, &mut output, options);
                } else {
                    match (kind, data.as_slice()) {
                        (Kind::Comment | Kind::Text, bytes) if !bytes.is_empty() => {
                            let (group, name) = if kind == Kind::Comment {
                                (Group::File, "Comment")
                            } else {
                                (group, "Text")
                            };
                            let text = String::from_utf8_lossy(bytes).into_owned();
                            add_tag(&mut output, group, name, text, None);
                            if kind == Kind::Comment {
                                output.tags.last_mut().expect("comment tag").priority = 0;
                            }
                        }
                        (Kind::Control, [bits, low, high, color]) => {
                            duration += u64::from(u16::from_le_bytes([*low, *high]));
                            if bits & 1 != 0 {
                                add_tag(
                                    &mut output,
                                    group,
                                    "TransparentColor",
                                    u32::from(*color),
                                    None,
                                );
                            }
                        }
                        (Kind::Animation, [_, low, high, ..]) => {
                            let count = u32::from(u16::from_le_bytes([*low, *high]));
                            add_tag(
                                &mut output,
                                group,
                                "AnimationIterations",
                                count,
                                (count == 0).then(|| "Infinite".into()),
                            );
                        }
                        (Kind::MidiControl, data) => {
                            for (name, &value) in [
                                "MIDIControlVersion",
                                "SequenceNumber",
                                "MelodicPolyphony",
                                "PercussivePolyphony",
                            ]
                            .into_iter()
                            .zip(data)
                            {
                                add_tag(&mut output, group, name, u32::from(value), None);
                            }
                            if let Some(bytes) = data.get(4..6) {
                                let channels = u32::from(le16(bytes));
                                add_tag(
                                    &mut output,
                                    group,
                                    "ChannelUsage",
                                    channels,
                                    Some(format!("0x{channels:04x}")),
                                );
                            }
                            if let Some(bytes) = data.get(6..8) {
                                let delay = f64::from(le16(bytes)) / 100.0;
                                add_tag(
                                    &mut output,
                                    group,
                                    "DelayTime",
                                    delay,
                                    Some(format!("{} s", crate::number::perl(delay))),
                                );
                            }
                        }
                        (Kind::MidiSong, _) => {
                            add_tag(&mut output, group, "MIDISong", Value::Bytes(data), None);
                        }
                        (Kind::Jumbf, _) => {
                            super::jumbf::extract_block(
                                data,
                                block.data.start,
                                &mut documents,
                                &mut output,
                                options,
                            );
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    if frames > 1 {
        add_tag(&mut output, group, "FrameCount", frames, None);
    }
    if duration != 0 {
        let time = duration as f64 / 100.0;
        add_tag(
            &mut output,
            group,
            "Duration",
            Value::Float(time),
            Some(format!("{time:.2} s")),
        );
    }
    exif::composites(&mut output);
    Ok(output)
}

fn extension(kind: Kind, data: &[u8]) -> Result<Vec<u8>, Error> {
    if data.is_empty() {
        return Ok(Vec::new());
    }
    let mut out = match kind {
        Kind::Comment => b"\x21\xfe".to_vec(),
        Kind::Xmp => b"\x21\xff\x0bXMP DataXMP".to_vec(),
        Kind::Icc => b"\x21\xff\x0bICCRGBG1012".to_vec(),
        _ => unreachable!(),
    };
    if kind == Kind::Xmp {
        if data.contains(&0) {
            return Err(Error::UnsafeRewrite("GIF XMP packet contains NUL"));
        }
        out.extend(data);
        out.push(1);
        out.extend((0..=255).rev());
    } else {
        for chunk in data.chunks(255) {
            out.push(chunk.len() as u8);
            out.extend(chunk);
        }
    }
    out.push(0);
    Ok(out)
}

fn copy(
    input: &mut (impl Read + Seek),
    output: &mut impl Write,
    span: Range<u64>,
) -> Result<(), Error> {
    input.seek(SeekFrom::Start(span.start))?;
    let size = span.end - span.start;
    if io::copy(&mut input.take(size), output)? != size {
        return Err(Error::InvalidContainer("truncated GIF input"));
    }
    Ok(())
}

pub(crate) fn rewrite(
    input: &mut (impl Read + Seek),
    output: &mut impl Write,
    edits: &[Edit],
    options: &WriteOptions,
) -> Result<WriteReport, Error> {
    let gif = scan(input)?;
    let mut budget = ReadOptions::default().max_metadata_bytes;
    let mut shared = Vec::new();
    let mut shared_positions = Vec::new();
    let mut outcomes = vec![EditOutcome::Absent; edits.len()];
    let mut comment = None;
    let mut remove_jumbf = false;
    let mut remove_text = false;
    let mut clear_comments = false;
    for (index, edit) in edits.iter().enumerate() {
        if edit.is_clear_all() {
            if !edit.keeps_block(crate::KeepBlock::Jumbf)
                && gif.blocks.iter().any(|block| block.kind == Kind::Jumbf)
            {
                outcomes[index] = EditOutcome::Applied;
                remove_jumbf = true;
            }
            if !edit.keeps_block(crate::KeepBlock::GifComment) {
                comment = None;
                clear_comments = true;
                if gif
                    .blocks
                    .iter()
                    .any(|block| matches!(block.kind, Kind::Comment | Kind::Text))
                {
                    outcomes[index] = EditOutcome::Applied;
                    if gif.blocks.iter().any(|block| block.kind == Kind::Text) {
                        remove_text = true;
                    }
                }
            }
            shared.push(edit.clone());
            shared_positions.push(index);
        } else if super::jumbf::removes_all(edit) {
            if gif.blocks.iter().any(|block| block.kind == Kind::Jumbf) {
                outcomes[index] = EditOutcome::Applied;
                remove_jumbf = true;
            }
        } else if let Edit::Set(selector, _) | Edit::Remove(selector) = edit
            && selector
                .group
                .is_none_or(|group| matches!(group, Group::File | Group::Gif))
            && selector.name.eq_ignore_ascii_case("Comment")
        {
            let present = gif.blocks.iter().any(|block| block.kind == Kind::Comment);
            let value = match edit {
                Edit::Set(_, Value::Text(value)) => Some(value.as_bytes()),
                Edit::Set(..) => {
                    return Err(Error::InvalidValue {
                        tag: selector.clone(),
                        reason: "a GIF comment takes a string",
                    });
                }
                _ => None,
            };
            if present || value.is_some() {
                outcomes[index] = EditOutcome::Applied;
                comment = Some(extension(Kind::Comment, value.unwrap_or_default())?);
            }
        } else {
            shared.push(edit.clone());
            shared_positions.push(index);
        }
    }
    let chunks = gif
        .blocks
        .iter()
        .enumerate()
        .filter_map(|(index, block)| block.kind.family().map(|family| (index, family)));
    let repeated_icc = chunks
        .clone()
        .filter(|(_, family)| *family == Family::Icc)
        .nth(1)
        .is_some();
    let (changes, mut report) = blocks::rewrite_repeated(
        &shared,
        &[Family::Xmp, Family::Icc],
        options,
        false,
        xmp::Carrier::Embedded,
        chunks,
        |index, _| payload(input, &gif.blocks[index], &mut budget),
    )?;
    for (index, outcome) in shared_positions.into_iter().zip(report.outcomes) {
        if outcome == EditOutcome::Applied {
            outcomes[index] = outcome;
        }
    }
    report.outcomes = outcomes;
    if !repeated_icc {
        report
            .warnings
            .retain(|warning| warning != crate::icc::DELETED_WARNING);
    }
    if !report.changed() {
        copy(input, output, 0..gif.trailer.end)?;
        return Ok(report);
    }
    let mut added = Vec::new();
    let mut updates = std::collections::BTreeMap::new();
    if let Some(comment) = comment {
        let mut matches = gif
            .blocks
            .iter()
            .enumerate()
            .filter(|(_, block)| block.kind == Kind::Comment)
            .map(|(index, _)| index);
        if let Some(index) = matches.next() {
            updates.insert(index, comment);
            updates.extend(matches.map(|index| (index, Vec::new())));
        } else {
            added.extend(comment);
        }
    } else if clear_comments {
        for (index, block) in gif.blocks.iter().enumerate() {
            if block.kind == Kind::Comment {
                updates.insert(index, Vec::new());
            }
        }
    }
    for (family, index, data) in changes {
        let kind = if family == Family::Xmp {
            Kind::Xmp
        } else {
            Kind::Icc
        };
        let bytes = extension(kind, &data)?;
        if let Some(index) = index {
            updates.insert(index, bytes);
        } else {
            added.extend(bytes);
        }
    }
    // ExifTool repacks existing comments into 255-byte sub-blocks on edits.
    for (index, block) in gif.blocks.iter().enumerate() {
        if block.kind == Kind::Comment
            && !block.data.is_empty()
            && let std::collections::btree_map::Entry::Vacant(entry) = updates.entry(index)
        {
            let bytes = payload(input, block, &mut budget)?;
            entry.insert(extension(Kind::Comment, &bytes)?);
        }
    }
    if !added.is_empty() && gif.screen.starts_with(b"GIF87a") {
        output.write_all(b"GIF89a")?;
        copy(input, output, 6..gif.first)?;
    } else {
        copy(input, output, 0..gif.first)?;
    }
    let mut inserted = false;
    for (index, block) in gif.blocks.into_iter().enumerate() {
        if (remove_jumbf && block.kind == Kind::Jumbf) || (remove_text && block.kind == Kind::Text)
        {
            continue;
        }
        if !inserted && block.kind == Kind::Image {
            output.write_all(&added)?;
            inserted = true;
        }
        if let Some(bytes) = updates.remove(&index) {
            output.write_all(&bytes)?;
        } else {
            copy(input, output, block.span)?;
        }
    }
    if !inserted {
        output.write_all(&added)?;
    }
    copy(input, output, gif.trailer)?;
    Ok(report)
}
