//! SQLite may recover or unlink companions even when schema admission fails.
//! Validate an owned copy before allowing it to open an existing store family.
//!
//! A database that has no journal or WAL to replay and is already on the
//! current schema version is opened in place: neither SQLite nor a migration has
//! anything to change, so the copies would protect nothing. It is still checked
//! for corruption before use.
//!
//! The scratch copies are removed when admission returns. A process that is
//! stopped part-way leaves them behind. Until an admission starts opening the
//! original they are only copies of an unchanged family, so the next admission
//! that copies the database removes them first. Otherwise starts that keep
//! failing for lack of space would never free the space they need. A directory
//! whose admission went on to open the original is marked: its copy may be the
//! only pre-open state, so only a successful admission removes it. One kept on
//! purpose after a failed open is marked as retained and never removed.
use crate::store_counts::Counted;
use anyhow::{ensure, Context, Result};
use rusqlite::{Connection, OpenFlags};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

const SUFFIXES: [&str; 4] = ["", "-wal", "-shm", "-journal"];
const SCRATCH: &str = ".sqlite-admission-";
/// Marks a scratch directory that was kept on purpose as the only pre-open copy.
const RETAINED: &str = "retained";
/// Marks a scratch directory whose admission went on to open the original.
const OPENING: &str = "opening";
#[path = "admission_probe.rs"]
mod probe;
#[path = "admission_wal.rs"]
mod wal;
pub use probe::{probe_wal_locks, WalLockProbeReport};
pub(crate) type AdmissionCache = BTreeMap<PathBuf, Family>;

/// Raw OS descriptor opened on a store database family member, routed through
/// [`open_live_member`] or [`open_live_probe`] so opens and any unsafe close
/// while SQLite holds locks on the same database are counted (#1209).
pub(crate) struct LiveFile {
    file: File,
    track: Option<LiveFileTrack>,
}

struct LiveFileTrack {
    counted: Counted,
    path: PathBuf,
    locks_inode: bool,
}

impl std::ops::Deref for LiveFile {
    type Target = File;
    fn deref(&self) -> &File {
        &self.file
    }
}

impl Drop for LiveFile {
    fn drop(&mut self) {
        if let Some(track) = &self.track {
            if track.locks_inode && track.counted.has_open_connection(&track.path) {
                track.counted.record_raw_fd_close_while_open();
            }
        }
    }
}

/// Single helper for opening a read-only raw descriptor on a store database
/// family member (`""`, `"-wal"`, `"-shm"`, `"-journal"`).
fn open_live_member(
    db_path: &Path,
    suffix: &str,
    name: &Path,
    counted: Option<&Counted>,
) -> std::io::Result<LiveFile> {
    let file = wechat_platform::OpenOptions::new().read(true).open(name)?;
    let track = counted.map(|counted| {
        counted.record_raw_fd_open();
        LiveFileTrack {
            counted: counted.clone(),
            path: db_path.to_owned(),
            locks_inode: cfg!(unix) && matches!(suffix, "" | "-shm"),
        }
    });
    Ok(LiveFile { file, track })
}

/// Single helper for opening a read-write permission probe on a store database
/// before any SQLite connection opens in this process.
fn open_live_probe(path: &Path, counted: Option<&Counted>) -> std::io::Result<LiveFile> {
    let file = wechat_platform::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)?;
    let track = counted.map(|counted| {
        counted.record_raw_fd_open();
        LiveFileTrack {
            counted: counted.clone(),
            path: path.to_owned(),
            locks_inode: cfg!(unix),
        }
    });
    Ok(LiveFile { file, track })
}

#[cfg(unix)]
type PinnedFileMap = BTreeMap<(u64, u64), Vec<Arc<LiveFile>>>;

/// Keeps admission read handles on POSIX-locked SQLite family members (`""` and
/// `"-shm"`) alive until every SQLite connection on that database in this
/// process has closed. Closing any descriptor to an inode drops all POSIX
/// `fcntl` advisory locks the process holds on it, including SQLite's WAL locks
/// (`#1209`). On Windows, locks are per-handle and companions cannot be unlinked
/// while open, so nothing is retained here.
#[derive(Default)]
pub(crate) struct PinnedHandles {
    #[cfg(unix)]
    files: std::sync::Mutex<PinnedFileMap>,
}

#[cfg(unix)]
impl PinnedHandles {
    fn get(&self, key: (u64, u64)) -> Option<Arc<LiveFile>> {
        let guard = self
            .files
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.get(&key).and_then(|files| files.first()).cloned()
    }

    fn insert(&self, key: (u64, u64), file: Arc<LiveFile>) {
        let mut guard = self
            .files
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let entry = guard.entry(key).or_default();
        if !entry.iter().any(|existing| Arc::ptr_eq(existing, &file)) {
            entry.push(file);
        }
    }
}

#[cfg(unix)]
fn pins_suffix(suffix: &str) -> bool {
    matches!(suffix, "" | "-shm")
}

fn member_metadata_private(path: &Path, metadata: &fs::Metadata) -> std::io::Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let _ = path;
        Ok(!metadata.is_symlink()
            && metadata.uid() == unsafe { libc::geteuid() }
            && metadata.mode() & 0o077 == 0)
    }
    #[cfg(windows)]
    {
        let _ = metadata;
        wechat_platform::private_path(path)
    }
}

struct Member {
    file: Arc<LiveFile>,
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
    length: u64,
    modified: SystemTime,
    #[cfg(unix)]
    changed: (i64, i64),
    /// The member's first `HEAD_BYTES`, compared on every check (#1118).
    head: Vec<u8>,
}
/// SQLite changes these leading bytes on every commit, so an outside SQLite
/// edit that keeps a member's length and lands in the same timestamp tick as the
/// store's last write is still noticed: the database header (file change counter at
/// offset 24, schema cookie, `user_version`), the WAL header and first frame
/// header (checkpoint sequence, salts), the wal-index header in `-shm` (change
/// counter, last valid frame, and `nBackfill` at offsets 96..100) and the rollback
/// journal's header (nonce). It stops at offset 100, where the `-shm` read marks
/// begin: readers write those without changing the database, and SQLite's locks
/// follow at offset 120.
///
/// For the main file, `-wal`, and `-journal`, a raw overwrite past these bytes
/// that keeps both the length and the timestamps is not noticed. For `-shm`,
/// `Family::unchanged` compares only presence, privacy, identity, length, and
/// these first 100 bytes (ignoring `-shm` timestamps), so any same-length
/// overwrite of `-shm` at offset 100 or later (including read marks and the
/// wal-index hash tables from offset 136 on) goes unnoticed regardless of
/// timestamps (#1209).
const HEAD_BYTES: usize = 100;
const _: () = assert!(HEAD_BYTES <= 100, "read marks in -shm begin at offset 100");
pub(super) fn read_at(file: &File, buf: &mut [u8], offset: u64) -> std::io::Result<usize> {
    #[cfg(unix)]
    {
        std::os::unix::fs::FileExt::read_at(file, buf, offset)
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::FileExt::seek_read(file, buf, offset)
    }
}
pub(super) fn read_exact_at(
    file: &File,
    mut buf: &mut [u8],
    mut offset: u64,
) -> std::io::Result<()> {
    while !buf.is_empty() {
        match read_at(file, buf, offset) {
            Ok(0) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "unexpected end of database file",
                ));
            }
            Ok(n) => {
                buf = &mut buf[n..];
                offset += n as u64;
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
fn read_head(file: &File) -> Result<Vec<u8>> {
    let mut head = [0; HEAD_BYTES];
    let mut filled = 0;
    while filled < HEAD_BYTES {
        match read_at(file, &mut head[filled..], filled as u64) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Ok(head[..filled].to_vec())
}
pub(crate) struct Family(BTreeMap<&'static str, Member>);
fn member_path(path: &Path, suffix: &str) -> Result<PathBuf> {
    let mut name = path
        .file_name()
        .context("database path needs a filename")?
        .to_os_string();
    name.push(suffix);
    Ok(path.with_file_name(name))
}
impl Family {
    fn read(path: &Path) -> Result<Self> {
        Self::read_with_handles(path, None, None, None)
    }
    fn read_with_handles(
        path: &Path,
        pinned: Option<&PinnedHandles>,
        existing: Option<&Self>,
        counted: Option<&Counted>,
    ) -> Result<Self> {
        let mut members = BTreeMap::new();
        for suffix in SUFFIXES {
            let name = member_path(path, suffix)?;
            let path_meta = match fs::symlink_metadata(&name) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound && !suffix.is_empty() => {
                    continue
                }
                Err(e) => return Err(e.into()),
                Ok(metadata) => {
                    ensure!(
                        metadata.is_file() && !wechat_platform::is_link(&metadata),
                        "database family must contain regular files"
                    );
                    metadata
                }
            };
            #[cfg(unix)]
            let file = {
                use std::os::unix::fs::MetadataExt;
                let key = (path_meta.dev(), path_meta.ino());
                let from_pinned = if pins_suffix(suffix) {
                    pinned.and_then(|handles| handles.get(key))
                } else {
                    None
                };
                let from_existing = if from_pinned.is_none() {
                    existing
                        .and_then(|family| family.0.get(suffix))
                        .filter(|member| (member.dev, member.ino) == key)
                        .map(|member| member.file.clone())
                } else {
                    None
                };
                if let Some(file) = from_pinned.or(from_existing) {
                    if pins_suffix(suffix) {
                        if let Some(handles) = pinned {
                            handles.insert(key, file.clone());
                        }
                    }
                    ensure!(
                        member_metadata_private(&name, &path_meta)?,
                        "database family must be private and stable"
                    );
                    file
                } else {
                    ensure!(
                        member_metadata_private(&name, &path_meta)?,
                        "database family must be private and stable"
                    );
                    let opened = Arc::new(open_live_member(path, suffix, &name, counted)?);
                    let fd_meta = opened.metadata()?;
                    // Pin before checking metadata so an error path never closes
                    // a descriptor to an inode another live connection may lock.
                    if pins_suffix(suffix) {
                        if let Some(handles) = pinned {
                            handles.insert((fd_meta.dev(), fd_meta.ino()), opened.clone());
                        }
                    }
                    ensure!(
                        member_metadata_private(&name, &fd_meta)?
                            && wechat_platform::same_file(&path_meta, &fd_meta),
                        "database family must be private and stable"
                    );
                    opened
                }
            };
            #[cfg(windows)]
            let file = {
                let _ = (pinned, existing, &path_meta);
                let opened = Arc::new(open_live_member(path, suffix, &name, counted)?);
                ensure!(
                    wechat_platform::private_file(&opened)?
                        && wechat_platform::same_path_file(&name, &opened)?,
                    "database family must be private and stable"
                );
                opened
            };
            let metadata = file.metadata()?;
            let head = read_head(&file)?;
            members.insert(
                suffix,
                Member {
                    file,
                    #[cfg(unix)]
                    dev: {
                        use std::os::unix::fs::MetadataExt;
                        metadata.dev()
                    },
                    #[cfg(unix)]
                    ino: {
                        use std::os::unix::fs::MetadataExt;
                        metadata.ino()
                    },
                    length: metadata.len(),
                    modified: metadata.modified()?,
                    #[cfg(unix)]
                    changed: {
                        use std::os::unix::fs::MetadataExt;
                        (metadata.ctime(), metadata.ctime_nsec())
                    },
                    head,
                },
            );
        }
        Ok(Self(members))
    }
    fn pin_into(&self, pinned: Option<&PinnedHandles>) {
        #[cfg(unix)]
        if let Some(handles) = pinned {
            for (suffix, member) in &self.0 {
                if pins_suffix(suffix) {
                    handles.insert((member.dev, member.ino), member.file.clone());
                }
            }
        }
        #[cfg(not(unix))]
        let _ = pinned;
    }
    pub(crate) fn unchanged(&self, path: &Path) -> Result<bool> {
        let mut present = 0usize;
        for suffix in SUFFIXES {
            let name = member_path(path, suffix)?;
            let metadata = match fs::symlink_metadata(&name) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound && !suffix.is_empty() => {
                    if self.0.contains_key(suffix) {
                        return Ok(false);
                    }
                    continue;
                }
                Err(e) => return Err(e.into()),
                Ok(metadata) => metadata,
            };
            ensure!(
                metadata.is_file() && !wechat_platform::is_link(&metadata),
                "database family must contain regular files"
            );
            ensure!(
                member_metadata_private(&name, &metadata)?,
                "database family must be private and stable"
            );
            let Some(before) = self.0.get(suffix) else {
                return Ok(false);
            };
            present += 1;
            let same_identity = {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    metadata.dev() == before.dev && metadata.ino() == before.ino
                }
                #[cfg(windows)]
                {
                    wechat_platform::same_path_file(&name, &before.file)?
                }
            };
            if !same_identity {
                return Ok(false);
            }
            // On Windows, `symlink_metadata` reads cached directory-entry
            // attributes which can lag behind live NTFS FCB metadata captured
            // by `file.metadata()` when remembering the family.
            #[cfg(windows)]
            let metadata = before.file.metadata()?;
            if metadata.len() != before.length {
                return Ok(false);
            }
            if read_head(&before.file)? != before.head {
                return Ok(false);
            }
            if suffix == "-shm" {
                // Readers update `-shm` read marks from offset 100 on without
                // changing the database, and the OS can flush mapped `-shm`
                // timestamps lazily. Identity, length, and the first `HEAD_BYTES`
                // (both wal-index headers plus `nBackfill`) cover every WAL
                // admission invariant without false evictions (#1209).
                continue;
            }
            if metadata.modified()? != before.modified {
                return Ok(false);
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if (metadata.ctime(), metadata.ctime_nsec()) != before.changed {
                    return Ok(false);
                }
            }
        }
        Ok(present == self.0.len())
    }
    fn copy_to(&self, source: &Path, destination: &Path) -> Result<()> {
        let mut buffer = [0u8; 64 * 1024];
        for (suffix, member) in &self.0 {
            let mut output = wechat_platform::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(member_path(destination, suffix)?)?;
            let mut offset = 0u64;
            while offset < member.length {
                let wanted = (member.length - offset).min(buffer.len() as u64) as usize;
                let read = match read_at(&member.file, &mut buffer[..wanted], offset) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e.into()),
                };
                output.write_all(&buffer[..read])?;
                offset += read as u64;
            }
            let mut extra = [0u8; 1];
            let extra_read = loop {
                match read_at(&member.file, &mut extra, member.length) {
                    Ok(n) => break n,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e.into()),
                }
            };
            ensure!(
                offset == member.length && extra_read == 0,
                "database family changed during validation"
            );
            output.sync_all()?;
        }
        ensure!(
            self.unchanged(source)?,
            "database family changed during validation"
        );
        wechat_platform::sync_dir(destination.parent().context("database needs a parent")?)?;
        Ok(())
    }
    fn digest(&self, path: &Path) -> Result<String> {
        let mut hash = Sha256::new();
        let mut buffer = [0; 64 * 1024];
        for (suffix, member) in &self.0 {
            hash.update((suffix.len() as u64).to_be_bytes());
            hash.update(suffix.as_bytes());
            hash.update(member.length.to_be_bytes());
            let mut offset = 0u64;
            while offset < member.length {
                let wanted = (member.length - offset).min(buffer.len() as u64) as usize;
                read_exact_at(&member.file, &mut buffer[..wanted], offset)?;
                hash.update(&buffer[..wanted]);
                offset += wanted as u64;
            }
        }
        ensure!(self.unchanged(path)?, "database recovery family changed");
        Ok(format!("{:x}", hash.finalize()))
    }
}
fn retain_recovery(original: &Path, parent: &Path) -> Result<PathBuf> {
    let path = original.join("database.sqlite");
    let family = Family::read(&path)?;
    let digest = family.digest(&path)?;
    // Release open file handles inside `original` before renaming it: Windows
    // `MoveFileExW` fails with ERROR_ACCESS_DENIED if any child file is open.
    drop(family);
    let destination = parent.join(format!(".sqlite-recovery-{digest}"));
    if destination.try_exists()? {
        ensure!(
            fs::symlink_metadata(&destination)?.is_dir()
                && wechat_platform::private_path(&destination)?,
            "invalid database recovery directory; existing files preserved"
        );
        ensure!(
            Family::read(&destination.join("database.sqlite"))?
                .digest(&destination.join("database.sqlite"))?
                == digest,
            "database recovery backup mismatch; existing files preserved"
        );
    } else {
        wechat_platform::publish_directory(original, &destination)?;
    }
    wechat_platform::sync_dir(parent)?;
    Ok(destination)
}
impl Family {
    /// True when opening this family cannot change it: no journal, WAL or WAL
    /// index holds anything to replay, and the header already carries the
    /// current schema version, so no migration will run.
    fn settled(&self, current: i64) -> Result<bool> {
        if self
            .0
            .iter()
            .any(|(suffix, m)| !suffix.is_empty() && m.length > 0)
        {
            return Ok(false);
        }
        let Some(main) = self.0.get("").filter(|m| m.head.len() >= 100) else {
            return Ok(false);
        };
        let header = &main.head;
        Ok(&header[..16] == b"SQLite format 3\0"
            && i64::from(i32::from_be_bytes(header[60..64].try_into().unwrap())) == current)
    }
}
/// Remove scratch directories that an interrupted admission left beside this
/// database. One kept on purpose carries a marker and is left alone. Before a
/// new copy, one whose admission had started opening the original stays too.
fn sweep_scratch(parent: &Path, before_copy: bool) {
    let Ok(entries) = fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let ours = entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(SCRATCH));
        if ours
            && fs::symlink_metadata(&path)
                .is_ok_and(|m| m.is_dir() && !wechat_platform::is_link(&m))
            && !path.join(RETAINED).exists()
            && !(before_copy && path.join(OPENING).exists())
        {
            let _ = fs::remove_dir_all(&path);
        }
    }
}
fn connect(path: &Path, counted: &Counted) -> Result<Connection> {
    // Never create a missing original after admission, and never follow a final
    // link that appeared between validation and SQLite's own open.
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    counted.for_path(path).attach(&db);
    Ok(db)
}

fn write_scratch_marker(path: &Path) -> std::io::Result<()> {
    wechat_platform::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    Ok(())
}
fn check(db: &Connection) -> Result<()> {
    let mut query = db.prepare("PRAGMA quick_check")?;
    let mut rows = query.query([])?;
    let first = rows
        .next()?
        .context("database integrity check returned no result")?;
    ensure!(
        first.get::<_, String>(0)? == "ok",
        "database integrity check failed"
    );
    ensure!(rows.next()?.is_none(), "database integrity check failed");
    Ok(())
}

/// Restore ownership on Windows SQLite companion files (`-wal`, `-shm`, `-journal`)
/// that an earlier elevated process created with `BUILTIN\Administrators` as owner
/// while inheriting this user's private ACL. Never touches the main database file,
/// non-regular files, links, or files with broader ACLs.
pub(crate) fn reclaim_companions(path: &Path) -> Result<()> {
    if !cfg!(windows) {
        return Ok(());
    }
    if !wechat_platform::private_path(path).unwrap_or(false) {
        return Ok(());
    }
    for suffix in ["-wal", "-shm", "-journal"] {
        let name = member_path(path, suffix)?;
        match fs::symlink_metadata(&name) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
            Ok(meta) if !meta.is_file() || wechat_platform::is_link(&meta) => continue,
            Ok(_) => {}
        }
        match wechat_platform::reclaim_admin_owned_private_file(&name) {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                return Err(e).with_context(|| {
                    format!(
                        "cannot restore owner of database companion {}; existing files preserved",
                        name.display()
                    )
                });
            }
        }
    }
    Ok(())
}

fn probe_writable(
    path: &Path,
    counted: Option<&Counted>,
    preserve_existing_locks: bool,
) -> Result<()> {
    #[cfg(unix)]
    if preserve_existing_locks {
        // Another SQLite connection in this process already holds POSIX fcntl
        // locks on `path`; opening and closing a probe descriptor would drop
        // them. Verify permissions and file type via metadata + faccessat.
        let meta = fs::symlink_metadata(path)
            .context("database must be readable and writable; existing files preserved")?;
        ensure!(
            meta.is_file()
                && !wechat_platform::is_link(&meta)
                && member_metadata_private(path, &meta)?,
            "database must be private and stable"
        );
        let c_path = std::ffi::CString::new(wechat_platform::path_bytes(path))
            .context("database path contains interior NUL byte")?;
        let rc = unsafe {
            libc::faccessat(
                libc::AT_FDCWD,
                c_path.as_ptr(),
                libc::R_OK | libc::W_OK,
                libc::AT_EACCESS,
            )
        };
        if rc != 0 {
            return Err(std::io::Error::last_os_error())
                .context("database must be readable and writable; existing files preserved");
        }
        return Ok(());
    }
    #[cfg(not(unix))]
    let _ = preserve_existing_locks;

    // Permission failures should be rejected before SQLite can recover or clean
    // companions. This check opens a handle without writing any source bytes.
    let permission_probe = open_live_probe(path, counted)
        .context("database must be readable and writable; existing files preserved")?;
    ensure!(
        wechat_platform::private_file(&permission_probe)?
            && wechat_platform::same_path_file(path, &permission_probe)?,
        "database must be private and stable"
    );
    drop(permission_probe);
    Ok(())
}

pub(crate) fn open_prepared<T>(
    path: &Path,
    counted: &Counted,
    cache: Option<&AdmissionCache>,
    pinned: Option<(&PinnedHandles, bool)>,
    current: i64,
    prepare: impl Fn(&mut Connection) -> Result<T>,
) -> Result<(Connection, T)> {
    // Prevent elevated Windows runs from stamping newly created SQLite companions
    // (`-wal`, `-shm`, `-journal`) with BUILTIN\Administrators as owner.
    let default_owner_ok = wechat_platform::use_current_user_default_owner().is_ok();
    let pinned_handles = pinned.map(|(handles, _)| handles);
    let preserve_existing_locks = pinned.is_some_and(|(_, active)| active);
    probe_writable(path, Some(counted), preserve_existing_locks)?;
    if let Some(known) = cache.and_then(|c| c.get(path)) {
        if known.unchanged(path)? {
            known.pin_into(pinned_handles);
            let mut db = connect(path, counted)?;
            let value = prepare(&mut db)?;
            if !default_owner_ok {
                let _ = reclaim_companions(path);
            }
            return Ok((db, value));
        }
    }
    reclaim_companions(path)?;
    let family = Family::read_with_handles(path, pinned_handles, None, Some(counted))?;
    let parent = path.parent().context("database needs a parent")?;
    if family.settled(current)? {
        // Release unpinned handles before SQLite opens and locks the database
        // so dropping `family` after `connect` cannot strip POSIX fcntl locks.
        drop(family);
        let mut db = connect(path, counted)?;
        check(&db).map_err(|error| {
            anyhow::anyhow!(
                "cannot validate {}: {error}; existing database and companions preserved",
                path.display()
            )
        })?;
        let value = prepare(&mut db)?;
        if !default_owner_ok {
            let _ = reclaim_companions(path);
        }
        sweep_scratch(parent, false);
        return Ok((db, value));
    }
    counted.record_validation_copy();
    // Free what interrupted admissions left before making new copies.
    sweep_scratch(parent, true);
    let needed = family
        .0
        .values()
        .map(|member| member.length)
        .sum::<u64>()
        .saturating_mul(2);
    let (scratch, original, probe, retain_unverified) = (|| -> Result<_> {
        let scratch = wechat_platform::private_tempdir_in(parent, SCRATCH)?;
        let original = scratch.path().join("original");
        let validation = scratch.path().join("validation");
        wechat_platform::private_dir(&original)?;
        wechat_platform::private_dir(&validation)?;
        let saved = original.join("database.sqlite");
        family.copy_to(path, &saved)?;
        let copied = Family::read(&saved)?;
        let retain_unverified = wal::validate(&copied).map_err(|error| {
            anyhow::anyhow!(
                "cannot open {}: {error}. Stop the daemon and back up this file with its -wal and -shm files before changing them; see https://thisnick.github.io/agent-wechat/reference/troubleshooting/#starting-the-daemon",
                path.display()
            )
        })?;
        let probe = validation.join("database.sqlite");
        copied.copy_to(&saved, &probe)?;
        wechat_platform::sync_dir(scratch.path())?;
        wechat_platform::sync_dir(parent)?;
        Ok((scratch, original, probe, retain_unverified))
    })()
    .map_err(space_hint(path, needed))?;
    let validate = || -> Result<()> {
        let mut db = connect(&probe, counted)?;
        check(&db)?;
        prepare(&mut db)?;
        check(&db)?;
        db.close().map_err(|(_, error)| error)?;
        Ok(())
    };
    validate().map_err(|error| {
        anyhow::anyhow!(
            "cannot validate {}: {error}; existing database and companions preserved",
            path.display()
        )
    })?;
    ensure!(
        family.unchanged(path)?,
        "database family changed during validation; existing files preserved"
    );
    // Rollback recovery can legitimately change the main file or consume its
    // journal. Keep the pre-open family before permitting that operation; the
    // content-addressed name deduplicates unchanged retries and cold restarts.
    let retained = if retain_unverified {
        Some(retain_recovery(&original, parent)?)
    } else {
        None
    };
    ensure!(
        family.unchanged(path)?,
        "database family changed before admission; existing files preserved"
    );
    // Release unpinned handles before SQLite opens and locks the database; any
    // pinned Unix `""`/`"-shm"` descriptors stay alive in `pinned_handles`.
    drop(family);
    // From here the original can change. If this process stops, the copy above
    // is kept until an admission of this database succeeds.
    write_scratch_marker(&scratch.path().join(OPENING))?;
    wechat_platform::sync_dir(scratch.path())?;
    let opened = (|| -> Result<(Connection, T)> {
        let mut db = connect(path, counted)?;
        let value = prepare(&mut db)?;
        if !default_owner_ok {
            let _ = reclaim_companions(path);
        }
        Ok((db, value))
    })();
    match opened {
        Ok(result) => {
            drop(scratch);
            sweep_scratch(parent, false);
            Ok(result)
        }
        Err(error) => {
            // A successful private validation followed by a source I/O failure
            // is uncertain. Keep the pre-open family for explicit recovery.
            let recovery = match retained {
                Some(path) => path,
                None => match retain_recovery(&original, parent) {
                    Ok(path) => path,
                    Err(_) => {
                        // Best effort: without this marker, the opening marker
                        // still keeps the directory until an admission succeeds.
                        let _ = write_scratch_marker(&scratch.path().join(RETAINED));
                        let recovery = scratch.keep();
                        return Err(error.context(format!("database admission failed; unpublished pre-open recovery family retained at {}",recovery.join("original").display())));
                    }
                },
            };
            Err(error.context(format!(
                "database admission failed; pre-open database family retained at {}",
                recovery.display()
            )))
        }
    }
}

/// Name the space the copies need when the disk or quota ran out. The original
/// error stays the source, so callers still classify it as an I/O failure.
fn space_hint(path: &Path, needed: u64) -> impl Fn(anyhow::Error) -> anyhow::Error + '_ {
    move |error| {
        let full = error
            .chain()
            .filter_map(|cause| cause.downcast_ref::<std::io::Error>())
            .any(|cause| {
                matches!(
                    cause.kind(),
                    std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded
                )
            });
        if !full {
            return error;
        }
        error.context(format!(
            "cannot copy {} for validation: the copies need about {} MiB free beside it; existing database and companions preserved",
            path.display(),
            needed.div_ceil(1 << 20).max(1)
        ))
    }
}

pub(crate) fn remember(
    cache: &mut AdmissionCache,
    path: &Path,
    pinned: Option<&PinnedHandles>,
    counted: Option<&Counted>,
) -> Result<()> {
    // Retained handles establish identity across platforms; bound their number
    // when a daemon serves a large account registry.
    if cache.len() >= 64 && !cache.contains_key(path) {
        cache.pop_first();
    }
    if wechat_platform::use_current_user_default_owner().is_err() {
        reclaim_companions(path)?;
    }
    let family = Family::read_with_handles(path, pinned, cache.get(path), counted)?;
    cache.insert(path.to_owned(), family);
    Ok(())
}

/// Read-only inspection of one file in a SQLite database family (`""`, `"-wal"`, `"-shm"`, `"-journal"`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DatabaseMemberInspection {
    /// File suffix relative to the main database path (`""`, `"-wal"`, `"-shm"`, or `"-journal"`).
    pub suffix: String,
    /// Size of the file in bytes.
    pub bytes: u64,
    /// True when the path is a symlink or reparse point (which daemon startup refuses).
    pub is_link: bool,
    /// True when the path is a regular file.
    pub is_regular_file: bool,
    /// True when the file passes the platform owner-only privacy check.
    pub private: bool,
    /// True on Windows when this regular file has a private user-only ACL
    /// while owned by `BUILTIN\Administrators` (from an elevated run).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub admin_owned_private: bool,
    /// Leading header bytes formatted as lowercase hex (at most 100 bytes, no table rows).
    pub header_hex: String,
    /// Read error if the file metadata or leading bytes could not be read.
    pub read_error: Option<String>,
}

/// Result of running the startup WAL/SHM/journal admission validator read-only.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase", tag = "state")]
pub enum WalInspection {
    /// Accepted by startup admission without keeping a recovery copy.
    Valid {
        /// True when startup admission will retain a `.sqlite-recovery-…` backup before opening.
        retain_recovery: bool,
    },
    /// Refused by startup admission; includes the exact admission error without paths.
    Refused {
        /// Reason reported by startup WAL/SHM/journal admission validation.
        reason: String,
    },
    /// Validation could not run (for example because a member was unreadable or not a regular file).
    Skipped {
        /// Why WAL validation could not run.
        reason: String,
    },
}

/// Complete read-only inspection of a SQLite database family.
///
/// Never opens any file for writing, never invokes SQLite, never takes locks,
/// and never creates or removes files or scratch directories.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DatabaseInspection {
    /// Whether the main database file exists.
    pub exists: bool,
    /// Metadata and leading header bytes for each present file in the family.
    pub members: Vec<DatabaseMemberInspection>,
    /// True when the main file starts with the 16-byte SQLite 3 header magic.
    pub valid_sqlite_header: bool,
    /// SQLite page size parsed from the header, when available.
    pub page_size: Option<u32>,
    /// SQLite file format write version byte (1 = rollback journal, 2 = WAL).
    pub write_version: Option<u8>,
    /// SQLite `user_version` parsed from bytes 60..64 of the main header.
    pub schema_version: Option<i64>,
    /// Maximum schema version supported by this binary for this database role.
    pub supported_schema_version: i64,
    /// True when startup admission can open this database in place without validation copies.
    pub settled: bool,
    /// Approximate free space in bytes needed beside the database when copy validation runs.
    pub copy_validation_bytes: u64,
    /// Startup WAL/SHM/journal admission result from `admission_wal::validate`.
    pub wal: WalInspection,
    /// Count of leftover `.sqlite-admission-*` scratch directories beside this database.
    pub leftover_admission_dirs: usize,
    /// Count of retained `.sqlite-recovery-*` backup directories beside this database.
    pub recovery_backup_dirs: usize,
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Inspect a SQLite database family strictly read-only, reusing startup WAL admission checks.
///
/// Never opens any file for writing, never takes `owner.lock`, never invokes SQLite
/// (so no `-shm` is created or modified), and never creates or removes scratch directories.
#[expect(clippy::too_many_lines)]
pub fn inspect_readonly(path: &Path, supported_schema_version: i64) -> DatabaseInspection {
    let mut members = Vec::new();
    let mut family_map = BTreeMap::new();
    let mut main_header = None;
    let mut exists = false;
    let mut wal_skip_reason: Option<String> = None;

    for suffix in SUFFIXES {
        let Ok(name) = member_path(path, suffix) else {
            wal_skip_reason = Some("database path needs a filename".into());
            break;
        };
        let meta = match fs::symlink_metadata(&name) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                if suffix.is_empty() {
                    exists = true;
                }
                members.push(DatabaseMemberInspection {
                    suffix: suffix.into(),
                    bytes: 0,
                    is_link: false,
                    is_regular_file: false,
                    private: false,
                    admin_owned_private: false,
                    header_hex: String::new(),
                    read_error: Some(e.to_string()),
                });
                wal_skip_reason
                    .get_or_insert_with(|| format!("cannot inspect {suffix} metadata: {e}"));
                continue;
            }
            Ok(meta) => meta,
        };
        if suffix.is_empty() {
            exists = true;
        }
        let is_link = wechat_platform::is_link(&meta);
        let is_regular_file = meta.is_file() && !is_link;
        let private = !is_link && wechat_platform::private_path(&name).unwrap_or(false);
        let admin_owned_private = is_regular_file
            && !private
            && wechat_platform::is_admin_owned_private_path(&name).unwrap_or(false);
        let length = meta.len();
        if !is_regular_file {
            members.push(DatabaseMemberInspection {
                suffix: suffix.into(),
                bytes: length,
                is_link,
                is_regular_file: false,
                private,
                admin_owned_private: false,
                header_hex: String::new(),
                read_error: Some(if is_link {
                    "path is a symlink or reparse point".into()
                } else {
                    "path is not a regular file".into()
                }),
            });
            wal_skip_reason
                .get_or_insert_with(|| "database family must contain regular files".into());
            continue;
        }
        match wechat_platform::OpenOptions::new().read(true).open(&name) {
            Ok(mut file) => {
                let header_cap = if suffix.is_empty() {
                    100
                } else if suffix == "-shm" {
                    // Both index headers and the count of checkpointed frames.
                    100
                } else {
                    32
                };
                let to_read = (length as usize).min(header_cap);
                let mut buf = vec![0u8; to_read];
                let read_error = if to_read > 0 {
                    match file.read_exact(&mut buf) {
                        Ok(()) => {
                            if suffix.is_empty() && buf.len() == 100 {
                                main_header = Some(buf.clone());
                            }
                            None
                        }
                        Err(e) => Some(e.to_string()),
                    }
                } else {
                    None
                };
                let file_meta = file.metadata().ok();
                let actual_len = file_meta.as_ref().map_or(length, fs::Metadata::len);
                let modified = file_meta
                    .as_ref()
                    .and_then(|m| m.modified().ok())
                    .unwrap_or(SystemTime::UNIX_EPOCH);
                #[cfg(unix)]
                let (dev, ino, changed) = file_meta.as_ref().map_or((0, 0, (0, 0)), |m| {
                    use std::os::unix::fs::MetadataExt;
                    (m.dev(), m.ino(), (m.ctime(), m.ctime_nsec()))
                });
                let preview_len = buf.len().min(if suffix == "-shm" { 100 } else { 32 });
                members.push(DatabaseMemberInspection {
                    suffix: suffix.into(),
                    bytes: actual_len,
                    is_link,
                    is_regular_file: true,
                    private,
                    admin_owned_private,
                    header_hex: hex_encode(&buf[..preview_len]),
                    read_error: read_error.clone(),
                });
                if let Some(err) = read_error {
                    wal_skip_reason
                        .get_or_insert_with(|| format!("cannot read database file: {err}"));
                } else {
                    family_map.insert(
                        suffix,
                        Member {
                            file: Arc::new(LiveFile { file, track: None }),
                            #[cfg(unix)]
                            dev,
                            #[cfg(unix)]
                            ino,
                            length: actual_len,
                            modified,
                            #[cfg(unix)]
                            changed,
                            // Inspection never compares heads; `settled` reads
                            // the main header from it.
                            head: buf.clone(),
                        },
                    );
                }
            }
            Err(e) => {
                members.push(DatabaseMemberInspection {
                    suffix: suffix.into(),
                    bytes: length,
                    is_link,
                    is_regular_file: true,
                    private,
                    admin_owned_private,
                    header_hex: String::new(),
                    read_error: Some(e.to_string()),
                });
                wal_skip_reason
                    .get_or_insert_with(|| format!("cannot open database file read-only: {e}"));
            }
        }
    }

    let (valid_sqlite_header, page_size, write_version, schema_version) =
        if let Some(header) = &main_header {
            let valid = &header[..16] == b"SQLite format 3\0";
            if valid {
                let raw_page = u16::from_be_bytes([header[16], header[17]]);
                let page = if raw_page == 1 {
                    65536
                } else {
                    u32::from(raw_page)
                };
                let write_ver = header[18];
                let user_ver = i64::from(i32::from_be_bytes([
                    header[60], header[61], header[62], header[63],
                ]));
                (true, Some(page), Some(write_ver), Some(user_ver))
            } else {
                (false, None, None, None)
            }
        } else {
            (false, None, None, None)
        };

    let family = Family(family_map);
    let settled = exists
        && wal_skip_reason.is_none()
        && family.settled(supported_schema_version).unwrap_or(false);
    let total_bytes: u64 = members.iter().map(|m| m.bytes).sum();
    let copy_validation_bytes = if exists && !settled {
        total_bytes.saturating_mul(2)
    } else {
        0
    };
    let wal = if !exists {
        WalInspection::Skipped {
            reason: "database file does not exist".into(),
        }
    } else if let Some(reason) = wal_skip_reason {
        WalInspection::Skipped { reason }
    } else {
        match wal::validate(&family) {
            Ok(retain_recovery) => WalInspection::Valid { retain_recovery },
            Err(error) => WalInspection::Refused {
                reason: error.to_string(),
            },
        }
    };

    let mut leftover_admission_dirs = 0;
    let mut recovery_backup_dirs = 0;
    if let Some(parent) = path.parent() {
        if let Ok(entries) = fs::read_dir(parent) {
            for entry in entries.flatten() {
                let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if !fs::symlink_metadata(entry.path())
                    .is_ok_and(|m| m.is_dir() && !wechat_platform::is_link(&m))
                {
                    continue;
                }
                if name.starts_with(SCRATCH) {
                    leftover_admission_dirs += 1;
                } else if name.starts_with(".sqlite-recovery-") {
                    recovery_backup_dirs += 1;
                }
            }
        }
    }

    DatabaseInspection {
        exists,
        members,
        valid_sqlite_header,
        page_size,
        write_version,
        schema_version,
        supported_schema_version,
        settled,
        copy_validation_bytes,
        wal,
        leftover_admission_dirs,
        recovery_backup_dirs,
    }
}

fn normalize_uri_path(raw: &str, windows: bool) -> String {
    let normalized = if windows {
        if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
            format!("//{}", unc.replace('\\', "/"))
        } else if let Some(verbatim) = raw.strip_prefix(r"\\?\") {
            verbatim.replace('\\', "/")
        } else {
            raw.replace('\\', "/")
        }
    } else {
        raw.to_owned()
    };
    let mut encoded = String::with_capacity(normalized.len() + 24);
    encoded.push_str("file:");
    if windows && !normalized.starts_with('/') {
        encoded.push('/');
    }
    for ch in normalized.chars() {
        match ch {
            '%' => encoded.push_str("%25"),
            '?' => encoded.push_str("%3F"),
            '#' => encoded.push_str("%23"),
            _ => encoded.push(ch),
        }
    }
    encoded.push_str("?immutable=1");
    encoded
}

/// Encode a filesystem path for a SQLite `file:` URI without mutating or opening files.
fn sqlite_immutable_uri(path: &Path) -> Result<String> {
    let raw = path.to_str().context("database path is not valid UTF-8")?;
    Ok(normalize_uri_path(raw, cfg!(windows)))
}

/// Read registered accounts from `registry.sqlite` strictly read-only (`immutable=1`).
///
/// With `immutable=1`, SQLite reads only the main database file and never creates
/// `-shm`, acquires file locks, or replays WAL/journal files.
pub fn read_accounts_immutable(registry_path: &Path) -> Result<Vec<crate::Account>> {
    let meta = fs::symlink_metadata(registry_path)?;
    ensure!(
        meta.is_file() && !wechat_platform::is_link(&meta),
        "registry must be a regular file"
    );
    // Resolve ancestor symlinks (such as `/var -> /private/var` on macOS) so
    // `SQLITE_OPEN_NOFOLLOW` checks only the final database path component.
    let parent = match registry_path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => fs::canonicalize(parent)?,
        _ => fs::canonicalize(".")?,
    };
    let file_name = registry_path
        .file_name()
        .context("database path needs a filename")?;
    let uri = sqlite_immutable_uri(&parent.join(file_name))?;
    let db = Connection::open_with_flags(
        uri,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    let has_accounts: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='accounts')",
        [],
        |r| r.get(0),
    )?;
    if !has_accounts {
        return Ok(Vec::new());
    }
    let has_removed_at: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('accounts') WHERE name='removed_at')",
        [],
        |r| r.get(0),
    )?;
    let sql = if has_removed_at {
        "SELECT id, storage_mode, profile_path, schema_compatibility FROM accounts WHERE removed_at IS NULL ORDER BY id"
    } else {
        "SELECT id, storage_mode, profile_path, schema_compatibility FROM accounts ORDER BY id"
    };
    let mut stmt = db.prepare(sql)?;
    let rows = stmt.query_map([], |r| {
        Ok(crate::Account {
            id: r.get(0)?,
            storage_mode: r.get(1)?,
            profile_path: PathBuf::from(r.get::<_, String>(2)?),
            schema_compatibility: r.get(3)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Copy a stopped SQLite database family (main file plus any `-wal`/`-shm`/`-journal`
/// companions) into `destination` without writing to `source` or acquiring locks.
/// Fails if `destination`'s filesystem lacks room (including checkpoint headroom for
/// any `-wal`), if `source` changes while copying, or if the copied family fails WAL
/// validation (closing any TOCTOU gap between inspection and copy).
pub(crate) fn copy_family_readonly(source: &Path, destination: &Path) -> Result<u64> {
    const HEADROOM: u64 = 32 * 1024 * 1024;
    let family = Family::read(source)?;
    let total_bytes: u64 = family
        .0
        .values()
        .fold(0u64, |acc, m| acc.saturating_add(m.length));
    let wal_bytes = family.0.get("-wal").map_or(0u64, |m| m.length);
    let dest_parent = destination.parent().context("destination needs a parent")?;
    let available = fs2::available_space(dest_parent)?;
    let needed = total_bytes
        .saturating_add(wal_bytes)
        .saturating_add(HEADROOM);
    ensure!(
        available >= needed,
        "insufficient temporary disk space to preview trim (need {} bytes, have {} bytes)",
        needed,
        available
    );
    family.copy_to(source, destination)?;
    let copied = Family::read(destination)?;
    let retain_recovery = wal::validate(&copied)?;
    ensure!(
        !retain_recovery,
        "copied database family requires WAL recovery; skipping preview"
    );
    Ok(total_bytes)
}

#[cfg(test)]
#[path = "admission_guard_tests.rs"]
mod guard_tests;

#[cfg(test)]
#[path = "admission_tests.rs"]
mod tests;
