//! Filesystem pseudo-tags available to path-based reads.

use std::borrow::Cow;
use std::ffi::OsString;
use std::fs::{self, File, FileTimes, Metadata as Stat, OpenOptions, Permissions};
use std::io::{self, Seek};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use jiff::{Timestamp, civil::DateTime, tz::TimeZone};

use crate::{
    Edit, EditOutcome, EditPlan, Error, GeolocationDatabase, Group, Metadata, ReadOptions, Tag,
    TagSelector, Value, WriteOptions, WriteReport,
};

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
    time.to_zoned_datetime(zone.clone())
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

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

pub(crate) fn is_pseudo(selector: &TagSelector) -> bool {
    if selector.group == Some(Group::System) {
        return true;
    }
    (selector.group.is_none() || selector.group == Some(Group::File))
        && [
            "FileName",
            "Directory",
            "FileSize",
            "FileModifyDate",
            "FileAccessDate",
            "FileInodeChangeDate",
            "FileCreateDate",
            "FilePermissions",
        ]
        .iter()
        .any(|name| selector.name.eq_ignore_ascii_case(name))
}

/// How `rewrite_path_options` handles backups when replacing an existing file.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub enum BackupPolicy {
    /// Replace without creating a backup (`-overwrite_original`).
    #[default]
    None,
    /// Save the previous destination file as `<path>_original` if one does not already exist.
    Original,
}

/// How `rewrite_path_options` handles an already-existing destination path.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub enum DestinationPolicy {
    /// Replace an existing destination file atomically.
    #[default]
    Overwrite,
    /// Fail with `AlreadyExists` when creating at a distinct destination that already exists.
    CreateOnly,
}

/// How path operations treat symbolic links.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub enum SymlinkPolicy {
    /// Follow symbolic links; in-place rewrites update the resolved target file.
    #[default]
    Follow,
    /// Refuse symbolic links on source or destination.
    Refuse,
}

/// Filesystem publication and safety policy for path-based rewrites.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub struct PathOptions {
    pub preserve_timestamps: bool,
    pub backup: BackupPolicy,
    pub destination: DestinationPolicy,
    pub symlinks: SymlinkPolicy,
}

/// Result for a single path in a batch operation.
#[derive(Debug)]
pub struct BatchItem<T> {
    pub path: PathBuf,
    pub result: Result<T, Error>,
}

/// Rewrites a path using a staged sibling file. FileModifyDate and, on
/// Unix, FilePermissions can be edited alongside embedded metadata.
pub fn rewrite_path(
    source: impl AsRef<Path>,
    destination: impl AsRef<Path>,
    plan: &EditPlan,
    options: &WriteOptions,
    preserve_timestamps: bool,
) -> Result<WriteReport, Error> {
    rewrite_path_options(
        source,
        destination,
        plan,
        options,
        &PathOptions {
            preserve_timestamps,
            ..PathOptions::default()
        },
    )
}

/// Rewrites a path using the supplied filesystem publication policy.
pub fn rewrite_path_options(
    source: impl AsRef<Path>,
    destination: impl AsRef<Path>,
    plan: &EditPlan,
    options: &WriteOptions,
    path_options: &PathOptions,
) -> Result<WriteReport, Error> {
    rewrite_path_with_options(source, destination, options, path_options, |_| {
        Ok(Cow::Borrowed(plan))
    })
}

/// Builds an edit plan from the same open source used for the rewrite.
/// Filesystem attributes are captured before the plan reads the input.
pub fn rewrite_path_with<'a>(
    source: impl AsRef<Path>,
    destination: impl AsRef<Path>,
    options: &WriteOptions,
    preserve_timestamps: bool,
    plan: impl FnOnce(&mut File) -> Result<Cow<'a, EditPlan>, Error>,
) -> Result<WriteReport, Error> {
    rewrite_path_with_options(
        source,
        destination,
        options,
        &PathOptions {
            preserve_timestamps,
            ..PathOptions::default()
        },
        plan,
    )
}

/// Builds an edit plan from the open source and publishes according to `path_options`.
pub fn rewrite_path_with_options<'a>(
    source: impl AsRef<Path>,
    destination: impl AsRef<Path>,
    options: &WriteOptions,
    path_options: &PathOptions,
    plan: impl FnOnce(&mut File) -> Result<Cow<'a, EditPlan>, Error>,
) -> Result<WriteReport, Error> {
    let (source, destination) = (source.as_ref(), destination.as_ref());
    if path_options.symlinks == SymlinkPolicy::Refuse {
        if fs::symlink_metadata(source)?.file_type().is_symlink() {
            return Err(Error::UnsafeRewrite("source is a symbolic link"));
        }
        if destination != source {
            match fs::symlink_metadata(destination) {
                Ok(meta) if meta.file_type().is_symlink() => {
                    return Err(Error::UnsafeRewrite("destination is a symbolic link"));
                }
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
    let in_place = source == destination;
    let resolved_dest: Cow<'_, Path> = if in_place
        && path_options.symlinks == SymlinkPolicy::Follow
        && fs::symlink_metadata(source)?.file_type().is_symlink()
    {
        Cow::Owned(fs::canonicalize(source)?)
    } else {
        Cow::Borrowed(destination)
    };
    let destination = resolved_dest.as_ref();

    if !in_place
        && path_options.destination == DestinationPolicy::CreateOnly
        && fs::symlink_metadata(destination).is_ok()
    {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "destination file already exists",
        )
        .into());
    }

    let mut input = File::open(source)?;
    let stat = input.metadata()?;
    let plan = plan(&mut input)?;
    input.rewind()?;
    let mut outcomes = vec![EditOutcome::Absent; plan.0.len()];
    let mut filtered = EditPlan::default();
    let mut attrs = PathAttributes::default();
    let embedded = if plan.0.iter().filter_map(Edit::selector).any(is_pseudo) {
        for (index, edit) in plan.0.iter().enumerate() {
            if let Some(selector) = edit.selector().filter(|selector| is_pseudo(selector)) {
                attrs.edit(edit, selector, &stat)?;
                outcomes[index] = EditOutcome::Applied;
            } else {
                filtered.push(edit.clone());
            }
        }
        &filtered
    } else {
        &plan
    };
    if in_place && attrs.changed() && embedded.0.is_empty() {
        #[cfg(windows)]
        let input = OpenOptions::new().write(true).open(destination)?;
        attrs.apply(&input, &stat)?;
        return Ok(WriteReport {
            outcomes,
            warnings: Vec::new(),
        });
    }

    let (temporary, mut output) = open_temp_sibling(destination, in_place)?;
    let staged = (|| {
        let warnings = if attrs.changed() && embedded.0.is_empty() {
            io::copy(&mut input, &mut output)?;
            Vec::new()
        } else {
            let report = crate::rewrite(&mut input, &mut output, embedded, options)?;
            for (slot, outcome) in outcomes
                .iter_mut()
                .filter(|slot| **slot == EditOutcome::Absent)
                .zip(report.outcomes)
            {
                *slot = outcome;
            }
            report.warnings
        };
        let report = WriteReport { outcomes, warnings };
        if in_place && !report.changed() {
            return Ok((report, false));
        }
        if path_options.preserve_timestamps {
            output.set_times(file_times(&stat))?;
        }
        if in_place && attrs.permissions.is_none() {
            let permissions = stat.permissions();
            #[cfg(unix)]
            let permissions = {
                use std::os::unix::fs::PermissionsExt;
                Permissions::from_mode(permissions.mode() & 0o777)
            };
            output.set_permissions(permissions)?;
        }
        attrs.apply(&output, &stat)?;
        output.sync_all()?;
        Ok((report, true))
    })();
    drop(output);
    drop(input);
    match staged {
        Ok((report, true)) => {
            if !in_place && path_options.destination == DestinationPolicy::CreateOnly {
                let publish = fs::hard_link(&temporary, destination);
                let _ = fs::remove_file(&temporary);
                publish?;
                return Ok(report);
            }
            if path_options.backup == BackupPolicy::Original
                && report.changed()
                && fs::symlink_metadata(destination).is_ok()
            {
                let backup = original_backup_path(destination);
                if fs::symlink_metadata(&backup).is_err()
                    && let Err(error) = create_backup(destination, &backup)
                {
                    let _ = fs::remove_file(&temporary);
                    return Err(error.into());
                }
            }
            if let Err(error) = fs::rename(&temporary, destination) {
                let _ = fs::remove_file(&temporary);
                return Err(error.into());
            }
            Ok(report)
        }
        other => {
            let _ = fs::remove_file(&temporary);
            other.map(|(report, _)| report)
        }
    }
}

/// Reads metadata for each path in a batch, reusing any configured geolocation database.
pub fn read_batch<I, P>(paths: I, options: &ReadOptions) -> Vec<BatchItem<Metadata>>
where
    I: IntoIterator<Item = P>,
    P: AsRef<Path>,
{
    let db = options
        .geolocation_database
        .as_deref()
        .map(GeolocationDatabase::from_path);
    let mut per_file_options;
    let effective_options = if db.is_some() {
        per_file_options = options.clone();
        per_file_options.geolocation_database = None;
        &per_file_options
    } else {
        options
    };
    paths
        .into_iter()
        .map(|path| {
            let path_buf = path.as_ref().to_path_buf();
            let result = match &db {
                Some(Err(error)) => Err(clone_db_error(error)),
                Some(Ok(database)) => {
                    crate::read_path(&path_buf, effective_options).map(|mut m| {
                        m.enrich_geolocation(database);
                        m
                    })
                }
                None => crate::read_path(&path_buf, effective_options),
            };
            BatchItem {
                path: path_buf,
                result,
            }
        })
        .collect()
}

/// Rewrites metadata for each `(source, destination)` pair in a batch, isolating failures per file.
pub fn rewrite_batch<I, S, D>(
    items: I,
    plan: &EditPlan,
    options: &WriteOptions,
    path_options: &PathOptions,
) -> Vec<BatchItem<WriteReport>>
where
    I: IntoIterator<Item = (S, D)>,
    S: AsRef<Path>,
    D: AsRef<Path>,
{
    rewrite_batch_with(items, options, path_options, |_, _| Ok(Cow::Borrowed(plan)))
}

/// Rewrites metadata for each `(source, destination)` pair using a per-file plan builder.
pub fn rewrite_batch_with<'a, I, S, D>(
    items: I,
    options: &WriteOptions,
    path_options: &PathOptions,
    mut build_plan: impl FnMut(&Path, &mut File) -> Result<Cow<'a, EditPlan>, Error>,
) -> Vec<BatchItem<WriteReport>>
where
    I: IntoIterator<Item = (S, D)>,
    S: AsRef<Path>,
    D: AsRef<Path>,
{
    items
        .into_iter()
        .map(|(source, destination)| {
            let source_path = source.as_ref().to_path_buf();
            let result = rewrite_path_with_options(
                &source_path,
                destination.as_ref(),
                options,
                path_options,
                |file| build_plan(&source_path, file),
            );
            BatchItem {
                path: source_path,
                result,
            }
        })
        .collect()
}

fn clone_db_error(error: &Error) -> Error {
    match error {
        Error::Io(io_err) => Error::Io(io::Error::new(io_err.kind(), io_err.to_string())),
        Error::InvalidContainer(reason) => Error::InvalidContainer(reason),
        _ => Error::InvalidContainer("failed to load Geolocation database"),
    }
}

fn original_backup_path(destination: &Path) -> PathBuf {
    let mut raw: OsString = destination.as_os_str().to_os_string();
    raw.push("_original");
    PathBuf::from(raw)
}

fn create_backup(destination: &Path, backup: &Path) -> io::Result<()> {
    match fs::hard_link(destination, backup) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(_) => {
            fs::copy(destination, backup)?;
            Ok(())
        }
    }
}

#[derive(Default)]
struct PathAttributes {
    modified: Option<SystemTime>,
    permissions: Option<Permissions>,
}

impl PathAttributes {
    fn changed(&self) -> bool {
        self.modified.is_some() || self.permissions.is_some()
    }

    fn edit(&mut self, edit: &Edit, selector: &TagSelector, stat: &Stat) -> Result<(), Error> {
        let invalid = |reason| Error::InvalidValue {
            tag: selector.clone(),
            reason,
        };
        if selector.name.eq_ignore_ascii_case("FileModifyDate") {
            let time = match edit {
                Edit::Set(_, Value::Text(value)) => parse_time(value),
                Edit::AddItems(_, Value::Text(value))
                | Edit::RemoveItems(_, Value::Text(value)) => {
                    let current = Timestamp::try_from(self.modified.unwrap_or(stat.modified()?))
                        .map_err(|_| invalid("filesystem timestamp out of range"))?;
                    let current = local_date(current, &TimeZone::system());
                    let shift = format!(
                        "{}{value}",
                        if matches!(edit, Edit::RemoveItems(..)) {
                            '-'
                        } else {
                            '+'
                        }
                    );
                    let shifted = crate::shift::time(&current, &shift)
                        .map_err(|_| invalid("invalid filesystem timestamp shift"))?;
                    parse_time(&shifted)
                }
                _ => return Err(invalid("expected a date or date shift")),
            };
            let timestamp = time.ok_or_else(|| invalid("invalid filesystem timestamp"))?;
            self.modified = Some(
                SystemTime::try_from(timestamp)
                    .map_err(|_| invalid("invalid filesystem timestamp"))?,
            );
            return Ok(());
        }
        #[cfg(unix)]
        if selector.name.eq_ignore_ascii_case("FilePermissions") {
            use std::os::unix::fs::PermissionsExt;

            let Edit::Set(_, value) = edit else {
                return Err(invalid("expected a permission mode"));
            };
            let mode = match value {
                Value::Text(text) => parse_permissions(text),
                other => other.as_u64().and_then(|mode| u32::try_from(mode).ok()),
            }
            .filter(|mode| *mode <= 0o7777);
            self.permissions = Some(Permissions::from_mode(
                mode.ok_or_else(|| invalid("invalid permission mode"))?,
            ));
            return Ok(());
        }
        Err(Error::UnsupportedTag(selector.clone()))
    }

    fn apply(&self, file: &File, original: &Stat) -> io::Result<()> {
        if let Some(permissions) = &self.permissions {
            file.set_permissions(permissions.clone())?;
        }
        if let Some(modified) = self.modified
            && let Err(error) = file.set_times(FileTimes::new().set_modified(modified))
        {
            if self.permissions.is_some() {
                let _ = file.set_permissions(original.permissions());
            }
            return Err(error);
        }
        Ok(())
    }
}

fn parse_time(value: &str) -> Option<Timestamp> {
    let value = value.trim();
    if value.eq_ignore_ascii_case("now") {
        return Some(Timestamp::now());
    }
    if let Ok(timestamp) = value.parse() {
        return Some(timestamp);
    }
    for format in ["%Y:%m:%d %H:%M:%S%.f%:z", "%Y:%m:%d %H:%M:%S%.f%z"] {
        if let Ok(timestamp) = Timestamp::strptime(format, value) {
            return Some(timestamp);
        }
    }
    let value = DateTime::strptime("%Y:%m:%d %H:%M:%S%.f", value).ok()?;
    Some(
        value
            .to_zoned_datetime(TimeZone::system())
            .ok()?
            .timestamp(),
    )
}

#[cfg(unix)]
fn parse_permissions(value: &str) -> Option<u32> {
    let value = value.trim();
    if let Ok(mode) = u32::from_str_radix(value, 8) {
        return (mode <= 0o177777).then_some(mode & 0o7777);
    }
    let bytes = value.as_bytes();
    let bytes = if bytes.len() == 10 && matches!(bytes[0], b'-' | b'd' | b'l') {
        &bytes[1..]
    } else {
        bytes
    };
    if bytes.len() != 9 {
        return None;
    }
    let mut mode = 0;
    for (&actual, expected) in bytes.iter().zip(b"rwxrwxrwx") {
        mode <<= 1;
        if actual == *expected {
            mode |= 1;
        } else if actual != b'-' {
            return None;
        }
    }
    Some(mode)
}

fn file_times(stat: &Stat) -> FileTimes {
    let mut times = FileTimes::new();
    if let Ok(accessed) = stat.accessed() {
        times = times.set_accessed(accessed);
    }
    if let Ok(modified) = stat.modified() {
        times = times.set_modified(modified);
    }
    times
}

fn open_temp_sibling(destination: &Path, in_place: bool) -> io::Result<(PathBuf, File)> {
    let parent = destination
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let stem = destination
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("output");
    let pid = std::process::id();
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    if in_place {
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
    }
    loop {
        let count = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".{stem}.prasasti-gambar-{pid}-{count}.tmp"));
        match options.open(&candidate) {
            Ok(file) => return Ok((candidate, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
}
