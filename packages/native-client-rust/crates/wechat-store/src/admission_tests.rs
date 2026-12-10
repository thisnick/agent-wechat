use super::*;
use std::cell::Cell;

fn counted() -> Counted {
    Counted::new(Default::default(), crate::Database::Control)
}

fn database(directory: &Path, version: i64) -> PathBuf {
    let _ = wechat_platform::use_current_user_default_owner();
    let directory = fs::canonicalize(directory).unwrap();
    let path = directory.join("store.sqlite");
    private(&path, b"");
    let db = Connection::open(&path).unwrap();
    db.execute_batch(&format!(
        "CREATE TABLE t(value TEXT);INSERT INTO t VALUES('kept');PRAGMA user_version={version};"
    ))
    .unwrap();
    drop(db);
    path
}
fn private(path: &Path, bytes: &[u8]) {
    use std::io::Write;
    wechat_platform::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .unwrap()
        .write_all(bytes)
        .unwrap();
}
fn scratch(directory: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.starts_with(SCRATCH))
        .collect();
    names.sort();
    names
}
/// Opens the database and reports how many times `prepare` ran: once when
/// opened in place, twice when a copy was validated first.
fn open(path: &Path, current: i64) -> Result<usize> {
    let runs = Cell::new(0);
    let (db, ()) = open_prepared(path, &counted(), None, None, current, |db| {
        runs.set(runs.get() + 1);
        db.pragma_update(None, "user_version", current)?;
        Ok(())
    })?;
    let value: String = db.query_row("SELECT value FROM t", [], |r| r.get(0))?;
    assert_eq!(value, "kept");
    Ok(runs.get())
}

#[test]
fn current_database_without_companions_opens_in_place_and_others_are_copied_first() {
    let temp = wechat_platform::private_tempdir("store-admission-").unwrap();
    let path = database(temp.path(), 3);
    // An earlier schema version is migrated on a copy before the original.
    assert_eq!(open(&path, 4).unwrap(), 2);
    // Now current, with nothing to replay: no copy is made.
    assert_eq!(open(&path, 4).unwrap(), 1);
    let settled = || Family::read(&path).unwrap().settled(4).unwrap();
    assert!(settled());
    // A newer schema version than the database carries is not settled.
    assert!(!Family::read(&path).unwrap().settled(5).unwrap());
    // An empty companion holds nothing to replay; one with content does.
    for suffix in ["-journal", "-wal"] {
        let companion = member_path(&path, suffix).unwrap();
        private(&companion, b"");
        assert!(settled());
        private(&companion, b"pending");
        assert!(!settled());
        fs::remove_file(companion).unwrap();
    }
    // A live WAL is copied first; a cleanly closed one is opened in place.
    let db = Connection::open(&path).unwrap();
    db.execute_batch("PRAGMA journal_mode=WAL;INSERT INTO t VALUES('later');")
        .unwrap();
    assert!(!settled());
    drop(db);
    assert!(settled());
    assert_eq!(open(&path, 4).unwrap(), 1);
    assert!(scratch(temp.path()).is_empty());
}

#[test]
fn a_corrupt_current_database_is_refused_in_place_without_being_changed() {
    let temp = wechat_platform::private_tempdir("store-corrupt-").unwrap();
    let path = database(temp.path(), 4);
    let mut bytes = fs::read(&path).unwrap();
    assert!(Family::read(&path).unwrap().settled(4).unwrap());
    // Damage the table's page while leaving the header and version intact.
    let page = bytes.len() - 4096;
    bytes[page..page + 64].fill(0xff);
    private(&path, &bytes);
    assert!(Family::read(&path).unwrap().settled(4).unwrap());
    let error = open_prepared(&path, &counted(), None, None, 4, |_| Ok(()))
        .err()
        .unwrap()
        .to_string();
    assert!(
        error.contains("existing database and companions preserved"),
        "{error}"
    );
    assert_eq!(fs::read(&path).unwrap(), bytes);
    assert!(scratch(temp.path()).is_empty());
}

#[test]
fn copying_again_first_removes_leftovers_even_when_admission_then_fails() {
    let temp = wechat_platform::private_tempdir("store-leftovers-").unwrap();
    let path = database(temp.path(), 4);
    // Stopped before opening the original: only copies of an unchanged family.
    let stale = temp.path().join(format!("{SCRATCH}interrupted"));
    fs::create_dir_all(stale.join("validation")).unwrap();
    fs::write(stale.join("validation/database.sqlite"), b"partial copy").unwrap();
    // Stopped while opening the original: its copy may be the only pre-open state.
    let opening = temp.path().join(format!("{SCRATCH}opening"));
    fs::create_dir_all(opening.join("original")).unwrap();
    fs::write(opening.join("original/database.sqlite"), b"pre-open copy").unwrap();
    fs::write(opening.join(OPENING), b"").unwrap();
    let kept = temp.path().join(format!("{SCRATCH}kept"));
    fs::create_dir_all(&kept).unwrap();
    fs::write(kept.join(RETAINED), b"").unwrap();
    // A log that needs replaying sends the open through the copy path,
    // which then refuses this unrecognized one.
    let wal = member_path(&path, "-wal").unwrap();
    private(&wal, b"pending");
    let error = open(&path, 4).unwrap_err().to_string();
    assert!(error.contains("unrecognized database WAL"), "{error}");
    // A start that keeps failing, such as on a full disk, still frees plain
    // copies. The marked copies and the original files stay.
    assert_eq!(
        scratch(temp.path()),
        [format!("{SCRATCH}kept"), format!("{SCRATCH}opening")]
    );
    assert_eq!(fs::read(&wal).unwrap(), b"pending");

    // The opening marker is written before the original is opened.
    fs::remove_file(&wal).unwrap();
    let runs = Cell::new(0);
    open_prepared(&path, &counted(), None, None, 5, |db| {
        runs.set(runs.get() + 1);
        let marked = scratch(temp.path())
            .iter()
            .filter(|name| temp.path().join(name).join(OPENING).exists())
            .count();
        // The leftover above, plus this admission's own while it opens the original.
        assert_eq!(marked, runs.get());
        db.pragma_update(None, "user_version", 5)?;
        Ok(())
    })
    .unwrap();
    assert_eq!(runs.get(), 2);
    // Only a successful admission removes a copy left while opening.
    assert_eq!(scratch(temp.path()), [format!("{SCRATCH}kept")]);
}

#[test]
fn a_full_disk_names_the_space_the_copies_need_and_keeps_the_cause() {
    use std::io::{Error, ErrorKind};
    let path = Path::new("/data/control.sqlite");
    let hint = space_hint(path, 3 << 20);
    let full = hint(Error::from(ErrorKind::StorageFull).into());
    assert!(full.to_string().contains("about 3 MiB free"), "{full}");
    assert_eq!(
        full.downcast_ref::<Error>().map(Error::kind),
        Some(ErrorKind::StorageFull)
    );
    // A small database still names a nonzero amount.
    let quota = space_hint(path, 10)(Error::from(ErrorKind::QuotaExceeded).into());
    assert!(quota.to_string().contains("about 1 MiB free"), "{quota}");
    // Other failures pass through unchanged.
    let other = hint(anyhow::anyhow!("database family changed during validation"));
    assert_eq!(
        other.to_string(),
        "database family changed during validation"
    );
    let denied = hint(Error::from(ErrorKind::PermissionDenied).into());
    assert_eq!(denied.chain().count(), 1);
}

#[test]
fn leftovers_of_an_interrupted_admission_are_removed_and_a_kept_copy_stays() {
    let temp = wechat_platform::private_tempdir("store-interrupted-").unwrap();
    let path = database(temp.path(), 4);
    let stale = temp.path().join(format!("{SCRATCH}interrupted"));
    fs::create_dir_all(stale.join("original")).unwrap();
    fs::write(stale.join("original/database.sqlite"), b"partial copy").unwrap();
    fs::create_dir_all(stale.join("validation")).unwrap();
    let kept = temp.path().join(format!("{SCRATCH}kept"));
    fs::create_dir_all(kept.join("original")).unwrap();
    fs::write(kept.join("original/database.sqlite"), b"only copy").unwrap();
    fs::write(kept.join(RETAINED), b"").unwrap();
    let other = temp.path().join(".sqlite-recovery-0000");
    fs::create_dir_all(&other).unwrap();
    // A file with the scratch prefix is not a scratch directory.
    fs::write(temp.path().join(format!("{SCRATCH}file")), b"").unwrap();

    // A refused open in place removes nothing.
    assert!(
        open_prepared(&path, &counted(), None, None, 4, |_| -> Result<()> {
            anyhow::bail!("refused")
        })
        .is_err()
    );
    assert_eq!(scratch(temp.path()).len(), 3);

    for current in [4, 5] {
        // Opened in place, then through the copy path after a version bump.
        open(&path, current).unwrap();
        assert_eq!(
            scratch(temp.path()),
            [format!("{SCRATCH}file"), format!("{SCRATCH}kept")]
        );
    }
    assert_eq!(
        fs::read(kept.join("original/database.sqlite")).unwrap(),
        b"only copy"
    );
    assert!(other.is_dir());
}

#[test]
fn inspect_readonly_checks_wal_and_schema_without_modifying_files() {
    let temp = tempfile::tempdir().unwrap();
    let path = database(temp.path(), 4);
    let original_bytes = fs::read(&path).unwrap();

    // Settled current database
    let ok = inspect_readonly(&path, 4);
    assert!(ok.exists);
    assert!(ok.valid_sqlite_header);
    assert_eq!(ok.schema_version, Some(4));
    assert!(ok.settled);
    assert_eq!(
        ok.wal,
        WalInspection::Valid {
            retain_recovery: false
        }
    );

    // Newer schema version than this binary supports
    let newer = inspect_readonly(&path, 3);
    assert_eq!(newer.schema_version, Some(4));
    assert_eq!(newer.supported_schema_version, 3);
    assert!(!newer.settled);

    // #665 / #753 shape: 3-byte zero -shm beside 0-byte -wal is admissible with recovery retention
    let shm = member_path(&path, "-shm").unwrap();
    let wal = member_path(&path, "-wal").unwrap();
    private(&shm, &[0, 0, 0]);
    private(&wal, &[]);
    let shape_665 = inspect_readonly(&path, 4);
    assert!(matches!(
        shape_665.wal,
        WalInspection::Valid {
            retain_recovery: true
        }
    ));
    let shm_member = shape_665
        .members
        .iter()
        .find(|m| m.suffix == "-shm")
        .unwrap();
    assert_eq!(shm_member.bytes, 3);
    assert_eq!(shm_member.header_hex, "000000");

    // Unrecognized 3-byte -shm contents are still refused (byte-for-byte unchanged)
    private(&shm, &[0xde, 0xad, 0xbe]);
    let refused_shm = inspect_readonly(&path, 4);
    assert!(matches!(
        refused_shm.wal,
        WalInspection::Refused { ref reason } if reason.contains("unrecognized database WAL index")
    ));
    let refused_member = refused_shm
        .members
        .iter()
        .find(|m| m.suffix == "-shm")
        .unwrap();
    assert_eq!(refused_member.bytes, 3);
    assert_eq!(refused_member.header_hex, "deadbe");

    // Leftover admission & recovery dirs are counted without being swept
    let leftover = temp.path().join(format!("{SCRATCH}leftover"));
    let recovery = temp.path().join(".sqlite-recovery-abcd");
    fs::create_dir_all(&leftover).unwrap();
    fs::create_dir_all(&recovery).unwrap();
    let with_dirs = inspect_readonly(&path, 4);
    assert_eq!(with_dirs.leftover_admission_dirs, 1);
    assert_eq!(with_dirs.recovery_backup_dirs, 1);

    // Files remain byte-for-byte identical and leftover dirs untouched
    assert_eq!(fs::read(&path).unwrap(), original_bytes);
    assert_eq!(fs::read(&shm).unwrap(), [0xde, 0xad, 0xbe]);
    assert_eq!(fs::read(&wal).unwrap(), b"");
    assert!(leftover.is_dir());
    assert!(recovery.is_dir());
}

#[test]
fn read_accounts_immutable_reads_registry_without_creating_shm() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("store");
    let store = crate::Store::open(&root).unwrap();
    store.create_account("bob").unwrap();
    drop(store);

    let registry = root.join("registry.sqlite");
    let before_bytes = fs::read(&registry).unwrap();
    let shm = member_path(&registry, "-shm").unwrap();
    assert!(!shm.exists());

    let accounts = read_accounts_immutable(&registry).unwrap();
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].id, "bob");
    assert!(!shm.exists(), "immutable read must not create -shm");
    assert_eq!(fs::read(&registry).unwrap(), before_bytes);
}

#[test]
fn sqlite_immutable_uri_handles_special_chars_and_windows_verbatim_paths() {
    assert_eq!(
        normalize_uri_path("/tmp/a?b#c%20/registry.sqlite", false),
        "file:/tmp/a%3Fb%23c%2520/registry.sqlite?immutable=1"
    );
    assert_eq!(
        normalize_uri_path(r"\\?\C:\Users\Demo\registry.sqlite", true),
        "file:/C:/Users/Demo/registry.sqlite?immutable=1"
    );
    assert_eq!(
        normalize_uri_path(r"\\?\UNC\server\share\registry.sqlite", true),
        "file://server/share/registry.sqlite?immutable=1"
    );
}

/// Give a remembered member the file's current timestamps, as if the store's
/// last write and an outside edit had landed in one timestamp tick.
fn same_tick(cache: &mut AdmissionCache, path: &Path, suffix: &'static str) {
    let metadata = fs::metadata(member_path(path, suffix).unwrap()).unwrap();
    let member = cache.get_mut(path).unwrap().0.get_mut(suffix).unwrap();
    member.modified = metadata.modified().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        member.changed = (metadata.ctime(), metadata.ctime_nsec());
    }
}

fn overwrite(path: &Path, offset: u64, byte: u8) {
    use std::io::{Seek, SeekFrom, Write};
    let mut file = fs::OpenOptions::new().write(true).open(path).unwrap();
    file.seek(SeekFrom::Start(offset)).unwrap();
    file.write_all(&[byte]).unwrap();
}

#[test]
fn an_in_place_edit_in_the_same_timestamp_tick_is_noticed() {
    // #1118: an outside edit that keeps the length and lands in the same
    // timestamp tick as the store's last write used to pass as unchanged.
    let temp = wechat_platform::private_tempdir("store-same-tick-").unwrap();
    let path = database(temp.path(), 4);
    let mut cache = AdmissionCache::new();
    remember(&mut cache, &path, None).unwrap();
    let length = fs::metadata(&path).unwrap().len();
    let db = Connection::open(&path).unwrap();
    db.execute_batch("UPDATE t SET value='edit';PRAGMA user_version=3;")
        .unwrap();
    drop(db);
    assert_eq!(
        fs::metadata(&path).unwrap().len(),
        length,
        "the edit keeps the length"
    );
    same_tick(&mut cache, &path, "");
    assert!(!cache[&path].unchanged(&path).unwrap());

    // The WAL header and the wal-index header in -shm count too. The -shm read
    // marks from offset 100 on don't: readers write them.
    let wal = member_path(&path, "-wal").unwrap();
    let shm = member_path(&path, "-shm").unwrap();
    private(&wal, &[0x11; 4096]);
    private(&shm, &[0x11; 32768]);
    for (member, suffix, offset, noticed) in [
        (&wal, "-wal", 16, true),
        (&shm, "-shm", 8, true),
        (&shm, "-shm", 100, false),
    ] {
        remember(&mut cache, &path, None).unwrap();
        overwrite(member, offset, 0x22);
        same_tick(&mut cache, &path, suffix);
        assert_eq!(
            !cache[&path].unchanged(&path).unwrap(),
            noticed,
            "{suffix} at {offset}"
        );
        overwrite(member, offset, 0x11);
    }
}

#[test]
fn remembered_shm_tolerates_timestamp_flush_but_rejects_byte_tamper() {
    use std::io::Write;
    let temp = wechat_platform::private_tempdir("store-shm-digest-").unwrap();
    let path = database(temp.path(), 4);
    let shm = member_path(&path, "-shm").unwrap();
    private(&shm, &[0x11; 32768]);

    let mut cache = AdmissionCache::new();
    remember(&mut cache, &path, None).unwrap();
    let known = cache.get(&path).unwrap();
    assert!(known.unchanged(&path).unwrap());

    // Simulating a delayed OS flush that advances mtime/ctime with identical bytes.
    let future = filetime::FileTime::from_unix_time(2_000_000_000, 0);
    filetime::set_file_mtime(&shm, future).unwrap();
    assert!(known.unchanged(&path).unwrap());

    // Changing a single byte of -shm before offset 100 must be detected immediately.
    let mut f = fs::OpenOptions::new().write(true).open(&shm).unwrap();
    f.write_all(&[0x22]).unwrap();
    drop(f);
    filetime::set_file_mtime(&shm, filetime::FileTime::from_unix_time(2_000_000_001, 0)).unwrap();
    assert!(!known.unchanged(&path).unwrap());

    // Changing nBackfill (offsets 96..100, #807/#814) must also be detected.
    remember(&mut cache, &path, None).unwrap();
    overwrite(&shm, 96, 0x33);
    filetime::set_file_mtime(&shm, filetime::FileTime::from_unix_time(2_000_000_002, 0)).unwrap();
    assert!(!cache[&path].unchanged(&path).unwrap());
}

#[test]
fn shm_read_mark_and_timestamp_updates_do_not_evict_or_copy_validate() {
    let temp = wechat_platform::private_tempdir("store-read-mark-").unwrap();
    let root = temp.path().join("data");
    let store = std::sync::Arc::new(crate::Store::open(&root).unwrap());
    store.create_account("one").unwrap();
    store.put_runtime("one", "k", b"v1").unwrap();
    // Enter WAL mode on both registry.sqlite and control.sqlite.
    drop(store.read_snapshot("one").unwrap());
    store.put_runtime("one", "k", b"v2").unwrap();

    let path = store.root.join("accounts/one/agent/control.sqlite");
    let shm = member_path(&path, "-shm").unwrap();
    assert!(shm.is_file());

    let before = store.counts();
    // Simulate concurrent WAL readers updating read-mark slots (`aReadMark[1..2]`
    // at offsets 104 and 108; `aReadMark[0]` at 100 is reserved as 0 by SQLite)
    // and the OS advancing -shm timestamps on dirty-page flush.
    overwrite(&shm, 104, 0x01);
    overwrite(&shm, 108, 0x02);
    filetime::set_file_mtime(&shm, filetime::FileTime::from_unix_time(2_000_000_010, 0)).unwrap();

    assert_eq!(
        store.runtime("one", "k").unwrap().as_deref(),
        Some(b"v2".as_slice())
    );
    let delta = store.counts().since(&before);
    assert_eq!(
        delta.opens_of(crate::Database::Control),
        0,
        "read-mark update + timestamp flush must not evict or reopen cached control.sqlite: {}",
        delta.describe()
    );
    assert!(scratch(path.parent().unwrap()).is_empty());

    // Concurrent read_snapshot + Store::control rounds with forced -shm mtime
    // advances must only open the intentional read snapshot connections.
    let before_rounds = store.counts();
    let rounds = 8u64;
    for round in 0..rounds {
        let value = format!("r{round}");
        store.put_runtime("one", "k", value.as_bytes()).unwrap();
        let snap = store.read_snapshot("one").unwrap();
        assert_eq!(
            snap.runtime("one", "k").unwrap().as_deref(),
            Some(value.as_bytes())
        );
        filetime::set_file_mtime(
            &shm,
            filetime::FileTime::from_unix_time(2_000_000_100 + round as i64, 0),
        )
        .unwrap();
        assert_eq!(
            store.runtime("one", "k").unwrap().as_deref(),
            Some(value.as_bytes())
        );
        drop(snap);
    }
    let delta_rounds = store.counts().since(&before_rounds);
    assert_eq!(
        delta_rounds.opens_of(crate::Database::Control),
        rounds,
        "expected only the {rounds} read_snapshot opens, no cached-handle evictions: {}",
        delta_rounds.describe()
    );
    assert!(scratch(path.parent().unwrap()).is_empty());
}

#[test]
fn open_prepared_tolerates_shm_timestamp_and_read_mark_updates_during_validation() {
    let temp = wechat_platform::private_tempdir("store-open-prepared-shm-").unwrap();
    let path = database(temp.path(), 4);
    let live = Connection::open(&path).unwrap();
    live.execute_batch(
        "PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0; INSERT INTO t VALUES('in-wal');",
    )
    .unwrap();
    let shm = member_path(&path, "-shm").unwrap();
    assert!(shm.is_file());
    // Close without checkpointing so open_prepared enters the copy-validation path.
    crate::Store::close_without_checkpoint(live);
    assert!(!Family::read(&path).unwrap().settled(4).unwrap());

    // 1. Advancing -shm mtime and modifying read marks (>= 100) during copy
    //    validation must not trigger "database family changed during validation".
    let runs = Cell::new(0usize);
    let (db, ()) = open_prepared(&path, &counted(), None, None, 4, |_| {
        let run = runs.get() + 1;
        runs.set(run);
        if run == 1 {
            overwrite(&shm, 104, 0x07);
            filetime::set_file_mtime(&shm, filetime::FileTime::from_unix_time(2_000_000_020, 0))
                .unwrap();
        }
        Ok(())
    })
    .unwrap();
    assert_eq!(runs.get(), 2);
    crate::Store::close_without_checkpoint(db);

    // 2. Modifying -shm bytes before offset 100 (nBackfill at 96) during copy
    //    validation must still be rejected.
    let runs = Cell::new(0usize);
    let err = open_prepared(&path, &counted(), None, None, 4, |_| {
        let run = runs.get() + 1;
        runs.set(run);
        if run == 1 {
            overwrite(&shm, 96, 0x55);
        }
        Ok(())
    })
    .unwrap_err()
    .to_string();
    assert!(
        err.contains("database family changed during validation"),
        "expected validation-change rejection on nBackfill edit, got: {err}"
    );
}

#[cfg(unix)]
fn fcntl_getlk(file: &File, start: libc::off_t, len: libc::off_t) -> libc::flock {
    use std::os::unix::io::AsRawFd;
    let mut lock: libc::flock = unsafe { std::mem::zeroed() };
    lock.l_type = libc::F_WRLCK as _;
    lock.l_whence = libc::SEEK_SET as _;
    lock.l_start = start;
    lock.l_len = len;
    let rc = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETLK, &mut lock) };
    assert_eq!(rc, 0, "F_GETLK failed: {}", std::io::Error::last_os_error());
    lock
}

#[cfg(unix)]
fn fcntl_try_wrlck(file: &File, start: libc::off_t, len: libc::off_t) -> std::io::Result<()> {
    use std::os::unix::io::AsRawFd;
    let mut lock: libc::flock = unsafe { std::mem::zeroed() };
    lock.l_type = libc::F_WRLCK as _;
    lock.l_whence = libc::SEEK_SET as _;
    lock.l_start = start;
    lock.l_len = len;
    let rc = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETLK, &lock) };
    if rc == 0 {
        lock.l_type = libc::F_UNLCK as _;
        let _ = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETLK, &lock) };
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(unix)]
#[test]
fn wal_second_process_probe_child() {
    use std::os::unix::fs::MetadataExt;
    const UNIX_SHM_DMS: libc::off_t = 128;
    const WAL_READ_LOCK_START: libc::off_t = 123;
    const SHARED_FIRST: libc::off_t = 0x4000_0002;

    let Some(path) = std::env::var_os("AGENT_WECHAT_TEST_WAL_LOCK_PROBE") else {
        return;
    };
    let path = PathBuf::from(path);
    let parent_pid: libc::pid_t = std::env::var("AGENT_WECHAT_TEST_WAL_PARENT_PID")
        .unwrap()
        .parse()
        .unwrap();
    let expect_read_lock = std::env::var("AGENT_WECHAT_TEST_EXPECT_READ_LOCK")
        .ok()
        .as_deref()
        == Some("1");
    let shm = member_path(&path, "-shm").unwrap();
    let shm_before = fs::symlink_metadata(&shm).unwrap();

    // 1. Verify parent's POSIX fcntl locks on -shm (DMS + optional read lock)
    //    and main database (WAL SHARED_LOCK) are intact in the kernel.
    {
        let shm_file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&shm)
            .unwrap();
        let dms = fcntl_getlk(&shm_file, UNIX_SHM_DMS, 1);
        assert_eq!(
            i64::from(dms.l_type),
            i64::from(libc::F_RDLCK),
            "parent lost UNIX_SHM_DMS lock on -shm (got l_type={})",
            dms.l_type
        );
        assert_eq!(dms.l_pid, parent_pid);
        assert!(
            fcntl_try_wrlck(&shm_file, UNIX_SHM_DMS, 1).is_err(),
            "child must not be able to take F_WRLCK on UNIX_SHM_DMS while parent is open"
        );
        if expect_read_lock {
            let read_lock = fcntl_getlk(&shm_file, WAL_READ_LOCK_START, 5);
            assert_eq!(
                i64::from(read_lock.l_type),
                i64::from(libc::F_RDLCK),
                "parent's active read_snapshot lost its WAL_READ_LOCK on -shm"
            );
            assert_eq!(read_lock.l_pid, parent_pid);
        }
        let db_file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        let shared = fcntl_getlk(&db_file, SHARED_FIRST, 510);
        assert_eq!(
            i64::from(shared.l_type),
            i64::from(libc::F_RDLCK),
            "parent lost WAL SHARED_LOCK on main database (got l_type={})",
            shared.l_type
        );
        assert_eq!(shared.l_pid, parent_pid);
    }

    // 2. Open the database from this second process with a normal (non-immutable)
    //    SQLite connection, read from it, and close it. With parent's DMS and
    //    SHARED locks intact, SQLite joins WAL mode without truncating or
    //    unlinking -shm.
    let conn = Connection::open(&path).unwrap();
    if let Ok(expected) = std::env::var("AGENT_WECHAT_TEST_WAL_EXPECT_VALUE") {
        let value: Vec<u8> = conn
            .query_row("SELECT value FROM runtime WHERE key='k'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(value, expected.as_bytes());
    } else {
        let count: i64 = conn
            .query_row("SELECT count(*) FROM sqlite_schema", [], |r| r.get(0))
            .unwrap();
        assert!(count > 0);
    }
    let shm_during = fs::symlink_metadata(&shm).unwrap();
    assert_eq!(shm_during.dev(), shm_before.dev());
    assert_eq!(shm_during.ino(), shm_before.ino());
    assert_eq!(shm_during.len(), shm_before.len());
    conn.close().unwrap();

    let shm_after = fs::symlink_metadata(&shm).unwrap();
    assert_eq!(shm_after.dev(), shm_before.dev());
    assert_eq!(shm_after.ino(), shm_before.ino());
    assert_eq!(shm_after.len(), shm_before.len());
}

#[cfg(unix)]
fn run_wal_second_process_probe(path: &Path, expect_read_lock: bool, expected_value: Option<&str>) {
    let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
    cmd.args([
        "--exact",
        "admission::tests::wal_second_process_probe_child",
        "--nocapture",
    ])
    .env("AGENT_WECHAT_TEST_WAL_LOCK_PROBE", path)
    .env(
        "AGENT_WECHAT_TEST_WAL_PARENT_PID",
        std::process::id().to_string(),
    )
    .env(
        "AGENT_WECHAT_TEST_EXPECT_READ_LOCK",
        if expect_read_lock { "1" } else { "0" },
    );
    if let Some(value) = expected_value {
        cmd.env("AGENT_WECHAT_TEST_WAL_EXPECT_VALUE", value);
    }
    let output = cmd.output().unwrap();
    assert!(
        output.status.success(),
        "second-process WAL lock probe failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(unix)]
#[test]
fn wal_locks_survive_admission_checks_and_second_process_joins_without_truncating_shm() {
    use std::os::unix::fs::MetadataExt;
    let temp = wechat_platform::private_tempdir("store-wal-locks-").unwrap();
    let root = temp.path().join("data");
    let store = std::sync::Arc::new(crate::Store::open(&root).unwrap());
    store.create_account("one").unwrap();
    store.put_runtime("one", "k", b"v1").unwrap();
    // Enter WAL mode, then keep an active read_snapshot while Store::control
    // runs unchanged() + remember().
    drop(store.read_snapshot("one").unwrap());
    store.put_runtime("one", "k", b"v2").unwrap();
    let snap = store.read_snapshot("one").unwrap();
    store.put_runtime("one", "k", b"v3").unwrap();
    assert_eq!(
        store.runtime("one", "k").unwrap().as_deref(),
        Some(b"v3".as_slice())
    );

    let path = store.root.join("accounts/one/agent/control.sqlite");
    let shm = member_path(&path, "-shm").unwrap();
    let shm_before = fs::symlink_metadata(&shm).unwrap();
    assert!(shm_before.len() >= 32768);
    let counts_before = store.counts();

    // Probe 1: both cached Store::control handle and active read_snapshot open.
    run_wal_second_process_probe(&path, true, Some("v3"));
    let shm_after = fs::symlink_metadata(&shm).unwrap();
    assert_eq!(shm_after.dev(), shm_before.dev());
    assert_eq!(shm_after.ino(), shm_before.ino());
    assert_eq!(shm_after.len(), shm_before.len());
    assert_eq!(
        snap.runtime("one", "k").unwrap().as_deref(),
        Some(b"v2".as_slice())
    );
    assert_eq!(
        store.runtime("one", "k").unwrap().as_deref(),
        Some(b"v3".as_slice())
    );
    store.put_runtime("one", "after-probe-1", b"ok").unwrap();
    let delta = store.counts().since(&counts_before);
    assert_eq!(
        delta.opens_of(crate::Database::Control),
        0,
        "second-process WAL read must not evict or reopen cached control.sqlite: {}",
        delta.describe()
    );

    // Probe 2: close the store's cached control handle while `snap` is still
    // alive; closing cached control must not strip `snap`'s POSIX WAL locks.
    {
        let mut admitted = store.admitted.lock().unwrap();
        let mut controls = store.controls.lock().unwrap();
        let cached = controls.remove(&path).unwrap();
        crate::Store::close_cached_control(&path, cached, &mut admitted).unwrap();
    }
    run_wal_second_process_probe(&path, true, Some("v3"));

    // Probe 3: reopen control.sqlite through full open_prepared (probe_writable
    // + copy validation) while `snap` is still active; `snap`'s WAL_READ_LOCK
    // and DMS must survive.
    store.put_runtime("one", "k", b"v4").unwrap();
    run_wal_second_process_probe(&path, true, Some("v4"));
    assert_eq!(
        snap.runtime("one", "k").unwrap().as_deref(),
        Some(b"v2".as_slice())
    );
    drop(snap);

    // Probe 4: steady-state read with no read_snapshot active still holds DMS
    // and SHARED locks.
    assert_eq!(
        store.runtime("one", "after-probe-1").unwrap().as_deref(),
        Some(b"ok".as_slice())
    );
    run_wal_second_process_probe(&path, false, Some("v4"));
}

#[cfg(unix)]
#[test]
fn concurrent_snapshots_and_control_calls_keep_cached_handle_and_wal_locks() {
    use std::os::unix::fs::MetadataExt;
    let temp = wechat_platform::private_tempdir("store-wal-concurrent-").unwrap();
    let root = temp.path().join("data");
    let store = std::sync::Arc::new(crate::Store::open(&root).unwrap());
    store.create_account("one").unwrap();
    store.put_runtime("one", "k", b"v0").unwrap();
    drop(store.read_snapshot("one").unwrap());

    let path = store.root.join("accounts/one/agent/control.sqlite");
    let shm = member_path(&path, "-shm").unwrap();
    let shm_before = fs::symlink_metadata(&shm).unwrap();
    let counts_before = store.counts();

    let reader_threads = 3usize;
    let reader_rounds = 12usize;
    let writer_rounds = 24usize;
    let mut threads = Vec::new();
    for _ in 0..reader_threads {
        let store = store.clone();
        threads.push(std::thread::spawn(move || {
            for _ in 0..reader_rounds {
                let snap = store.read_snapshot("one").unwrap();
                let value = snap.runtime("one", "k").unwrap().unwrap();
                assert!(value.starts_with(b"v"));
                assert!(snap.storage_usage("one").unwrap().file_bytes > 0);
            }
        }));
    }
    {
        let store = store.clone();
        threads.push(std::thread::spawn(move || {
            for i in 1..=writer_rounds {
                let value = format!("v{i}");
                store.put_runtime("one", "k", value.as_bytes()).unwrap();
                assert!(store.runtime("one", "k").unwrap().is_some());
            }
        }));
    }
    for handle in threads {
        handle.join().unwrap();
    }

    let delta = store.counts().since(&counts_before);
    let expected_snapshot_opens = (reader_threads * reader_rounds) as u64;
    assert_eq!(
        delta.opens_of(crate::Database::Control),
        expected_snapshot_opens,
        "expected only the {expected_snapshot_opens} snapshot opens, zero cached-handle evictions: {}",
        delta.describe()
    );
    assert!(scratch(path.parent().unwrap()).is_empty());
    let shm_after = fs::symlink_metadata(&shm).unwrap();
    assert_eq!(shm_after.dev(), shm_before.dev());
    assert_eq!(shm_after.ino(), shm_before.ino());
    run_wal_second_process_probe(&path, false, Some(&format!("v{writer_rounds}")));
}

#[cfg(unix)]
#[test]
fn registry_wal_locks_survive_open_prepared() {
    let temp = wechat_platform::private_tempdir("store-registry-wal-locks-").unwrap();
    let root = temp.path().join("data");
    let store = std::sync::Arc::new(crate::Store::open(&root).unwrap());
    store.create_account("one").unwrap();
    // Switch registry.sqlite to WAL mode and leave an uncheckpointed -wal/-shm
    // behind (as after a crash) so Store::open_existing runs full open_prepared.
    drop(store.read_snapshot("one").unwrap());
    {
        let mut reg = store.db.lock().unwrap();
        let conn = reg.take().unwrap().into_connection();
        crate::Store::close_without_checkpoint(conn);
    }
    drop(store);

    let reopened = crate::Store::open_existing(&root).unwrap();
    assert_eq!(reopened.accounts().unwrap().len(), 1);
    let registry_path = reopened.root.join("registry.sqlite");
    // Ensure registry connection holds WAL DMS lock by reading through it.
    let reg_guard = reopened.registry().unwrap();
    let _: i64 = reg_guard
        .query_row("SELECT count(*) FROM accounts", [], |r| r.get(0))
        .unwrap();
    drop(reg_guard);
    run_wal_second_process_probe(&registry_path, false, None);
}

#[cfg(windows)]
#[test]
fn windows_elevated_wal_companions_are_owned_by_user_and_existing_admin_companions_reclaim() {
    let root = wechat_platform::private_tempdir("store-wal-owner-").unwrap();
    let store = std::sync::Arc::new(crate::Store::open(&root.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    store.put_runtime("one", "k", b"v").unwrap();
    let snap = store.read_snapshot("one").unwrap();
    let registry = root.path().join("data/registry.sqlite");
    let control = root.path().join("data/accounts/one/agent/control.sqlite");
    for db in [&registry, &control] {
        for suffix in ["", "-wal", "-shm"] {
            let member = member_path(db, suffix).unwrap();
            assert!(
                member.exists(),
                "expected {} to exist while WAL snapshot is active",
                member.display()
            );
            assert!(
                wechat_platform::private_path(&member).unwrap(),
                "expected {} to be owned by current user",
                member.display()
            );
        }
    }
    drop(snap);
    drop(store);

    if !wechat_platform::is_elevated().unwrap() {
        return;
    }

    // Create a WAL database with uncheckpointed committed frames preserved on disk.
    let dir = wechat_platform::private_tempdir("store-reclaim-").unwrap();
    let db_path = database(dir.path(), 4);
    let live = Connection::open(&db_path).unwrap();
    live.execute_batch(
        "PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0; INSERT INTO t VALUES('from-wal');",
    )
    .unwrap();
    let live_wal = member_path(&db_path, "-wal").unwrap();
    let live_shm = member_path(&db_path, "-shm").unwrap();
    let wal_bytes = fs::read(&live_wal).unwrap();
    let shm_bytes = fs::read(&live_shm).unwrap();
    let main_bytes = fs::read(&db_path).unwrap();
    drop(live);

    // Recreate a pre-fix crashed WAL family whose -wal/-shm are owned by BUILTIN\Administrators
    // while keeping the inherited private {SYSTEM, CurrentUser} DACL.
    let frozen_dir = wechat_platform::private_tempdir("store-frozen-").unwrap();
    let frozen = frozen_dir.path().join("store.sqlite");
    private(&frozen, &main_bytes);
    let frozen_wal = member_path(&frozen, "-wal").unwrap();
    let frozen_shm = member_path(&frozen, "-shm").unwrap();
    private(&frozen_wal, &wal_bytes);
    private(&frozen_shm, &shm_bytes);

    for companion in [&frozen_wal, &frozen_shm] {
        let status = std::process::Command::new("icacls.exe")
            .arg(companion)
            .args(["/setowner", "*S-1-5-32-544"])
            .status()
            .unwrap();
        assert!(status.success(), "icacls /setowner failed");
        assert!(!wechat_platform::private_path(companion).unwrap());
        assert!(wechat_platform::is_admin_owned_private_path(companion).unwrap());
    }

    // Read-only inspection detects admin_owned_private without mutating owners.
    let inspection = inspect_readonly(&frozen, 4);
    for suffix in ["-wal", "-shm"] {
        let m = inspection
            .members
            .iter()
            .find(|m| m.suffix == suffix)
            .unwrap();
        assert!(!m.private);
        assert!(m.admin_owned_private);
    }
    assert!(!wechat_platform::private_path(&frozen_wal).unwrap());

    // Startup admission reclaims ownership back to the current user and replays the WAL.
    let (db, ()) = open_prepared(&frozen, &counted(), None, None, 4, |_| Ok(())).unwrap();
    let values: Vec<String> = db
        .prepare("SELECT value FROM t ORDER BY rowid")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(values, vec!["kept", "from-wal"]);
    drop(db);

    // Broad-ACL companion owned by BUILTIN\Administrators must STILL be refused.
    let bad_wal = member_path(&frozen, "-wal").unwrap();
    private(&bad_wal, &[]);
    let status = std::process::Command::new("icacls.exe")
        .arg(&bad_wal)
        .args(["/setowner", "*S-1-5-32-544"])
        .status()
        .unwrap();
    assert!(status.success());
    let status = std::process::Command::new("icacls.exe")
        .arg(&bad_wal)
        .args(["/grant", "*S-1-1-0:R"])
        .status()
        .unwrap();
    assert!(status.success());
    let err = open_prepared(&frozen, &counted(), None, None, 4, |_| Ok(()))
        .err()
        .unwrap()
        .to_string();
    assert!(
        err.contains("database family must be private and stable"),
        "{err}"
    );
}
