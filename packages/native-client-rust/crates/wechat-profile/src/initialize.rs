//! Fresh creation of the inspected ordinary SQLCipher schemas. No source profile
//! or vendor process is used. Custom FTS and saved-login initialization are not
//! inferred from ordinary database creation.
use crate::{
    keys::{derive_key, verify_first_page},
    DatabaseKey, KeyFile, ProfileError, ProfileLocation, Result, SecretBytes,
};
use rusqlite::Connection;
use serde::Serialize;
use std::{fs, io::Read, path::Path};
use zeroize::Zeroizing;

/// The inspected friend-request and payment-status tables of `general.db`.
pub(crate) const GENERAL_LAYOUT: &str = concat!(
    include_str!("layout/general.db.sql"),
    include_str!("layout/general_payments.sql")
);
pub(crate) const LAYOUTS: &[(&str, &str)] = &[
    ("general/general.db", GENERAL_LAYOUT),
    (
        "emoticon/emoticon.db",
        include_str!("layout/emoticon.db.sql"),
    ),
    ("contact/contact.db", include_str!("layout/contact.db.sql")),
    ("session/session.db", include_str!("layout/session.db.sql")),
    (
        "message/message_0.db",
        include_str!("layout/message_0.db.sql"),
    ),
    (
        "message/biz_message_0.db",
        include_str!("layout/message_0.db.sql"),
    ),
    ("message/media_0.db", include_str!("layout/media_0.db.sql")),
    (
        "message/message_resource.db",
        include_str!("layout/message_resource.db.sql"),
    ),
    (
        "hardlink/hardlink.db",
        include_str!("layout/hardlink.db.sql"),
    ),
    (
        "head_image/head_image.db",
        include_str!("layout/head_image.db.sql"),
    ),
    ("sns/sns.db", crate::sns::SNS_LAYOUT),
    (
        "favorite/favorite.db",
        include_str!("layout/favorite.db.sql"),
    ),
];
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializedLayout {
    pub databases: Vec<String>,
    pub encrypted: bool,
    pub official_startup_verified: bool,
    pub unsupported: Vec<String>,
}
/// Creates a NEW account root atomically. The caller supplies an existing/new
/// 32-byte binary database password explicitly and stores returned keys separately.
/// For an official home this is the accepted account AuthSect field 9 payload;
/// generating another password cannot substitute for that server-issued value.
/// This initializes ordinary native schemas; it does not claim a fully trusted
/// login profile or manufacture custom-tokenizer indexes.
pub fn initialize_profile(
    path: impl AsRef<Path>,
    password: &[u8],
) -> Result<(ProfileLocation, KeyFile, InitializedLayout)> {
    if password.len() != 32 {
        return Err(ProfileError::InvalidKeysFile);
    }
    let target = path.as_ref();
    let parent = target.parent().ok_or(ProfileError::InvalidProfile)?;
    let name = target
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or(ProfileError::InvalidProfile)?;
    if name.is_empty() || name.len() > 512 || name.contains(['/', '\\', '\0']) {
        return Err(ProfileError::InvalidProfile);
    }
    if target.exists() && (!target.is_dir() || fs::read_dir(target)?.next().is_some()) {
        return Err(ProfileError::InvalidProfile);
    }
    let parent = fs::canonicalize(parent)?;
    let staging = wechat_platform::private_tempdir_in(&parent, ".profile-create-")?.keep();
    let root = staging.as_path();
    let mut keys = KeyFile::empty(name);
    let mut databases = vec![];
    for (relative, sql) in LAYOUTS {
        let file = root.join("db_storage").join(relative);
        fs::create_dir_all(file.parent().ok_or(ProfileError::InvalidProfile)?)?;
        let c = Connection::open(&file)?;
        let (salt, raw) = key_new_database(&c, password)?;
        enable_wal(&c)?;
        c.execute_batch(sql)?;
        if relative.ends_with("hardlink.db") {
            // The schema uses the observed v4 hardlink tables. Mark that version
            // explicitly; stock-scan completion and native UUID remain unset.
            c.execute("INSERT INTO db_info(Key,ValueInt64,ValueDouble,ValueStdStr,ValueBlob)VALUES('table_version',4,0,'',x'')",[])?;
        }
        c.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))
            .and_then(|s| {
                if s == "ok" {
                    Ok(())
                } else {
                    Err(rusqlite::Error::InvalidQuery)
                }
            })?;
        finish_wal_database(c, &file)?;
        let mut page = [0u8; 4096];
        fs::File::open(&file)?.read_exact(&mut page)?;
        if !verify_first_page(&page, raw.expose(), &salt) {
            return Err(ProfileError::KeyMismatch((*relative).into()));
        }
        let array: [u8; 32] = raw
            .expose()
            .try_into()
            .map_err(|_| ProfileError::InvalidKeysFile)?;
        keys.databases.insert(
            (*relative).into(),
            DatabaseKey::new((*relative).into(), salt, array)?,
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&file, fs::Permissions::from_mode(0o600))?;
        }
        wechat_platform::sync_file(&file)?;
        databases.push((*relative).into());
    }
    // Refuse a destination created while staging. persist_noclobber for directory
    // publication is provided by renameat2(RENAME_NOREPLACE) on Linux.
    let destination = parent.join(name);
    publish_staging(staging, &destination)?;
    wechat_platform::sync_dir(&parent)?;
    let location = ProfileLocation::new(&destination)?;
    Ok((
        location,
        keys,
        InitializedLayout {
            databases,
            encrypted: true,
            official_startup_verified: false,
            unsupported: vec![
                "custom FTS tokenizer/index initialization".into(),
                "trusted login/MMKV/device bootstrap".into(),
                "ordinary subsystem schemas not in this adapter".into(),
            ],
        },
    ))
}

/// Create `message/biz_message_0.db` with the official layout in an existing
/// profile that does not have it yet, keyed with the account database password,
/// and return its key. New profiles get it from [`initialize_profile`].
///
/// Only a profile with the official directory layout (`contact/contact.db`)
/// whose databases all open with `password` gets one, and no `biz_message_*.db`
/// shard may already exist. An existing file is never replaced or migrated.
/// The caller adds the returned key to its protected key manifest before using
/// the database. A crash after the file is published leaves a readable empty
/// database: admit it with a key derived from the password (for example with
/// [`keys_from_password`]) instead of calling this again.
///
/// [`keys_from_password`]: crate::keys_from_password
pub fn apply_initialize_biz_messages(
    location: &ProfileLocation,
    keys: &KeyFile,
    password: &[u8],
    options: &crate::WriteOptions,
) -> Result<DatabaseKey> {
    crate::projection::ownership(location, keys, options)?;
    if crate::writer::find_database(location, "contact.db")? != "contact/contact.db" {
        return Err(ProfileError::UnsupportedSchema("contact.db".into()));
    }
    if crate::writer::count_message_shards(location, crate::message_routing::ORDINARY_SHARD_PREFIX)?
        > 1
    {
        return Err(ProfileError::WritesUnsupported);
    }
    let mut files = vec![];
    crate::snapshot::walk(&location.storage, &mut files, 0, 4096)?;
    if files.iter().any(|path| {
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                crate::message_routing::is_numbered_shard(
                    name,
                    crate::message_routing::BIZ_SHARD_PREFIX,
                )
            })
    }) {
        return Err(ProfileError::UnsupportedFile);
    }
    create_missing_database(
        location,
        keys,
        password,
        options,
        crate::message_routing::BIZ_MESSAGE_DATABASE,
        include_str!("layout/message_0.db.sql"),
    )
}

/// Create one missing database of an existing profile at `relative`
/// (`directory/file.db` under `db_storage`) with `sql`, keyed with the account
/// database password, and return its key. The password must already open every
/// database of the profile. An existing file is never replaced: publication
/// fails instead. The caller publishes the returned key in its protected key
/// manifest; a crash after the file is published leaves a readable file that
/// must be admitted with a key derived from the password, not recreated.
pub(crate) fn create_missing_database(
    location: &ProfileLocation,
    keys: &KeyFile,
    password: &[u8],
    options: &crate::WriteOptions,
    relative: &str,
    sql: &str,
) -> Result<DatabaseKey> {
    crate::projection::ownership(location, keys, options)?;
    if password.len() != 32 {
        return Err(ProfileError::InvalidKeysFile);
    }
    crate::verify_profile_password(location, keys, password)?;
    let (folder, file) = relative.split_once('/').ok_or(ProfileError::InvalidQuery)?;
    let directory = location.storage.join(folder);
    if !directory.exists() {
        fs::create_dir(&directory)?;
    }
    if fs::canonicalize(&directory)? != directory || !fs::metadata(&directory)?.is_dir() {
        return Err(ProfileError::UnsupportedFile);
    }
    let target = directory.join(file);
    if target.exists() || target.symlink_metadata().is_ok() {
        return Err(ProfileError::UnsupportedFile);
    }
    let stem = file.strip_suffix(".db").unwrap_or(file);
    let (staged, key) =
        stage_keyed_database(&directory, &format!(".{stem}-"), relative, sql, password)?;
    staged
        .persist_noclobber(&target)
        .map_err(|_| ProfileError::UnsupportedFile)?;
    wechat_platform::sync_dir(&directory)?;
    Ok(key)
}

fn stage_keyed_database(
    directory: &Path,
    prefix: &str,
    relative: &str,
    sql: &str,
    password: &[u8],
) -> Result<(tempfile::NamedTempFile, DatabaseKey)> {
    let staged = wechat_platform::private_tempfile_in(directory, prefix)?;
    let db = Connection::open(staged.path())?;
    let (salt, raw) = key_new_database(&db, password)?;
    enable_wal(&db)?;
    db.execute_batch(sql)?;
    let integrity: String = db.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
    if integrity != "ok" {
        return Err(ProfileError::Database);
    }
    // Same WAL layout as initialize_profile; the staged file is renamed alone.
    finish_wal_database(db, staged.path())?;
    staged.as_file().sync_all()?;
    let mut page = [0u8; 4096];
    fs::File::open(staged.path())?.read_exact(&mut page)?;
    if !verify_first_page(&page, raw.expose(), &salt) {
        return Err(ProfileError::KeyMismatch(relative.into()));
    }
    let raw: [u8; 32] = raw
        .expose()
        .try_into()
        .map_err(|_| ProfileError::InvalidKeysFile)?;
    let key = DatabaseKey::new(relative.into(), salt, raw)?;
    Ok((staged, key))
}

/// Key a new, empty database for `password` with a fresh random salt.
///
/// The page key is PBKDF2-HMAC-SHA512 of the password and salt with 256,000
/// iterations, the same key SQLCipher derives from that passphrase. Deriving it
/// here once and handing SQLCipher the raw key followed by the salt
/// (`x'<key><salt>'`, which SQLCipher writes to the file header unchanged)
/// avoids running the derivation a second time inside SQLCipher. The caller
/// checks the written first page against the returned key and salt.
fn key_new_database(c: &Connection, password: &[u8]) -> Result<([u8; 16], SecretBytes)> {
    use std::fmt::Write;
    let available = c
        .query_row("PRAGMA cipher_version", [], |r| r.get::<_, String>(0))
        .ok()
        .is_some_and(|v| !v.is_empty());
    if !available {
        return Err(ProfileError::SqlcipherUnavailable);
    }
    let mut salt = [0u8; 16];
    openssl::rand::rand_bytes(&mut salt).map_err(|_| ProfileError::Database)?;
    let raw = derive_key(password, &salt);
    // Passed to sqlite3_key rather than in SQL text, which SQLite would copy
    // into its own memory without clearing it.
    let mut key = Zeroizing::new(String::with_capacity(99));
    key.push_str("x'");
    for byte in raw.expose().iter().chain(&salt) {
        let _ = write!(key, "{byte:02x}");
    }
    key.push('\'');
    let rc =
        unsafe { rusqlite::ffi::sqlite3_key(c.handle(), key.as_ptr().cast(), key.len() as i32) };
    if rc != rusqlite::ffi::SQLITE_OK {
        return Err(ProfileError::Database);
    }
    c.execute_batch("PRAGMA cipher_compatibility=4;PRAGMA cipher_page_size=4096;PRAGMA kdf_iter=256000;PRAGMA synchronous=FULL;")?;
    Ok((salt, raw))
}

/// Switch a freshly keyed, still-empty database to WAL.
///
/// A stopped official Linux 4.1.13.26 profile has `-wal` and `-shm` files beside
/// every database in `db_storage/`, so the official client keeps them in WAL
/// mode. Matching it lets the owned reader pin a snapshot and run queries in
/// parallel with the writer (WAL readers do not block a writer); a rollback
/// journal forces every read to hold the account lock for its whole duration.
pub(crate) fn enable_wal(c: &Connection) -> Result<()> {
    let mode: String = c.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))?;
    if !mode.eq_ignore_ascii_case("wal") {
        return Err(ProfileError::Database);
    }
    Ok(())
}

/// Fold a new WAL database back into its main file and close it.
///
/// The salt is read from, and only the main file is fsynced, moved or persisted
/// after this point, so every page must be in the `.db` before the last
/// connection closes. Closing the last connection also deletes `-wal`/`-shm`;
/// refuse to continue if either survives, because a stray sidecar would not
/// travel with the renamed file.
pub(crate) fn finish_wal_database(c: Connection, file: &Path) -> Result<()> {
    let (busy, _, _): (i64, i64, i64) =
        c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?;
    if busy != 0 {
        return Err(ProfileError::Database);
    }
    c.close().map_err(|_| ProfileError::Database)?;
    for suffix in ["-wal", "-shm"] {
        let mut sidecar = file.as_os_str().to_owned();
        sidecar.push(suffix);
        if fs::symlink_metadata(Path::new(&sidecar)).is_ok() {
            return Err(ProfileError::Database);
        }
    }
    Ok(())
}

fn publish_staging(source: std::path::PathBuf, target: &Path) -> Result<()> {
    // Preserve a failed publication for diagnosis. In particular never let a
    // TempDir destructor delete an unexpected displaced directory after a race.
    sync_created_directories(&source, 0)?;
    publish_directory(&source, target)?;
    if source.exists() {
        fs::remove_dir(&source)?;
    }
    Ok(())
}
fn sync_created_directories(path: &Path, depth: usize) -> Result<()> {
    if depth > 16 {
        return Err(ProfileError::ResourceLimit);
    }
    for e in fs::read_dir(path)? {
        let e = e?;
        let m = fs::symlink_metadata(e.path())?;
        if wechat_platform::is_link(&m) {
            return Err(ProfileError::UnsupportedFile);
        } else if m.is_dir() {
            sync_created_directories(&e.path(), depth + 1)?;
        }
    }
    wechat_platform::sync_dir(path)?;
    Ok(())
}
fn is_empty_directory(path: &Path) -> std::io::Result<bool> {
    let metadata = fs::symlink_metadata(path)?;
    Ok(metadata.is_dir()
        && !wechat_platform::is_link(&metadata)
        && fs::read_dir(path)?.next().is_none())
}

#[cfg(target_os = "linux")]
fn is_exchange_unsupported(error: &std::io::Error) -> bool {
    // On Linux, ENOTSUP is an alias for EOPNOTSUPP across all architectures.
    matches!(
        error.raw_os_error(),
        Some(libc::EINVAL | libc::ENOSYS | libc::EOPNOTSUPP)
    )
}

#[cfg(target_os = "linux")]
fn replace_empty_directory_linux(source: &Path, target: &Path) -> Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let parent = target
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .ok_or(ProfileError::InvalidProfile)?;
    // A trailing slash on POSIX makes rename(2) follow a final symlink.
    if source == target
        || target.file_name().is_none()
        || target.as_os_str().as_bytes().ends_with(b"/")
    {
        return Err(ProfileError::InvalidProfile);
    }
    // Only a non-link directory source guarantees rename(2) rejects any
    // non-directory target (including symlinks) with ENOTDIR and any non-empty
    // directory target with ENOTEMPTY/EEXIST.
    let source_metadata = fs::symlink_metadata(source)?;
    if !source_metadata.is_dir() || wechat_platform::is_link(&source_metadata) {
        return Err(ProfileError::InvalidProfile);
    }
    match fs::rename(source, target) {
        Ok(()) => {
            wechat_platform::sync_dir(parent)?;
            Ok(())
        }
        Err(error)
            if matches!(
                error.raw_os_error(),
                Some(libc::ENOTEMPTY | libc::EEXIST | libc::ENOTDIR)
            ) =>
        {
            Err(ProfileError::SourceChanged)
        }
        Err(error) => Err(error.into()),
    }
}

#[cfg(any(windows, test))]
fn publish_by_displacement(source: &Path, target: &Path) -> Result<()> {
    let parent = target
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .ok_or(ProfileError::InvalidProfile)?;
    // Windows cannot exchange or replace existing directories atomically. Move
    // the empty reservation aside, then publish without replacing anything
    // created by an unmanaged writer. Keep displaced bytes on any race or failed
    // restoration.
    let displaced = wechat_platform::private_tempdir_in(parent, ".profile-displaced-")?.keep();
    fs::remove_dir(&displaced)?;
    wechat_platform::publish_directory(target, &displaced)?;
    let displaced_empty = match is_empty_directory(&displaced) {
        Ok(empty) => empty,
        Err(error) => {
            let _ = wechat_platform::publish_directory(&displaced, target);
            return Err(error.into());
        }
    };
    if !displaced_empty {
        let _ = wechat_platform::publish_directory(&displaced, target);
        return Err(ProfileError::SourceChanged);
    }
    if let Err(error) = wechat_platform::publish_directory(source, target) {
        let _ = wechat_platform::publish_directory(&displaced, target);
        return Err(error.into());
    }
    fs::remove_dir(&displaced)?;
    wechat_platform::sync_dir(parent)?;
    Ok(())
}

#[cfg(unix)]
fn exchange_directory_unix(
    source: &Path,
    target: &Path,
    exchange: impl Fn() -> std::io::Result<()>,
) -> Result<()> {
    if let Err(error) = exchange() {
        #[cfg(target_os = "linux")]
        if is_exchange_unsupported(&error) {
            return replace_empty_directory_linux(source, target);
        }
        #[cfg(not(target_os = "linux"))]
        let _ = target;
        return Err(error.into());
    }
    match is_empty_directory(source) {
        Ok(true) => Ok(()),
        Ok(false) => {
            // Never remove unexpected data introduced by an unmanaged writer. Restore
            // the source tree before returning; the caller's exclusive lease is required.
            let _ = exchange();
            Err(ProfileError::SourceChanged)
        }
        Err(error) => {
            let _ = exchange();
            Err(error.into())
        }
    }
}

fn publish_directory(source: &Path, target: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        if target.as_os_str().as_bytes().ends_with(b"/") {
            return Err(ProfileError::InvalidProfile);
        }
    }
    let exists = match is_empty_directory(target) {
        Ok(true) => true,
        Ok(false) => return Err(ProfileError::InvalidProfile),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => return Err(error.into()),
    };
    if !exists {
        wechat_platform::publish_directory(source, target)?;
        return Ok(());
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let a = std::ffi::CString::new(source.as_os_str().as_bytes())
            .map_err(|_| ProfileError::InvalidProfile)?;
        let b = std::ffi::CString::new(target.as_os_str().as_bytes())
            .map_err(|_| ProfileError::InvalidProfile)?;
        // Both platforms can exchange an existing empty home atomically; Linux falls
        // back to atomic POSIX rename(2) when the kernel or filesystem rejects
        // RENAME_EXCHANGE (for example, btrfs on kernels older than 4.7).
        // musl <= 1.2.5 omits the renameat2 libc wrapper even though libc declares it.
        #[cfg(target_os = "linux")]
        let exchange = || {
            let rc = unsafe {
                libc::syscall(
                    libc::SYS_renameat2,
                    libc::c_long::from(libc::AT_FDCWD),
                    a.as_ptr(),
                    libc::c_long::from(libc::AT_FDCWD),
                    b.as_ptr(),
                    libc::c_ulong::from(libc::RENAME_EXCHANGE),
                )
            };
            if rc == 0 {
                Ok(())
            } else {
                Err(std::io::Error::last_os_error())
            }
        };
        #[cfg(target_os = "macos")]
        let exchange = || {
            let rc = unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_SWAP) };
            if rc == 0 {
                Ok(())
            } else {
                Err(std::io::Error::last_os_error())
            }
        };
        exchange_directory_unix(source, target, exchange)
    }
    #[cfg(windows)]
    {
        publish_by_displacement(source, target)
    }
}
#[cfg(test)]
mod publication_tests {
    use super::*;

    #[test]
    fn staged_profile_publishes_to_absent_target() {
        let temporary = tempfile::tempdir().unwrap();
        let source = temporary.path().join("staged");
        let target = temporary.path().join("profile");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("created"), b"new profile").unwrap();
        publish_staging(source.clone(), &target).unwrap();
        assert_eq!(fs::read(target.join("created")).unwrap(), b"new profile");
        assert!(!source.exists());
        assert_eq!(fs::read_dir(temporary.path()).unwrap().count(), 1);
    }

    #[test]
    fn staged_profile_replaces_an_empty_reservation() {
        let temporary = tempfile::tempdir().unwrap();
        let source = temporary.path().join("staged");
        let target = temporary.path().join("profile");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&target).unwrap();
        fs::write(source.join("created"), b"new profile").unwrap();
        publish_staging(source.clone(), &target).unwrap();
        assert_eq!(fs::read(target.join("created")).unwrap(), b"new profile");
        assert!(!source.exists());
        assert_eq!(fs::read_dir(temporary.path()).unwrap().count(), 1);
    }

    #[test]
    fn content_added_after_staging_is_preserved_on_failed_publication() {
        let temporary = tempfile::tempdir().unwrap();
        let source = temporary.path().join("staged");
        let target = temporary.path().join("profile");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&target).unwrap();
        fs::write(source.join("created"), b"new profile").unwrap();
        fs::write(target.join("unknown"), b"another writer").unwrap();
        assert!(matches!(
            publish_staging(source.clone(), &target),
            Err(ProfileError::InvalidProfile)
        ));
        assert_eq!(fs::read(target.join("unknown")).unwrap(), b"another writer");
        assert_eq!(fs::read(source.join("created")).unwrap(), b"new profile");
        assert!(!target.join("created").exists());
    }

    #[test]
    fn displacement_replaces_an_empty_reservation() {
        let temporary = tempfile::tempdir().unwrap();
        let source = temporary.path().join("staged");
        let target = temporary.path().join("profile");
        fs::create_dir_all(source.join("nested")).unwrap();
        fs::create_dir(&target).unwrap();
        fs::write(source.join("nested/created"), b"new profile").unwrap();
        publish_by_displacement(&source, &target).unwrap();
        assert_eq!(
            fs::read(target.join("nested/created")).unwrap(),
            b"new profile"
        );
        assert!(!source.exists());
        assert_eq!(fs::read_dir(temporary.path()).unwrap().count(), 1);
    }

    #[test]
    fn displacement_restores_non_empty_target_and_preserves_staging() {
        let temporary = tempfile::tempdir().unwrap();
        let source = temporary.path().join("staged");
        let target = temporary.path().join("profile");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&target).unwrap();
        fs::write(source.join("created"), b"new profile").unwrap();
        fs::write(target.join("unknown"), b"another writer").unwrap();
        assert!(matches!(
            publish_by_displacement(&source, &target),
            Err(ProfileError::SourceChanged)
        ));
        assert_eq!(fs::read(target.join("unknown")).unwrap(), b"another writer");
        assert_eq!(fs::read(source.join("created")).unwrap(), b"new profile");
        assert!(!target.join("created").exists());
        assert_eq!(fs::read_dir(temporary.path()).unwrap().count(), 2);
    }

    #[test]
    fn displacement_restores_empty_reservation_when_publish_fails() {
        let temporary = tempfile::tempdir().unwrap();
        let missing_source = temporary.path().join("missing-staged");
        let target = temporary.path().join("profile");
        fs::create_dir(&target).unwrap();
        assert!(matches!(
            publish_by_displacement(&missing_source, &target),
            Err(ProfileError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound
        ));
        assert!(is_empty_directory(&target).unwrap());
        assert_eq!(fs::read_dir(temporary.path()).unwrap().count(), 1);
    }

    #[test]
    #[cfg(unix)]
    fn displacement_restores_symlink_target_and_preserves_staging() {
        use std::os::unix::fs::symlink;
        let temporary = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let real_empty = outside.path().join("empty");
        fs::create_dir(&real_empty).unwrap();
        let source = temporary.path().join("staged");
        let target = temporary.path().join("profile");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("created"), b"new profile").unwrap();
        symlink(&real_empty, &target).unwrap();
        assert!(matches!(
            publish_by_displacement(&source, &target),
            Err(ProfileError::SourceChanged)
        ));
        assert!(fs::symlink_metadata(&target).unwrap().is_symlink());
        assert_eq!(fs::read_link(&target).unwrap(), real_empty);
        assert_eq!(fs::read(source.join("created")).unwrap(), b"new profile");
        assert!(fs::read_dir(&real_empty).unwrap().next().is_none());
        assert_eq!(fs::read_dir(temporary.path()).unwrap().count(), 2);
    }

    #[test]
    #[cfg(unix)]
    fn publish_rejects_symlink_and_broken_symlink_targets() {
        use std::os::unix::fs::symlink;
        let temporary = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let real_empty = outside.path().join("empty");
        fs::create_dir(&real_empty).unwrap();
        let source = temporary.path().join("staged");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("created"), b"new profile").unwrap();

        let live_link = temporary.path().join("live-link");
        symlink(&real_empty, &live_link).unwrap();
        assert!(matches!(
            publish_staging(source.clone(), &live_link),
            Err(ProfileError::InvalidProfile)
        ));
        assert!(fs::symlink_metadata(&live_link).unwrap().is_symlink());
        assert_eq!(fs::read(source.join("created")).unwrap(), b"new profile");

        let broken_link = temporary.path().join("broken-link");
        symlink(outside.path().join("does-not-exist"), &broken_link).unwrap();
        assert!(matches!(
            publish_staging(source.clone(), &broken_link),
            Err(ProfileError::InvalidProfile)
        ));
        assert!(fs::symlink_metadata(&broken_link).unwrap().is_symlink());
        assert_eq!(fs::read(source.join("created")).unwrap(), b"new profile");

        let trailing_slash = std::path::PathBuf::from(format!("{}/", live_link.display()));
        assert!(matches!(
            publish_staging(source.clone(), &trailing_slash),
            Err(ProfileError::InvalidProfile)
        ));
        assert!(fs::symlink_metadata(&live_link).unwrap().is_symlink());
        assert!(fs::read_dir(&real_empty).unwrap().next().is_none());
        assert_eq!(fs::read(source.join("created")).unwrap(), b"new profile");
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn linux_rename_fallback_rejects_races_symlinks_and_non_directory_sources() {
        use std::os::unix::fs::symlink;
        let temporary = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let real_empty = outside.path().join("empty");
        fs::create_dir(&real_empty).unwrap();
        let source = temporary.path().join("staged");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("created"), b"new profile").unwrap();

        // Non-empty target fails atomically with ENOTEMPTY -> SourceChanged.
        let non_empty = temporary.path().join("non-empty");
        fs::create_dir(&non_empty).unwrap();
        fs::write(non_empty.join("unknown"), b"another writer").unwrap();
        assert!(matches!(
            replace_empty_directory_linux(&source, &non_empty),
            Err(ProfileError::SourceChanged)
        ));
        assert_eq!(
            fs::read(non_empty.join("unknown")).unwrap(),
            b"another writer"
        );
        assert_eq!(fs::read(source.join("created")).unwrap(), b"new profile");

        // Regular file target fails atomically with ENOTDIR -> SourceChanged.
        let regular_file = temporary.path().join("regular-file");
        fs::write(&regular_file, b"file").unwrap();
        assert!(matches!(
            replace_empty_directory_linux(&source, &regular_file),
            Err(ProfileError::SourceChanged)
        ));
        assert_eq!(fs::read(&regular_file).unwrap(), b"file");
        assert_eq!(fs::read(source.join("created")).unwrap(), b"new profile");

        // Live symlink to an empty dir and broken symlink both fail atomically with ENOTDIR.
        let live_link = temporary.path().join("live-link");
        symlink(&real_empty, &live_link).unwrap();
        assert!(matches!(
            replace_empty_directory_linux(&source, &live_link),
            Err(ProfileError::SourceChanged)
        ));
        assert!(fs::symlink_metadata(&live_link).unwrap().is_symlink());
        assert!(fs::read_dir(&real_empty).unwrap().next().is_none());

        let broken_link = temporary.path().join("broken-link");
        symlink(outside.path().join("missing"), &broken_link).unwrap();
        assert!(matches!(
            replace_empty_directory_linux(&source, &broken_link),
            Err(ProfileError::SourceChanged)
        ));
        assert!(fs::symlink_metadata(&broken_link).unwrap().is_symlink());

        // Trailing slash on a symlink target is rejected before rename(2).
        let trailing_slash = std::path::PathBuf::from(format!("{}/", live_link.display()));
        assert!(matches!(
            replace_empty_directory_linux(&source, &trailing_slash),
            Err(ProfileError::InvalidProfile)
        ));
        assert!(fs::read_dir(&real_empty).unwrap().next().is_none());

        // Non-directory source (file or symlink) is rejected before rename(2).
        let empty_target = temporary.path().join("empty-target");
        fs::create_dir(&empty_target).unwrap();
        let file_source = temporary.path().join("file-source");
        fs::write(&file_source, b"not a dir").unwrap();
        assert!(matches!(
            replace_empty_directory_linux(&file_source, &empty_target),
            Err(ProfileError::InvalidProfile)
        ));
        let link_source = temporary.path().join("link-source");
        symlink(&source, &link_source).unwrap();
        assert!(matches!(
            replace_empty_directory_linux(&link_source, &empty_target),
            Err(ProfileError::InvalidProfile)
        ));
        assert!(is_empty_directory(&empty_target).unwrap());
        assert_eq!(fs::read(source.join("created")).unwrap(), b"new profile");
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn linux_exchange_fallback_triggers_only_for_unsupported_errnos() {
        assert_eq!(libc::ENOTSUP, libc::EOPNOTSUPP);

        for errno in [libc::EINVAL, libc::ENOSYS, libc::EOPNOTSUPP] {
            let temporary = tempfile::tempdir().unwrap();
            let source = temporary.path().join("staged");
            let target = temporary.path().join("profile");
            fs::create_dir_all(source.join("nested")).unwrap();
            fs::create_dir(&target).unwrap();
            fs::write(source.join("nested/created"), b"new profile").unwrap();
            exchange_directory_unix(&source, &target, || {
                Err(std::io::Error::from_raw_os_error(errno))
            })
            .unwrap();
            assert_eq!(
                fs::read(target.join("nested/created")).unwrap(),
                b"new profile"
            );
            assert!(!source.exists());
            assert_eq!(fs::read_dir(temporary.path()).unwrap().count(), 1);
        }

        for errno in [
            libc::EACCES,
            libc::EPERM,
            libc::EXDEV,
            libc::EBUSY,
            libc::ENOENT,
        ] {
            let temporary = tempfile::tempdir().unwrap();
            let source = temporary.path().join("staged");
            let target = temporary.path().join("profile");
            fs::create_dir(&source).unwrap();
            fs::create_dir(&target).unwrap();
            fs::write(source.join("created"), b"new profile").unwrap();
            let result = exchange_directory_unix(&source, &target, || {
                Err(std::io::Error::from_raw_os_error(errno))
            });
            assert!(matches!(
                result,
                Err(ProfileError::Io(error)) if error.raw_os_error() == Some(errno)
            ));
            assert_eq!(fs::read(source.join("created")).unwrap(), b"new profile");
            assert!(is_empty_directory(&target).unwrap());
            assert_eq!(fs::read_dir(temporary.path()).unwrap().count(), 2);
        }
    }

    #[test]
    #[cfg(unix)]
    fn unix_exchange_restores_when_swapped_target_was_populated() {
        let temporary = tempfile::tempdir().unwrap();
        let source = temporary.path().join("staged");
        let target = temporary.path().join("profile");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&target).unwrap();
        fs::write(source.join("created"), b"new profile").unwrap();
        fs::write(target.join("unknown"), b"another writer").unwrap();

        let swap = || {
            let tmp = temporary.path().join("swap-tmp");
            fs::rename(&source, &tmp)?;
            fs::rename(&target, &source)?;
            fs::rename(&tmp, &target)?;
            Ok(())
        };
        assert!(matches!(
            exchange_directory_unix(&source, &target, swap),
            Err(ProfileError::SourceChanged)
        ));
        assert_eq!(fs::read(target.join("unknown")).unwrap(), b"another writer");
        assert_eq!(fs::read(source.join("created")).unwrap(), b"new profile");
        assert!(!target.join("created").exists());
        assert_eq!(fs::read_dir(temporary.path()).unwrap().count(), 2);
    }
}
#[cfg(test)]
mod key_tests {
    use super::*;

    /// The key is derived here, not by SQLCipher, so check the file against
    /// SQLCipher's own derivation from the password with the official settings.
    #[test]
    fn a_new_database_opens_from_the_password_alone() {
        let temporary = tempfile::tempdir().unwrap();
        let path = temporary.path().join("new.db");
        let password = [0x5a_u8; 32];
        let salt = {
            let c = Connection::open(&path).unwrap();
            let (salt, _) = key_new_database(&c, &password).unwrap();
            c.execute_batch("CREATE TABLE kept(value TEXT); INSERT INTO kept VALUES('row');")
                .unwrap();
            salt
        };
        assert_eq!(&fs::read(&path).unwrap()[..16], &salt);
        let c = Connection::open(&path).unwrap();
        let rc = unsafe { rusqlite::ffi::sqlite3_key(c.handle(), password.as_ptr().cast(), 32) };
        assert_eq!(rc, rusqlite::ffi::SQLITE_OK);
        c.execute_batch(
            "PRAGMA cipher_compatibility=4;PRAGMA cipher_page_size=4096;PRAGMA kdf_iter=256000;",
        )
        .unwrap();
        let value: String = c
            .query_row("SELECT value FROM kept", [], |r| r.get(0))
            .unwrap();
        assert_eq!(value, "row");
    }
}
/// Observed directory naming in the inspected Linux profile. The suffix is the
/// first four lowercase MD5 hex digits of decimal UIN, not a username hash. The
/// complete fresh-home takeover still needs a same-build compatibility check.
pub fn official_account_directory(username: &str, uin: u32) -> Result<String> {
    use md5::{Digest, Md5};
    if uin == 0
        || username.is_empty()
        || matches!(username, "." | "..")
        || username.len() > 256
        || !username
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.@-".contains(&c))
    {
        return Err(ProfileError::InvalidMetadata);
    }
    let suffix = format!("{:x}", Md5::digest(uin.to_string().as_bytes()));
    Ok(format!("{username}_{}", &suffix[..4]))
}
/// Credentials and additional raw MMKV values are caller supplied; this type has
/// no Debug/Serialize so a bootstrap request cannot enter ordinary logs.
pub struct OfficialHomeBootstrap {
    pub username: String,
    pub uin: u32,
    pub device_id: Vec<u8>,
    /// Additional already encoded values, e.g. verified saved-login records. Unknown
    /// defaults are not fabricated. Identity keys are reserved and cannot override.
    pub global_values: Vec<(String, Option<Vec<u8>>)>,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficialHomeReport {
    pub account_directory: String,
    pub identity_store_relative_path: String,
    pub layout: InitializedLayout,
    pub saved_login_initialization_complete: bool,
    pub database_password_hydration_verified: bool,
}
/// Create a fresh full official HOME layout, publishing only to a nonexistent or
/// empty managed target. Never overwrites a populated or external profile.
/// Returned account location is suitable for existing readers/projections.
fn initialize_official_home_impl(
    home: impl AsRef<Path>,
    input: &OfficialHomeBootstrap,
    password: &[u8],
    format_key: &[u8],
    saved_login: Option<&crate::SavedLoginProjection<'_>>,
) -> Result<(ProfileLocation, KeyFile, OfficialHomeReport)> {
    use crate::{create_mmkv_v4, mmkv_string_value, stage_mmkv_values};
    if format_key.len() != 16 || input.device_id.len() < 16 || input.device_id.len() > 256 {
        return Err(ProfileError::InvalidMetadata);
    }
    let account = official_account_directory(&input.username, input.uin)?;
    let home = home.as_ref();
    let parent = fs::canonicalize(home.parent().ok_or(ProfileError::InvalidProfile)?)?;
    let name = home.file_name().ok_or(ProfileError::InvalidProfile)?;
    if home.exists() && (!home.is_dir() || fs::read_dir(home)?.next().is_some()) {
        return Err(ProfileError::InvalidProfile);
    }
    let stage = wechat_platform::private_tempdir_in(&parent, ".official-home-create-")?.keep();
    let files = stage.join("xwechat_files");
    fs::create_dir(&files)?;
    let account_path = files.join(&account);
    let (_, mut keys, layout) = initialize_profile(&account_path, password)?;
    keys.image_dat = Some(crate::ImageDatKey::derive(input.uin, &input.username)?);
    let global = files.join("all_users/config");
    fs::create_dir_all(&global)?;
    let mut iv = [0; 16];
    openssl::rand::rand_bytes(&mut iv).map_err(|_| ProfileError::InvalidMetadata)?;
    let seed = create_mmkv_v4(format_key, iv, 65536)?;
    let mut scalar = vec![];
    let mut n = u64::from(input.uin);
    while n >= 128 {
        scalar.push((n as u8 & 127) | 128);
        n >>= 7
    }
    scalar.push(n as u8);
    let mut values = vec![
        (
            "mmkv_key_user_name".into(),
            Some(mmkv_string_value(input.username.as_bytes())?.to_vec()),
        ),
        ("mmkv_key_latest_login_uin".into(), Some(scalar)),
        (
            "key_wechat_device_id".into(),
            Some(mmkv_string_value(&input.device_id)?.to_vec()),
        ),
    ];
    let reserved = [
        "mmkv_key_user_name",
        "mmkv_key_latest_login_uin",
        "key_wechat_device_id",
    ];
    if input
        .global_values
        .iter()
        .any(|(k, _)| reserved.contains(&k.as_str()))
    {
        return Err(ProfileError::InvalidMetadata);
    }
    values.extend(input.global_values.clone());
    if let Some(login) = saved_login {
        values.extend(crate::login_storage::saved_login_values(
            &input.username,
            login,
        )?);
    }
    let populated = stage_mmkv_values(seed.data(), seed.metadata(), format_key, &values);
    use zeroize::Zeroize;
    values.zeroize();
    let populated = populated?;
    fn put(path: &Path, bytes: &[u8]) -> Result<()> {
        use std::io::Write;
        let mut o = wechat_platform::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        {
            o.mode(0o600);
        }
        let mut f = o.open(path)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        Ok(())
    }
    put(&global.join("global_config"), populated.data())?;
    put(&global.join("global_config.crc"), populated.metadata())?;
    // Account-local v2 storage uses MD5(username), not the global format key.
    // An empty new store has no inherited cursor; only verified apply commits add it.
    let account_config = account_path.join("config");
    fs::create_dir(&account_config)?;
    openssl::rand::rand_bytes(&mut iv).map_err(|_| ProfileError::InvalidMetadata)?;
    let account_key = crate::account_mmkv_key(&input.username)?;
    let account_seed = create_mmkv_v4(&account_key, iv, 65536)?;
    put(&account_config.join("login_configv2"), account_seed.data())?;
    put(
        &account_config.join("login_configv2.crc"),
        account_seed.metadata(),
    )?;
    let identity = crate::read_mmkv_identity(populated.data(), populated.metadata(), format_key)?;
    if identity.username != input.username
        || identity.uin != input.uin
        || identity.device_id != input.device_id
    {
        return Err(ProfileError::InvalidMetadata);
    }
    if let Some(login) = saved_login {
        // The inspected selector explicitly falls back to this raw legacy file
        // when key_info.db is absent. We do not manufacture its opaque key_md5.
        let legacy = stage.join(".xwechat/login").join(&input.username);
        fs::create_dir_all(&legacy)?;
        put(&legacy.join("key_info.dat"), login.key_info)?;
    }
    let destination = parent.join(name);
    publish_staging(stage, &destination)?;
    wechat_platform::sync_dir(&parent)?;
    let location = ProfileLocation::new(destination.join("xwechat_files").join(&account))?;
    Ok((
        location,
        keys,
        OfficialHomeReport {
            account_directory: account,
            identity_store_relative_path: "xwechat_files/all_users/config/global_config".into(),
            layout,
            saved_login_initialization_complete: false,
            database_password_hydration_verified: false,
        },
    ))
}

/// Minimal ordinary HOME and explicit identity, without saved credentials.
pub fn initialize_official_home(
    home: impl AsRef<Path>,
    input: &OfficialHomeBootstrap,
    password: &[u8],
    format_key: &[u8],
) -> Result<(ProfileLocation, KeyFile, OfficialHomeReport)> {
    initialize_official_home_impl(home, input, password, format_key, None)
}
/// Fresh official-format HOME with server-issued saved credentials. Known global
/// records and native legacy key-info fallback are initialized, without guessing
/// a key_md5 value. Same-build official startup acceptance remains a runtime check.
pub fn initialize_official_home_with_login(
    home: impl AsRef<Path>,
    input: &OfficialHomeBootstrap,
    password: &[u8],
    format_key: &[u8],
    saved_login: &crate::SavedLoginProjection<'_>,
) -> Result<(ProfileLocation, KeyFile, OfficialHomeReport)> {
    initialize_official_home_impl(home, input, password, format_key, Some(saved_login))
}

/// Repair only the omitted known v4 marker of this adapter's receipt-bound
/// managed bootstrap. The coordinator must establish that provenance first.
/// No schema migration, UUID generation, stock-scan completion or foreign
/// profile adoption is implied by this helper.
pub fn ensure_managed_layout_version(
    location: &ProfileLocation,
    keys: &KeyFile,
    options: &crate::WriteOptions,
) -> Result<bool> {
    use rusqlite::OptionalExtension;
    crate::projection::ownership(location, keys, options)?;
    let db = crate::writer::find_database(location, "hardlink.db")?;
    let mut c = crate::writer::open_write(location, &db, keys, options.allow_plaintext)?;
    for table in [
        "image_hardlink_info_v4",
        "file_hardlink_info_v4",
        "video_hardlink_info_v4",
        "dir2id",
    ] {
        crate::projection::check_known_table(&c, table)?;
    }
    crate::projection::check_known_table(&c, "db_info")?;
    let tx = c.transaction()?;
    let version = tx
        .query_row(
            "SELECT ValueInt64 FROM db_info WHERE Key='table_version'",
            [],
            |r| r.get::<_, Option<i64>>(0),
        )
        .optional()?;
    match version {
        Some(Some(4)) => return Ok(false),
        Some(_) => return Err(ProfileError::InvalidMetadata),
        None => {}
    }
    let count: i64 = tx.query_row("SELECT count(*) FROM db_info", [], |r| r.get(0))?;
    if count != 0 {
        return Err(ProfileError::WritesUnsupported);
    }
    tx.execute("INSERT INTO db_info(Key,ValueInt64,ValueDouble,ValueStdStr,ValueBlob)VALUES('table_version',4,0,'',x'')",[])?;
    tx.commit()?;
    Ok(true)
}
