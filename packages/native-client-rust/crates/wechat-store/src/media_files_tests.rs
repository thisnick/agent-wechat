use super::*;

#[test]
fn files_round_trip_and_only_unreferenced_ones_are_swept() {
    let _ = wechat_platform::use_current_user_default_owner();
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
fn symlink_media_directory_allows_private_reads_without_repair_and_refuses_writes_and_cleanup() {
    use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
    let temp = tempfile::tempdir().unwrap();

    // Existing folder on another path with both a cached 0600 file and an open 0644 file.
    let outside = temp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    let private_payload = "0123456789abcdef0123456789abcdef.bin";
    let open_payload = "fedcba9876543210fedcba9876543210.bin";
    fs::write(outside.join(private_payload), b"cached-private").unwrap();
    fs::set_permissions(
        outside.join(private_payload),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    fs::write(outside.join(open_payload), b"cached-open").unwrap();
    fs::set_permissions(
        outside.join(open_payload),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    fs::set_permissions(&outside, fs::Permissions::from_mode(0o755)).unwrap();

    let directory = temp.path().join("media");
    symlink(&outside, &directory).unwrap();

    // Cached 0600 file remains readable through the symlink, matching main.
    assert!(present(&directory, private_payload).unwrap());
    assert_eq!(
        read(&directory, private_payload).unwrap(),
        b"cached-private"
    );

    // Open 0644 file through the symlink is refused and its mode stays untouched (no repair).
    let open_err = read(&directory, open_payload).unwrap_err();
    assert!(codes::MEDIA_STORAGE_UNSAFE.is(&open_err), "{open_err:#}");
    assert_eq!(
        fs::symlink_metadata(outside.join(open_payload))
            .unwrap()
            .mode()
            & 0o777,
        0o644
    );

    // A symlink at the leaf inside a symlinked media folder is still refused.
    let leaf_target = temp.path().join("leaf-target.bin");
    fs::write(&leaf_target, b"leaf").unwrap();
    fs::set_permissions(&leaf_target, fs::Permissions::from_mode(0o600)).unwrap();
    let leaf_link = "11111111111111111111111111111111.bin";
    symlink(&leaf_target, outside.join(leaf_link)).unwrap();
    assert!(!present(&directory, leaf_link).unwrap());
    let leaf_err = read(&directory, leaf_link).unwrap_err();
    assert!(codes::MEDIA_STORAGE_UNSAFE.is(&leaf_err), "{leaf_err:#}");

    // Writes, sweep, counts, and remove all refuse the symlink and leave targets untouched.
    let error = write(&directory, b"sealed").unwrap_err();
    assert!(codes::MEDIA_STORAGE_UNSAFE.is(&error), "{error:#}");
    let sweep_err = sweep(&directory, &BTreeSet::new()).unwrap_err();
    assert!(codes::MEDIA_STORAGE_UNSAFE.is(&sweep_err), "{sweep_err:#}");
    let count_err = count_ours(&directory).unwrap_err();
    assert!(codes::MEDIA_STORAGE_UNSAFE.is(&count_err), "{count_err:#}");
    let sweepable_err = count_sweepable(&directory, &BTreeSet::new()).unwrap_err();
    assert!(
        codes::MEDIA_STORAGE_UNSAFE.is(&sweepable_err),
        "{sweepable_err:#}"
    );
    remove(&directory, private_payload);
    assert_eq!(
        fs::symlink_metadata(&outside).unwrap().mode() & 0o777,
        0o755
    );
    assert_eq!(
        fs::read(outside.join(private_payload)).unwrap(),
        b"cached-private"
    );

    // Symlink with a trailing separator pointing to an owned 0700 directory:
    // writes and permission repair are still refused; already-private reads work.
    let private_target = temp.path().join("private-target");
    wechat_platform::private_dir(&private_target).unwrap();
    fs::write(private_target.join(open_payload), b"open-in-private").unwrap();
    fs::set_permissions(
        private_target.join(open_payload),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    let private_link = temp.path().join("private-link");
    symlink(&private_target, &private_link).unwrap();
    let trailing = PathBuf::from(format!("{}/", private_link.display()));
    let error = write(&trailing, b"sealed").unwrap_err();
    assert!(codes::MEDIA_STORAGE_UNSAFE.is(&error), "{error:#}");
    let open_err = open(&trailing, open_payload).unwrap_err();
    assert!(codes::MEDIA_STORAGE_UNSAFE.is(&open_err), "{open_err:#}");
    assert_eq!(
        fs::symlink_metadata(private_target.join(open_payload))
            .unwrap()
            .mode()
            & 0o777,
        0o644
    );

    // Dangling symlink: write refused with MEDIA_STORAGE_UNSAFE; read reports MEDIA_NOT_CACHED.
    let dangling = temp.path().join("dangling");
    symlink(temp.path().join("missing-target"), &dangling).unwrap();
    let error = write(&dangling, b"sealed").unwrap_err();
    assert!(codes::MEDIA_STORAGE_UNSAFE.is(&error), "{error:#}");
    let read_err = open(&dangling, private_payload).unwrap_err();
    assert!(codes::MEDIA_NOT_CACHED.is(&read_err), "{read_err:#}");

    // Symlink to a regular file: write and read refused, target untouched.
    let target_file = temp.path().join("target.txt");
    fs::write(&target_file, b"keep").unwrap();
    fs::set_permissions(&target_file, fs::Permissions::from_mode(0o644)).unwrap();
    let file_link = temp.path().join("media-file-link");
    symlink(&target_file, &file_link).unwrap();
    let error = write(&file_link, b"sealed").unwrap_err();
    assert!(codes::MEDIA_STORAGE_UNSAFE.is(&error), "{error:#}");
    let read_err = open(&file_link, private_payload).unwrap_err();
    assert!(codes::MEDIA_STORAGE_UNSAFE.is(&read_err), "{read_err:#}");
    assert_eq!(fs::read(&target_file).unwrap(), b"keep");
    assert_eq!(
        fs::symlink_metadata(&target_file).unwrap().mode() & 0o777,
        0o644
    );
}

#[test]
fn non_directory_media_path_is_refused_and_untouched() {
    let _ = wechat_platform::use_current_user_default_owner();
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

#[cfg(unix)]
#[test]
fn symlinked_media_dir_does_not_block_retention_deletion_or_account_removal() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().unwrap();
    let store = crate::Store::open(&temp.path().join("data")).unwrap();
    store.create_account("acct").unwrap();
    store
        .create_media_source(
            "acct",
            "u1",
            "a.txt",
            "text/plain",
            4,
            &"a".repeat(64),
            b"data",
        )
        .unwrap();
    let media_dir = store.root.join("accounts/acct/agent/media");
    let moved = temp.path().join("moved-media");
    fs::rename(&media_dir, &moved).unwrap();
    symlink(&moved, &media_dir).unwrap();
    let moved_files_before = fs::read_dir(&moved).unwrap().count();
    assert_eq!(moved_files_before, 1);

    // Reading the existing cached upload still works through the symlink.
    assert_eq!(store.media_source("acct", "u1").unwrap().1, b"data");

    // Deleting the upload removes the database row without failing or unlinking through the symlink.
    assert!(store.delete_media_source("acct", "u1").unwrap());
    assert_eq!(fs::read_dir(&moved).unwrap().count(), 1);

    // Retention completes cleanly without looping or failing.
    let now = crate::unix_seconds();
    let mut after = 0;
    let mut steps = 0;
    loop {
        let step = store
            .retention_step("acct", now + 40 * 86_400, after)
            .unwrap();
        steps += 1;
        assert!(steps < 16, "retention must not loop");
        if !step.more {
            break;
        }
        after = step.runtime_after;
    }

    // Account removal succeeds without touching the symlinked media directory.
    store.put_runtime("acct", "logged-out", b"1").unwrap();
    store.remove_account("acct").unwrap();
    assert_eq!(fs::read_dir(&moved).unwrap().count(), 1);
}

#[cfg(windows)]
#[test]
fn windows_media_directory_and_files_repair_open_acls_and_refuse_links() {
    use std::process::Command;

    let _ = wechat_platform::use_current_user_default_owner();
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

    // Junction at media directory: private cached files stay readable, open-ACL
    // files are refused without repair, and writes/sweep/remove are refused.
    let outside_dir = temp.path().join("outside-dir");
    fs::create_dir(&outside_dir).unwrap();
    grant_everyone_read(&outside_dir, true);
    let private_name = "0123456789abcdef0123456789abcdef.bin";
    let open_name = "fedcba9876543210fedcba9876543210.bin";
    {
        let mut f = wechat_platform::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(outside_dir.join(private_name))
            .unwrap();
        f.write_all(b"cached-private").unwrap();
    }
    fs::write(outside_dir.join(open_name), b"cached-open").unwrap();
    grant_everyone_read(&outside_dir.join(open_name), false);
    assert!(wechat_platform::private_path(&outside_dir.join(private_name)).unwrap());
    assert!(!wechat_platform::private_path(&outside_dir.join(open_name)).unwrap());
    assert!(!wechat_platform::private_path(&outside_dir).unwrap());

    let junction = temp.path().join("media-junction");
    let result = Command::new("cmd.exe")
        .args(["/d", "/c", "mklink", "/J"])
        .arg(&junction)
        .arg(&outside_dir)
        .output()
        .unwrap();
    assert!(result.status.success(), "junction fixture creation failed");

    assert!(present(&junction, private_name).unwrap());
    assert_eq!(read(&junction, private_name).unwrap(), b"cached-private");
    let open_err = read(&junction, open_name).unwrap_err();
    assert!(codes::MEDIA_STORAGE_UNSAFE.is(&open_err), "{open_err:#}");
    assert!(!wechat_platform::private_path(&outside_dir.join(open_name)).unwrap());

    let error = write(&junction, b"sealed").unwrap_err();
    assert!(codes::MEDIA_STORAGE_UNSAFE.is(&error), "{error:#}");
    let sweep_err = sweep(&junction, &BTreeSet::new()).unwrap_err();
    assert!(codes::MEDIA_STORAGE_UNSAFE.is(&sweep_err), "{sweep_err:#}");
    remove(&junction, private_name);
    assert!(!wechat_platform::private_path(&outside_dir).unwrap());
    assert_eq!(
        fs::read(outside_dir.join(private_name)).unwrap(),
        b"cached-private"
    );
    fs::remove_dir(&junction).unwrap();
}
