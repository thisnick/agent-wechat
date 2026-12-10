//! Second-process WAL lock and non-immutable join probe for `wx-dev wal-probe`
//! and `wechat-store` tests (#1209).
use anyhow::{ensure, Context, Result};
use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use std::{fs, path::Path, time::Duration};

/// Summary returned by [`probe_wal_locks`] after checking kernel WAL locks and
/// joining the database from a second process without truncating `-shm`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WalLockProbeReport {
    /// Size of `-shm` in bytes, unchanged before, during, and after the probe.
    pub shm_bytes: u64,
    /// Inode of `-shm` on Unix, `None` on Windows.
    pub shm_inode: Option<u64>,
    /// PID holding SQLite's `UNIX_SHM_DMS` read lock on `-shm` on Unix.
    pub dms_pid: Option<u32>,
    /// PID holding SQLite's `SHARED_LOCK` on the main database on Unix.
    pub shared_pid: Option<u32>,
}

#[cfg(unix)]
fn fcntl_getlk(file: &fs::File, start: libc::off_t, len: libc::off_t) -> Result<libc::flock> {
    use std::os::unix::io::AsRawFd;
    let mut lock: libc::flock = unsafe { std::mem::zeroed() };
    lock.l_type = libc::F_WRLCK as _;
    lock.l_whence = libc::SEEK_SET as _;
    lock.l_start = start;
    lock.l_len = len;
    let rc = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETLK, &mut lock) };
    ensure!(
        rc == 0,
        "F_GETLK failed: {}",
        std::io::Error::last_os_error()
    );
    Ok(lock)
}

#[cfg(unix)]
fn fcntl_try_wrlck(file: &fs::File, start: libc::off_t, len: libc::off_t) -> std::io::Result<()> {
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

/// Probe a live WAL-mode SQLite database from a **separate process**:
///
/// 1. On Unix, verifies via `fcntl(F_GETLK)` and `F_SETLK` that SQLite's
///    `UNIX_SHM_DMS` lock (byte 128 of `-shm`) and main-DB `SHARED_LOCK`
///    (`0x4000_0002`) are held as `F_RDLCK` (matching `expected_pid` if given),
///    and optionally checks `WAL_READ_LOCK(0..4)` (`123..128`).
/// 2. Opens `path` with a normal (non-`immutable`) SQLite connection, executes
///    a read query, verifies `-shm` was not truncated or replaced, closes the
///    connection, and verifies `-shm` stayed intact after close.
///
/// Must be called from a second process (never the process holding the store's
/// own SQLite connections, since `F_GETLK` ignores locks held by the caller's
/// own PID and closing descriptors in the owner process would strip its locks).
pub fn probe_wal_locks(path: &Path, expected_pid: Option<u32>) -> Result<WalLockProbeReport> {
    probe_wal_locks_detailed(path, expected_pid, false, None)
}

pub(crate) fn probe_wal_locks_detailed(
    path: &Path,
    expected_pid: Option<u32>,
    expect_read_lock: bool,
    expected_runtime_value: Option<(&str, &[u8])>,
) -> Result<WalLockProbeReport> {
    ensure!(
        expected_pid != Some(std::process::id()),
        "probe_wal_locks must run in a separate process, not the owner PID"
    );
    let shm = super::member_path(path, "-shm")?;
    let shm_before = fs::symlink_metadata(&shm)
        .with_context(|| format!("expected live -shm at {}", shm.display()))?;
    ensure!(
        shm_before.len() >= 32768,
        "expected -shm >= 32768 bytes before probe, got {} bytes",
        shm_before.len()
    );

    #[cfg(unix)]
    let (dms_pid, shared_pid, shm_inode) = {
        use std::os::unix::fs::MetadataExt;
        const UNIX_SHM_DMS: libc::off_t = 128;
        const WAL_READ_LOCK_START: libc::off_t = 123;
        const SHARED_FIRST: libc::off_t = 0x4000_0002;

        let shm_file = fs::OpenOptions::new().read(true).write(true).open(&shm)?;
        let dms = fcntl_getlk(&shm_file, UNIX_SHM_DMS, 1)?;
        ensure!(
            i64::from(dms.l_type) == i64::from(libc::F_RDLCK),
            "owner lost UNIX_SHM_DMS lock on {} (got l_type={})",
            shm.display(),
            dms.l_type
        );
        if let Some(pid) = expected_pid {
            ensure!(
                i64::from(dms.l_pid) == i64::from(pid),
                "UNIX_SHM_DMS held by pid {}, expected {pid}",
                dms.l_pid
            );
        }
        match fcntl_try_wrlck(&shm_file, UNIX_SHM_DMS, 1) {
            Ok(()) => anyhow::bail!(
                "second process unexpectedly acquired F_WRLCK on UNIX_SHM_DMS for {}",
                shm.display()
            ),
            Err(err)
                if err.kind() == std::io::ErrorKind::WouldBlock
                    || matches!(err.raw_os_error(), Some(libc::EACCES | libc::EAGAIN)) => {}
            Err(err) => {
                return Err(err).with_context(|| {
                    format!("unexpected F_SETLK error probing DMS on {}", shm.display())
                });
            }
        }
        if expect_read_lock {
            let read_lock = fcntl_getlk(&shm_file, WAL_READ_LOCK_START, 5)?;
            ensure!(
                i64::from(read_lock.l_type) == i64::from(libc::F_RDLCK),
                "owner lost WAL_READ_LOCK on {} (got l_type={})",
                shm.display(),
                read_lock.l_type
            );
            if let Some(pid) = expected_pid {
                ensure!(
                    i64::from(read_lock.l_pid) == i64::from(pid),
                    "WAL_READ_LOCK held by pid {}, expected {pid}",
                    read_lock.l_pid
                );
            }
        }
        let db_file = fs::OpenOptions::new().read(true).write(true).open(path)?;
        let shared = fcntl_getlk(&db_file, SHARED_FIRST, 510)?;
        ensure!(
            i64::from(shared.l_type) == i64::from(libc::F_RDLCK),
            "owner lost WAL SHARED_LOCK on {} (got l_type={})",
            path.display(),
            shared.l_type
        );
        if let Some(pid) = expected_pid {
            ensure!(
                i64::from(shared.l_pid) == i64::from(pid),
                "WAL SHARED_LOCK held by pid {}, expected {pid}",
                shared.l_pid
            );
        }
        (
            u32::try_from(dms.l_pid).ok(),
            u32::try_from(shared.l_pid).ok(),
            Some(shm_before.ino()),
        )
    };
    #[cfg(not(unix))]
    let (dms_pid, shared_pid, shm_inode) = {
        let _ = (expected_pid, expect_read_lock);
        (None, None, None)
    };

    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    conn.busy_timeout(Duration::from_secs(5))?;
    if let Some((key, expected)) = expected_runtime_value {
        let value: Vec<u8> =
            conn.query_row("SELECT value FROM runtime WHERE key=?1", [key], |r| {
                r.get(0)
            })?;
        ensure!(
            value == expected,
            "runtime[{key}] mismatch during second-process WAL join"
        );
    } else {
        let count: i64 = conn.query_row("SELECT count(*) FROM sqlite_schema", [], |r| r.get(0))?;
        ensure!(count > 0, "expected non-empty schema on {}", path.display());
    }
    assert_shm_unchanged(&shm, &shm_before, "during")?;
    conn.close().map_err(|(_, error)| error)?;
    assert_shm_unchanged(&shm, &shm_before, "after")?;

    Ok(WalLockProbeReport {
        shm_bytes: shm_before.len(),
        shm_inode,
        dms_pid,
        shared_pid,
    })
}

fn assert_shm_unchanged(shm: &Path, before: &fs::Metadata, phase: &str) -> Result<()> {
    let current = fs::symlink_metadata(shm)
        .with_context(|| format!("-shm disappeared {phase} second-process WAL probe"))?;
    ensure!(
        current.len() == before.len(),
        "-shm length changed {phase} second-process WAL probe ({} -> {})",
        before.len(),
        current.len()
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(
            current.dev() == before.dev() && current.ino() == before.ino(),
            "-shm inode changed {phase} second-process WAL probe ({} -> {})",
            before.ino(),
            current.ino()
        );
    }
    Ok(())
}
