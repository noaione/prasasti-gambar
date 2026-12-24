use std::fs::{self, File, FileTimes};
use std::io::Write;
use std::time::{Duration, UNIX_EPOCH};

use prasasti_gambar::{Group, ReadOptions, TagSelector, read_bytes, read_path};

#[test]
fn path_reads_include_opt_in_filesystem_tags() {
    let jpeg = fixture!("../../sandbox/exiftool-13.70/t/images/GPS.jpg");
    let folder = std::env::temp_dir().join(format!("prasasti-gambar-stat-{}", std::process::id()));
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

#[test]
fn modifies_path_timestamp_and_shifts_it_without_replacing_the_file() {
    use prasasti_gambar::{Edit, EditOutcome, EditPlan, WriteOptions, rewrite_path};

    let folder = std::env::temp_dir().join(format!("prasasti-gambar-mtime-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join("plain.bin");
    let bytes = b"Pseudotag-only edits can operate on an unrecognized file";
    fs::write(&path, bytes).unwrap();
    #[cfg(unix)]
    let before = {
        use std::os::unix::fs::MetadataExt;
        fs::metadata(&path).unwrap().ino()
    };
    let modified = TagSelector::qualified(Group::System, "FileModifyDate");
    let edits = EditPlan::from([
        Edit::set(modified.clone(), "2026:01:02 03:04:05+00:00"),
        Edit::add_items(modified, "0:01:00"),
    ]);
    let report = rewrite_path(&path, &path, &edits, &WriteOptions::default(), false).unwrap();
    assert_eq!(
        report.outcomes(),
        [EditOutcome::Applied, EditOutcome::Applied]
    );
    let stat = fs::metadata(&path).unwrap();
    assert_eq!(
        stat.modified().unwrap(),
        UNIX_EPOCH + Duration::from_secs(1_767_323_105)
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        assert_eq!(stat.ino(), before);
    }
    assert_eq!(fs::read(&path).unwrap(), bytes);
    fs::remove_dir_all(folder).unwrap();
}

#[cfg(unix)]
#[test]
fn mixes_permissions_with_embedded_edits_in_one_staged_update() {
    use prasasti_gambar::{Edit, EditOutcome, EditPlan, Error, WriteOptions, rewrite_path};
    use std::os::unix::fs::PermissionsExt;

    let folder = std::env::temp_dir().join(format!("prasasti-gambar-mode-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join("source.jpg");
    let dest = folder.join("output.jpg");
    let jpeg = fixture!("../../sandbox/exiftool-13.70/t/images/GPS.jpg");
    fs::write(&path, jpeg).unwrap();
    let permissions = TagSelector::qualified(Group::System, "FilePermissions");
    let artist = TagSelector::qualified(Group::Ifd0, "Artist");
    let edits = EditPlan::from([
        Edit::set(permissions.clone(), "rw-r-----"),
        Edit::set(artist.clone(), "Filesystem workflow"),
        Edit::remove(TagSelector::qualified(Group::Xmp, "Headline")),
    ]);
    let report = rewrite_path(&path, &dest, &edits, &WriteOptions::default(), false).unwrap();
    assert_eq!(
        report.outcomes(),
        [
            EditOutcome::Applied,
            EditOutcome::Applied,
            EditOutcome::Absent
        ]
    );
    assert_eq!(
        fs::metadata(&dest).unwrap().permissions().mode() & 0o777,
        0o640
    );
    assert_eq!(
        read_path(&dest, &ReadOptions::default())
            .unwrap()
            .get(&artist)
            .unwrap()
            .display_value(),
        "Filesystem workflow"
    );
    assert_eq!(fs::read(&path).unwrap(), jpeg);

    let before = fs::read(&dest).unwrap();
    let edits = EditPlan::from([
        Edit::set(artist, "Discarded"),
        Edit::set(permissions, "not a mode"),
    ]);
    assert!(matches!(
        rewrite_path(&path, &dest, &edits, &WriteOptions::default(), false),
        Err(Error::InvalidValue { .. })
    ));
    assert_eq!(fs::read(&dest).unwrap(), before);

    // "now" is accepted for FileModifyDate, while deletion is refused.
    let now_edits = EditPlan::from([Edit::set(
        TagSelector::qualified(Group::System, "FileModifyDate"),
        "now",
    )]);
    assert!(
        rewrite_path(&dest, &dest, &now_edits, &WriteOptions::default(), false)
            .unwrap()
            .changed()
    );
    let remove_edits = EditPlan::from([Edit::remove(TagSelector::qualified(
        Group::System,
        "FileModifyDate",
    ))]);
    assert!(matches!(
        rewrite_path(&dest, &dest, &remove_edits, &WriteOptions::default(), false),
        Err(Error::InvalidValue { .. })
    ));
    fs::remove_dir_all(folder).unwrap();
}

fn temp_test_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("prasasti-gambar-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn minimal_bmp() -> Vec<u8> {
    let mut bmp = vec![0u8; 58];
    bmp[0..2].copy_from_slice(b"BM");
    bmp[2..6].copy_from_slice(&58u32.to_le_bytes());
    bmp[10..14].copy_from_slice(&54u32.to_le_bytes());
    bmp[14..18].copy_from_slice(&40u32.to_le_bytes());
    bmp[18..22].copy_from_slice(&1i32.to_le_bytes());
    bmp[22..26].copy_from_slice(&1i32.to_le_bytes());
    bmp[26..28].copy_from_slice(&1u16.to_le_bytes());
    bmp[28..30].copy_from_slice(&24u16.to_le_bytes());
    bmp
}

fn synthetic_geo_db() -> Vec<u8> {
    let lat_q =
        (((40.4010 + 90.0) / 180.0 * f64::from(0x10_0000_u32) + 0.5).floor() as u32) & 0x0f_ffff;
    let lon_q =
        (((-3.7072 + 180.0) / 360.0 * f64::from(0x10_0000_u32) + 0.5).floor() as u32) & 0x0f_ffff;
    let packed = (u64::from(lat_q) << 20) | u64::from(lon_q);
    let coord = packed.to_be_bytes();
    let mut out = Vec::new();
    out.extend_from_slice(b"Geolocation1.03\t1\n# synthetic test > 1000\n");
    out.extend_from_slice(&coord[3..8]);
    let code: u32 = (4 << 20) | (3 << 16) | (6 << 12);
    out.extend_from_slice(&code.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    out.push(0);
    out.push(1);
    out.extend_from_slice(b"Acacias\n");
    out.extend_from_slice(b"\0\0\0\0\x01\nESSpain\n");
    out.extend_from_slice(b"\0\0\0\0\x02\nMadrid\n");
    out.extend_from_slice(b"\0\0\0\0\x03\nProvincia de Madrid\n");
    out.extend_from_slice(b"\0\0\0\0\x04\nEurope/Madrid\n");
    out.extend_from_slice(b"\0\0\0\0\x05\nOther\nPPLX Section of Populated Place\n");
    out.extend_from_slice(b"\0\0\0\0\0\n");
    out
}

#[test]
fn backup_and_destination_policies_enforce_safety() {
    use prasasti_gambar::{
        BackupPolicy, DestinationPolicy, Edit, EditPlan, PathOptions, WriteOptions,
        rewrite_path_options,
    };
    use std::io;

    let folder = temp_test_dir("policies");
    let src = folder.join("photo.jpg");
    let backup = folder.join("photo.jpg_original");
    let jpeg = fixture!("../../sandbox/exiftool-13.70/t/images/GPS.jpg");
    fs::write(&src, jpeg).unwrap();

    // Pseudo-only edits in place leave contents alone, so no _original backup is created.
    let mut backup_opts = PathOptions::default();
    backup_opts.backup = BackupPolicy::Original;
    let pseudo_only = EditPlan::from([Edit::set(
        TagSelector::qualified(Group::System, "FileModifyDate"),
        "now",
    )]);
    rewrite_path_options(
        &src,
        &src,
        &pseudo_only,
        &WriteOptions::default(),
        &backup_opts,
    )
    .unwrap();
    assert!(!backup.exists());

    // First embedded edit creates photo.jpg_original; a second embedded edit preserves it.
    let artist = TagSelector::qualified(Group::Ifd0, "Artist");
    let first_edit = EditPlan::from([Edit::set(artist.clone(), "First")]);
    rewrite_path_options(
        &src,
        &src,
        &first_edit,
        &WriteOptions::default(),
        &backup_opts,
    )
    .unwrap();
    assert_eq!(fs::read(&backup).unwrap(), jpeg);

    let second_edit = EditPlan::from([Edit::set(artist.clone(), "Second")]);
    rewrite_path_options(
        &src,
        &src,
        &second_edit,
        &WriteOptions::default(),
        &backup_opts,
    )
    .unwrap();
    assert_eq!(fs::read(&backup).unwrap(), jpeg);
    assert_eq!(
        read_path(&src, &ReadOptions::default())
            .unwrap()
            .get(&artist)
            .unwrap()
            .display_value(),
        "Second"
    );

    // DestinationPolicy::CreateOnly refuses to overwrite an existing destination.
    let existing = folder.join("existing.jpg");
    fs::write(&existing, b"keep me").unwrap();
    let mut create_only = PathOptions::default();
    create_only.destination = DestinationPolicy::CreateOnly;
    let err = rewrite_path_options(
        &src,
        &existing,
        &first_edit,
        &WriteOptions::default(),
        &create_only,
    )
    .unwrap_err();
    assert!(
        matches!(err, prasasti_gambar::Error::Io(ref io_err) if io_err.kind() == io::ErrorKind::AlreadyExists)
    );
    assert_eq!(fs::read(&existing).unwrap(), b"keep me");

    let fresh = folder.join("fresh.jpg");
    rewrite_path_options(
        &src,
        &fresh,
        &first_edit,
        &WriteOptions::default(),
        &create_only,
    )
    .unwrap();
    assert_eq!(
        read_path(&fresh, &ReadOptions::default())
            .unwrap()
            .get(&artist)
            .unwrap()
            .display_value(),
        "First"
    );

    fs::remove_dir_all(folder).unwrap();
}

#[cfg(unix)]
#[test]
fn symlink_policy_follows_or_refuses_symlinks() {
    use prasasti_gambar::{
        Edit, EditPlan, Error, PathOptions, SymlinkPolicy, WriteOptions, rewrite_path_options,
    };

    let folder = temp_test_dir("symlinks");
    let real = folder.join("real.jpg");
    let link = folder.join("link.jpg");
    let out = folder.join("out.jpg");
    let jpeg = fixture!("../../sandbox/exiftool-13.70/t/images/GPS.jpg");
    fs::write(&real, jpeg).unwrap();
    std::os::unix::fs::symlink(&real, &link).unwrap();

    let artist = TagSelector::qualified(Group::Ifd0, "Artist");
    let edits = EditPlan::from([Edit::set(artist.clone(), "Symlink target")]);
    let mut refuse = PathOptions::default();
    refuse.symlinks = SymlinkPolicy::Refuse;
    assert!(matches!(
        rewrite_path_options(&link, &link, &edits, &WriteOptions::default(), &refuse),
        Err(Error::UnsafeRewrite(_))
    ));
    assert!(matches!(
        rewrite_path_options(&real, &link, &edits, &WriteOptions::default(), &refuse),
        Err(Error::UnsafeRewrite(_))
    ));
    assert!(!out.exists());

    // SymlinkPolicy::Follow rewrites the symlink target in place without replacing the symlink.
    let mut follow = PathOptions::default();
    follow.symlinks = SymlinkPolicy::Follow;
    rewrite_path_options(&link, &link, &edits, &WriteOptions::default(), &follow).unwrap();
    assert!(
        fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(
        read_path(&real, &ReadOptions::default())
            .unwrap()
            .get(&artist)
            .unwrap()
            .display_value(),
        "Symlink target"
    );

    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn batch_read_and_rewrite_isolate_failures() {
    use prasasti_gambar::{
        BackupPolicy, Edit, EditPlan, PathOptions, WriteOptions, read_batch, rewrite_batch,
    };

    let folder = temp_test_dir("batch");
    let geo_db = folder.join("Geolocation.dat");
    fs::write(&geo_db, synthetic_geo_db()).unwrap();

    let jpg = folder.join("gps.jpg");
    let bmp = folder.join("read_only.bmp");
    let missing = folder.join("missing.jpg");
    fs::write(
        &jpg,
        fixture!("../../sandbox/exiftool-13.70/t/images/GPS.jpg"),
    )
    .unwrap();
    fs::write(&bmp, minimal_bmp()).unwrap();

    let mut read_opts = ReadOptions::default();
    read_opts.geolocation_database = Some(geo_db);
    let read_results = read_batch([&jpg, &bmp, &missing], &read_opts);
    assert_eq!(read_results.len(), 3);
    let gps_meta = read_results[0].result.as_ref().unwrap();
    assert_eq!(
        gps_meta
            .get(&TagSelector::qualified(Group::ExifTool, "GeolocationCity"))
            .unwrap()
            .display_value(),
        "Acacias"
    );
    assert!(read_results[1].result.is_ok());
    assert!(read_results[2].result.is_err());

    let jpg_out = folder.join("gps_out.jpg");
    let bmp_out = folder.join("bmp_out.bmp");
    let missing_out = folder.join("missing_out.jpg");
    let artist = TagSelector::qualified(Group::Ifd0, "Artist");
    let edits = EditPlan::from([Edit::set(artist.clone(), "Batch Author")]);
    let mut batch_path_opts = PathOptions::default();
    batch_path_opts.backup = BackupPolicy::Original;
    let write_results = rewrite_batch(
        [(&jpg, &jpg_out), (&bmp, &bmp_out), (&missing, &missing_out)],
        &edits,
        &WriteOptions::default(),
        &batch_path_opts,
    );
    assert_eq!(write_results.len(), 3);
    assert!(write_results[0].result.as_ref().unwrap().changed());
    assert!(write_results[1].result.is_err());
    assert!(write_results[2].result.is_err());
    assert_eq!(
        read_path(&jpg_out, &ReadOptions::default())
            .unwrap()
            .get(&artist)
            .unwrap()
            .display_value(),
        "Batch Author"
    );
    // Fresh destination never had pre-existing bytes to back up.
    assert!(!folder.join("gps_out.jpg_original").exists());

    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn rewrites_the_longest_file_name() {
    use prasasti_gambar::{Edit, EditPlan, WriteOptions, rewrite_path};

    let folder = temp_test_dir("long-name");
    // 255 is the usual limit for one name, so the temporary file must not extend it.
    let path = folder.join(format!("{}.jpg", "a".repeat(251)));
    let jpeg = fixture!("../../sandbox/exiftool-13.70/t/images/GPS.jpg");
    fs::write(&path, jpeg).unwrap();

    let edits = EditPlan::from([Edit::set(
        TagSelector::qualified(Group::Ifd0, "Artist"),
        "Long",
    )]);
    let report = rewrite_path(&path, &path, &edits, &WriteOptions::default(), false).unwrap();
    assert!(report.changed());
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);

    fs::remove_dir_all(folder).unwrap();
}
