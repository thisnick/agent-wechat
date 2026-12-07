//! Creating one missing official database inside an existing profile.
use crate::{DatabaseKey, KeyFile, ProfileError, ProfileLocation, Result, WriteOptions};
use std::io::Read;

/// Create the missing database `relative` (such as `general/general.db`) under
/// `db_storage` with `layout`, keyed with the profile's verified password, and
/// return its key. An existing file, or a linked or moved directory, is
/// refused. The database is built under a temporary name in WAL mode, checked,
/// folded back into one file and then given its name without replacing
/// anything. Requires ownership and a durable intent.
pub(crate) fn apply_initialize_database(
    location: &ProfileLocation,
    keys: &KeyFile,
    password: &[u8],
    options: &WriteOptions,
    relative: &str,
    layout: &str,
) -> Result<DatabaseKey> {
    crate::projection::ownership(location, keys, options)?;
    if password.len() != 32 {
        return Err(ProfileError::InvalidKeysFile);
    }
    crate::verify_profile_password(location, keys, password)?;
    let (folder, name) = relative
        .split_once('/')
        .filter(|(folder, name)| !folder.is_empty() && !name.contains('/'))
        .ok_or(ProfileError::InvalidMetadata)?;
    let directory = location.storage.join(folder);
    if !directory.exists() {
        std::fs::create_dir(&directory)?;
    }
    if std::fs::canonicalize(&directory)? != directory || !std::fs::metadata(&directory)?.is_dir() {
        return Err(ProfileError::UnsupportedFile);
    }
    let target = directory.join(name);
    if target.exists() || target.symlink_metadata().is_ok() {
        return Err(ProfileError::UnsupportedFile);
    }
    let stem = name.split('.').next().unwrap_or(name);
    let staged = wechat_platform::private_tempfile_in(&directory, &format!(".{stem}-"))?;
    let db = rusqlite::Connection::open(staged.path())?;
    let rc = unsafe {
        rusqlite::ffi::sqlite3_key(db.handle(), password.as_ptr().cast(), password.len() as i32)
    };
    if rc != rusqlite::ffi::SQLITE_OK {
        return Err(ProfileError::Database);
    }
    db.execute_batch("PRAGMA cipher_compatibility=4;PRAGMA cipher_page_size=4096;PRAGMA kdf_iter=256000;PRAGMA synchronous=FULL;")?;
    crate::initialize::enable_wal(&db)?;
    db.execute_batch(layout)?;
    let integrity: String = db.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
    if integrity != "ok" {
        return Err(ProfileError::Database);
    }
    // Same WAL layout as initialize_profile; the staged file is renamed alone.
    crate::initialize::finish_wal_database(db, staged.path())?;
    staged.as_file().sync_all()?;
    let mut page = [0u8; 4096];
    std::fs::File::open(staged.path())?.read_exact(&mut page)?;
    let mut salt = [0u8; 16];
    salt.copy_from_slice(&page[..16]);
    let raw = crate::keys::derive_key(password, &salt);
    if !crate::keys::verify_first_page(&page, raw.expose(), &salt) {
        return Err(ProfileError::KeyMismatch(relative.into()));
    }
    let key = DatabaseKey::new(
        relative.into(),
        salt,
        raw.expose()
            .try_into()
            .map_err(|_| ProfileError::InvalidKeysFile)?,
    )?;
    staged
        .persist_noclobber(&target)
        .map_err(|_| ProfileError::UnsupportedFile)?;
    wechat_platform::sync_dir(&directory)?;
    Ok(key)
}
