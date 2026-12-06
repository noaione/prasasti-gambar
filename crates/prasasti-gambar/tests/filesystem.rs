use std::fs::{self, File, FileTimes};
use std::io::Write;
use std::time::{Duration, UNIX_EPOCH};

use metagambar::{Group, ReadOptions, TagSelector, read_bytes, read_path};

#[test]
fn path_reads_include_opt_in_filesystem_tags() {
    let jpeg = include_bytes!("../../../sandbox/exiftool-13.64/t/images/GPS.jpg");
    let folder = std::env::temp_dir().join(format!("metagambar-stat-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join("sample.jpg");
    let mut file = File::create(&path).unwrap();
    file.write_all(jpeg).unwrap();
    let fixed = UNIX_EPOCH + Duration::from_secs(1_600_000_000);
    file.set_times(FileTimes::new().set_modified(fixed).set_accessed(fixed))
        .unwrap();
    drop(file);

    let mut options = ReadOptions::default();
    options.filesystem_tags = true;
    let result = read_path(&path, &options).unwrap();
    let selector = TagSelector::qualified(Group::System, "FileName");
    assert_eq!(result.get(&selector).unwrap().display_value(), "sample.jpg");
    let size = TagSelector::qualified(Group::File, "FileSize");
    assert_eq!(
        result.get(&size).unwrap().value().as_u64(),
        Some(jpeg.len() as u64)
    );
    let modified = TagSelector::qualified(Group::System, "FileModifyDate");
    let accessed = TagSelector::qualified(Group::System, "FileAccessDate");
    assert_eq!(
        result.get(&modified).unwrap().value(),
        result.get(&accessed).unwrap().value()
    );
    assert!(
        read_path(&path, &Default::default())
            .unwrap()
            .get(&size)
            .is_none()
    );
    assert!(read_bytes(jpeg, &options).unwrap().get(&size).is_none());
    fs::remove_dir_all(folder).unwrap();
}
