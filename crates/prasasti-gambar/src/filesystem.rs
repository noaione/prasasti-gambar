//! Filesystem pseudo-tags available to path-based reads.

use std::fs::Metadata as Stat;
use std::path::Path;
use std::time::SystemTime;

use jiff::{Timestamp, tz::TimeZone};

use crate::{Group, Metadata, Tag, Value};

pub(crate) fn add_tags(metadata: &mut Metadata, path: &Path, stat: &Stat) {
    let mut tags = Vec::new();
    if let Some(name) = path.file_name() {
        tags.push(tag("FileName", name.to_string_lossy().as_ref()));
    }
    let directory = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    tags.push(tag("Directory", directory.to_string_lossy().as_ref()));
    let mut size = tag("FileSize", Value::Unsigned(stat.len()));
    size.display = Some(file_size(stat.len()));
    tags.push(size);
    let zone = TimeZone::system();
    if let Ok(time) = stat.modified() {
        date(&mut tags, "FileModifyDate", time, &zone);
    }
    if let Ok(time) = stat.accessed() {
        date(&mut tags, "FileAccessDate", time, &zone);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;

        if let Ok(time) = Timestamp::from_second(stat.ctime()) {
            tags.push(tag("FileInodeChangeDate", local_date(time, &zone)));
        }
        let mode = stat.mode();
        let first = match mode & 0o170000 {
            0o010000 => 'p',
            0o020000 => 'c',
            0o040000 => 'd',
            0o060000 => 'b',
            0o120000 => 'l',
            0o140000 => 's',
            _ => '-',
        };
        let display: String = std::iter::once(first)
            .chain("rwxrwxrwx".chars().enumerate().map(|(index, action)| {
                if mode & (1 << (8 - index)) == 0 {
                    '-'
                } else {
                    action
                }
            }))
            .collect();
        let mut permissions = tag("FilePermissions", format!("{mode:03o}"));
        permissions.display = Some(display);
        tags.push(permissions);
    }
    #[cfg(windows)]
    if let Ok(time) = stat.created() {
        date(&mut tags, "FileCreateDate", time, &zone);
    }
    metadata.tags.splice(..0, tags);
}

fn date(tags: &mut Vec<Tag>, name: &str, time: SystemTime, zone: &TimeZone) {
    if let Ok(time) = Timestamp::try_from(time) {
        tags.push(tag(name, local_date(time, zone)));
    }
}

fn local_date(time: Timestamp, zone: &TimeZone) -> String {
    time.to_zoned(zone.clone())
        .strftime("%Y:%m:%d %H:%M:%S%:z")
        .to_string()
}

fn tag(name: &str, value: impl Into<Value>) -> Tag {
    Tag::new(Group::System, name, value.into())
}

fn file_size(size: u64) -> String {
    if size < 2_000 {
        return format!("{size} bytes");
    }
    let (unit, divisor) = if size < 2_000_000 {
        ("kB", 1_000)
    } else if size < 2_000_000_000 {
        ("MB", 1_000_000)
    } else {
        ("GB", 1_000_000_000)
    };
    let precision = usize::from(size < divisor * 10);
    format!("{:.*} {unit}", precision, size as f64 / divisor as f64)
}
