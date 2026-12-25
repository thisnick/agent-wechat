use super::*;

#[test]
fn files_round_trip_and_only_unreferenced_ones_are_swept() {
    let temp = tempfile::tempdir().unwrap();
    let directory = temp.path().join("media");
    let kept = write(&directory, b"kept").unwrap();
    let orphan = write(&directory, b"orphan").unwrap();
    fs::write(directory.join(".tmp-unfinished"), b"partial").unwrap();
    fs::write(directory.join("notes.txt"), b"not ours").unwrap();
    assert_eq!(read(&directory, &kept).unwrap(), b"kept");
    assert_eq!(
        sweep(&directory, &BTreeSet::from([kept.clone()])).unwrap(),
        2
    );
    assert_eq!(read(&directory, &kept).unwrap(), b"kept");
    assert_eq!(
        read(&directory, &orphan).unwrap_err().to_string(),
        "media_not_cached"
    );
    assert!(directory.join("notes.txt").is_file());
    assert!(!directory.join(".tmp-unfinished").exists());
    assert!(read(&directory, "../control.sqlite").is_err());
    assert_eq!(
        sweep(&temp.path().join("absent"), &BTreeSet::new()).unwrap(),
        0
    );
}

#[cfg(unix)]
#[test]
fn open_media_directory_is_tightened_without_recursing() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let temp = tempfile::tempdir().unwrap();
    let directory = temp.path().join("agent").join("media");
    let nested = directory.join("nested");
    fs::create_dir_all(&nested).unwrap();
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o755)).unwrap();
    fs::set_permissions(&nested, fs::Permissions::from_mode(0o755)).unwrap();
    let name = write(&directory, b"sealed").unwrap();
    assert_eq!(read(&directory, &name).unwrap(), b"sealed");
    assert_eq!(
        fs::symlink_metadata(&directory).unwrap().mode() & 0o777,
        0o700
    );
    assert_eq!(fs::symlink_metadata(&nested).unwrap().mode() & 0o777, 0o755);
}

#[cfg(unix)]
#[test]
fn already_private_media_directory_is_unchanged() {
    use std::os::unix::fs::MetadataExt;
    let temp = tempfile::tempdir().unwrap();
    let directory = temp.path().join("agent").join("media");
    wechat_platform::private_dir(&directory).unwrap();
    let before = fs::symlink_metadata(&directory).unwrap();
    ensure_media_directory(&directory).unwrap();
    let after = fs::symlink_metadata(&directory).unwrap();
    assert_eq!(after.ino(), before.ino());
    assert_eq!(after.mode() & 0o777, 0o700);
    assert_eq!(
        (after.ctime(), after.ctime_nsec()),
        (before.ctime(), before.ctime_nsec())
    );
    assert_eq!(
        (after.mtime(), after.mtime_nsec()),
        (before.mtime(), before.mtime_nsec())
    );
    let name = write(&directory, b"sealed").unwrap();
    assert_eq!(read(&directory, &name).unwrap(), b"sealed");
    assert_eq!(
        fs::symlink_metadata(&directory).unwrap().mode() & 0o777,
        0o700
    );
}

#[cfg(unix)]
#[test]
fn symlink_media_directory_is_refused_and_target_untouched() {
    use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
    let temp = tempfile::tempdir().unwrap();

    // Symlink to an existing open directory: refused across write, read, present,
    // sweep, and remove, leaving target mode and contents untouched.
    let outside = temp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    let outside_payload = "0123456789abcdef0123456789abcdef.bin";
    fs::write(outside.join(outside_payload), b"keep-outside").unwrap();
    fs::set_permissions(&outside, fs::Permissions::from_mode(0o755)).unwrap();
    let directory = temp.path().join("media");
    symlink(&outside, &directory).unwrap();

    let error = write(&directory, b"sealed").unwrap_err();
    assert!(codes::MEDIA_STORAGE_UNSAFE.is(&error), "{error:#}");
    let read_err = open(&directory, outside_payload).unwrap_err();
    assert!(codes::MEDIA_STORAGE_UNSAFE.is(&read_err), "{read_err:#}");
    let present_err = present(&directory, outside_payload).unwrap_err();
    assert!(
        codes::MEDIA_STORAGE_UNSAFE.is(&present_err),
        "{present_err:#}"
    );
    let sweep_err = sweep(&directory, &BTreeSet::new()).unwrap_err();
    assert!(codes::MEDIA_STORAGE_UNSAFE.is(&sweep_err), "{sweep_err:#}");
    remove(&directory, outside_payload);
    assert_eq!(
        fs::symlink_metadata(&outside).unwrap().mode() & 0o777,
        0o755
    );
    assert_eq!(
        fs::read(outside.join(outside_payload)).unwrap(),
        b"keep-outside"
    );

    // Symlink with a trailing separator pointing to an owned 0700 directory is still refused.
    let private_target = temp.path().join("private-target");
    wechat_platform::private_dir(&private_target).unwrap();
    let private_link = temp.path().join("private-link");
    symlink(&private_target, &private_link).unwrap();
    let trailing = PathBuf::from(format!("{}/", private_link.display()));
    let error = write(&trailing, b"sealed").unwrap_err();
    assert!(codes::MEDIA_STORAGE_UNSAFE.is(&error), "{error:#}");
    let read_err = open(&trailing, outside_payload).unwrap_err();
    assert!(codes::MEDIA_STORAGE_UNSAFE.is(&read_err), "{read_err:#}");
    assert_eq!(fs::read_dir(&private_target).unwrap().count(), 0);

    // Dangling symlink: refused with the same code.
    let dangling = temp.path().join("dangling");
    symlink(temp.path().join("missing-target"), &dangling).unwrap();
    let error = write(&dangling, b"sealed").unwrap_err();
    assert!(codes::MEDIA_STORAGE_UNSAFE.is(&error), "{error:#}");

    // Symlink to a regular file: refused, target untouched.
    let target_file = temp.path().join("target.txt");
    fs::write(&target_file, b"keep").unwrap();
    fs::set_permissions(&target_file, fs::Permissions::from_mode(0o644)).unwrap();
    let file_link = temp.path().join("media-file-link");
    symlink(&target_file, &file_link).unwrap();
    let error = write(&file_link, b"sealed").unwrap_err();
    assert!(codes::MEDIA_STORAGE_UNSAFE.is(&error), "{error:#}");
    assert_eq!(fs::read(&target_file).unwrap(), b"keep");
    assert_eq!(
        fs::symlink_metadata(&target_file).unwrap().mode() & 0o777,
        0o644
    );
}

#[test]
fn non_directory_media_path_is_refused_and_untouched() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("media");
    fs::write(&path, b"preserve").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    }
    let error = write(&path, b"sealed").unwrap_err();
    assert!(codes::MEDIA_STORAGE_UNSAFE.is(&error), "{error:#}");
    assert_eq!(fs::read(&path).unwrap(), b"preserve");
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        assert_eq!(fs::symlink_metadata(&path).unwrap().mode() & 0o777, 0o644);
    }
    let sample = "0123456789abcdef0123456789abcdef.bin";
    let read_err = open(&path, sample).unwrap_err();
    assert!(codes::MEDIA_STORAGE_UNSAFE.is(&read_err), "{read_err:#}");
    let present_err = present(&path, sample).unwrap_err();
    assert!(
        codes::MEDIA_STORAGE_UNSAFE.is(&present_err),
        "{present_err:#}"
    );
}

#[cfg(unix)]
#[test]
fn foreign_owned_and_unreadable_open_media_directories_are_refused() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let temp = tempfile::tempdir().unwrap();
    let directory = temp.path().join("agent").join("media");
    fs::create_dir_all(&directory).unwrap();
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o755)).unwrap();

    let owner_uid = fs::symlink_metadata(&directory).unwrap().uid();
    let foreign_expected = owner_uid.wrapping_add(1);
    let error = tighten_media_directory_for_owner(
        &directory,
        std::io::Error::new(std::io::ErrorKind::PermissionDenied, "synthetic"),
        foreign_expected,
    )
    .unwrap_err();
    assert!(codes::MEDIA_STORAGE_UNSAFE.is(&error), "{error:#}");
    assert_eq!(
        fs::symlink_metadata(&directory).unwrap().mode() & 0o777,
        0o755
    );

    let euid = unsafe { libc::geteuid() };
    if let Ok(root_meta) = fs::symlink_metadata(Path::new("/")) {
        if root_meta.is_dir() && root_meta.uid() != euid {
            let error = ensure_media_directory(Path::new("/")).unwrap_err();
            assert!(codes::MEDIA_STORAGE_UNSAFE.is(&error), "{error:#}");
        }
    }

    // When non-root, an owned directory with open group/other bits but no owner
    // read bit (0o055) fails open(O_RDONLY) with EACCES and is refused without
    // path-based chmod.
    if euid != 0 {
        let unreadable = temp.path().join("unreadable-media");
        fs::create_dir(&unreadable).unwrap();
        fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o055)).unwrap();
        let error = write(&unreadable, b"sealed").unwrap_err();
        let mode_after = fs::symlink_metadata(&unreadable).unwrap().mode() & 0o777;
        fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(codes::MEDIA_STORAGE_UNSAFE.is(&error), "{error:#}");
        assert_eq!(mode_after, 0o055);
    }
}

#[cfg(unix)]
#[test]
fn existing_open_media_file_is_tightened_on_read_and_unsafe_files_are_refused() {
    use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
    let temp = tempfile::tempdir().unwrap();
    let directory = temp.path().join("agent").join("media");
    let name = write(&directory, b"sealed").unwrap();
    let path = directory.join(&name);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(read(&directory, &name).unwrap(), b"sealed");
    assert_eq!(fs::symlink_metadata(&path).unwrap().mode() & 0o777, 0o600);

    // Symlink payload file is refused across read and present, leaving target untouched.
    let outside = temp.path().join("outside.bin");
    fs::write(&outside, b"outside").unwrap();
    fs::set_permissions(&outside, fs::Permissions::from_mode(0o644)).unwrap();
    let link_name = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.bin";
    symlink(&outside, directory.join(link_name)).unwrap();
    let error = read(&directory, link_name).unwrap_err();
    assert!(codes::MEDIA_STORAGE_UNSAFE.is(&error), "{error:#}");
    let present_err = present(&directory, link_name).unwrap_err();
    assert!(
        codes::MEDIA_STORAGE_UNSAFE.is(&present_err),
        "{present_err:#}"
    );
    assert_eq!(
        fs::symlink_metadata(&outside).unwrap().mode() & 0o777,
        0o644
    );

    // Hard-linked file with open permissions is refused without chmodding the shared inode.
    let linked_name = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb.bin";
    fs::hard_link(&outside, directory.join(linked_name)).unwrap();
    let error = read(&directory, linked_name).unwrap_err();
    assert!(codes::MEDIA_STORAGE_UNSAFE.is(&error), "{error:#}");
    assert_eq!(
        fs::symlink_metadata(&outside).unwrap().mode() & 0o777,
        0o644
    );

    // Foreign-owned regular file is refused without calling fchmod.
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    let opened = open_media_file_nofollow(&path).unwrap();
    let owner_uid = opened.metadata().unwrap().uid();
    let error = tighten_media_file_for_owner(&opened, owner_uid.wrapping_add(1)).unwrap_err();
    assert!(codes::MEDIA_STORAGE_UNSAFE.is(&error), "{error:#}");
    assert_eq!(fs::symlink_metadata(&path).unwrap().mode() & 0o777, 0o644);
}

#[cfg(windows)]
#[test]
fn windows_media_directory_and_files_repair_open_acls_and_refuse_links() {
    use std::process::Command;

    let grant_everyone_read = |target: &Path, is_dir: bool| {
        let perm = if is_dir {
            "*S-1-1-0:(OI)(CI)(R)"
        } else {
            "*S-1-1-0:(R)"
        };
        let status = Command::new("icacls")
            .arg(target)
            .args(["/grant", perm])
            .status()
            .unwrap();
        assert!(status.success(), "icacls grant failed on {target:?}");
    };

    let temp = tempfile::tempdir().unwrap();
    let directory = temp.path().join("agent").join("media");
    fs::create_dir_all(&directory).unwrap();
    grant_everyone_read(&directory, true);
    assert!(!wechat_platform::private_path(&directory).unwrap());

    let name = write(&directory, b"sealed").unwrap();
    assert!(wechat_platform::private_path(&directory).unwrap());
    assert_eq!(read(&directory, &name).unwrap(), b"sealed");

    // Existing open-ACL regular file is tightened on read.
    let payload_path = directory.join(&name);
    grant_everyone_read(&payload_path, false);
    assert!(!wechat_platform::private_path(&payload_path).unwrap());
    assert_eq!(read(&directory, &name).unwrap(), b"sealed");
    assert!(wechat_platform::private_path(&payload_path).unwrap());

    // Hard-linked open-ACL file is refused without modifying the shared ACL.
    let outside_file = temp.path().join("outside.bin");
    fs::write(&outside_file, b"outside").unwrap();
    grant_everyone_read(&outside_file, false);
    assert!(!wechat_platform::private_path(&outside_file).unwrap());
    let linked_name = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb.bin";
    fs::hard_link(&outside_file, directory.join(linked_name)).unwrap();
    let error = read(&directory, linked_name).unwrap_err();
    assert!(codes::MEDIA_STORAGE_UNSAFE.is(&error), "{error:#}");
    assert!(!wechat_platform::private_path(&outside_file).unwrap());

    // Junction at media directory is refused and target stays untouched.
    let outside_dir = temp.path().join("outside-dir");
    fs::create_dir(&outside_dir).unwrap();
    grant_everyone_read(&outside_dir, true);
    assert!(!wechat_platform::private_path(&outside_dir).unwrap());
    let junction = temp.path().join("media-junction");
    let result = Command::new("cmd.exe")
        .args(["/d", "/c", "mklink", "/J"])
        .arg(&junction)
        .arg(&outside_dir)
        .output()
        .unwrap();
    assert!(result.status.success(), "junction fixture creation failed");
    let error = write(&junction, b"sealed").unwrap_err();
    assert!(codes::MEDIA_STORAGE_UNSAFE.is(&error), "{error:#}");
    assert!(!wechat_platform::private_path(&outside_dir).unwrap());
    assert_eq!(fs::read_dir(&outside_dir).unwrap().count(), 0);
    fs::remove_dir(&junction).unwrap();
}
