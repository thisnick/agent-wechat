//! Encrypted media payloads kept as private files beside an account's
//! `control.sqlite`. The database row names its file; the bytes are the same
//! vault ciphertext that earlier schema versions stored in a BLOB column.
//!
//! A file is published under its final name before the row that names it
//! commits, and a replaced or released file is removed after that commit. A
//! crash can therefore leave a file that no row names, never a row whose file
//! was not written. `sweep` removes those leftovers.
use anyhow::{bail, ensure, Result};
use std::{
    collections::BTreeSet,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};
use wechat_error::codes;

const TEMPORARY: &str = ".tmp-";
const SUFFIX: &str = ".bin";

/// The directory holding one account's payload files.
pub(crate) fn directory(account_dir: &Path) -> PathBuf {
    account_dir.join("agent").join("media")
}
fn valid(name: &str) -> bool {
    name.strip_suffix(SUFFIX).is_some_and(|stem| {
        stem.len() == 32
            && stem
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}
/// Write one payload and return the file name to store in its row.
pub(crate) fn write(directory: &Path, sealed: &[u8]) -> Result<String> {
    write_with(directory, |file| Ok(file.write_all(sealed)?))
}
/// Write one payload through `fill`, which receives the empty private file, and
/// return the file name to store in its row. The file is published under its
/// final name only after `fill` succeeds and the bytes reach the disk.
pub(crate) fn write_with(
    directory: &Path,
    fill: impl FnOnce(&mut fs::File) -> Result<()>,
) -> Result<String> {
    ensure_media_directory(directory)?;
    let stem = uuid::Uuid::new_v4().simple().to_string();
    let name = format!("{stem}{SUFFIX}");
    let temporary = directory.join(format!("{TEMPORARY}{stem}"));
    let written = (|| -> Result<()> {
        let mut file = wechat_platform::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)?;
        fill(&mut file)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, directory.join(&name))?;
        wechat_platform::sync_dir(directory)?;
        Ok(())
    })();
    if let Err(error) = written {
        let _ = fs::remove_file(&temporary);
        let _ = fs::remove_file(directory.join(&name));
        return Err(error.context("cannot store media file"));
    }
    Ok(name)
}
/// Whether a payload file is still present as a regular file, without reading it.
pub(crate) fn present(directory: &Path, name: &str) -> Result<bool> {
    ensure!(valid(name), "invalid media file name");
    let access = match inspect_media_directory_for_read(directory) {
        Ok(access) => access,
        Err(error) if codes::MEDIA_NOT_CACHED.is(&error) => return Ok(false),
        Err(error) => return Err(error),
    };
    match fs::symlink_metadata(directory.join(name)) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        #[cfg(unix)]
        Err(error) if error.raw_os_error() == Some(libc::ENOTDIR) => {
            Err(anyhow::Error::new(error).context(codes::MEDIA_STORAGE_UNSAFE))
        }
        Err(error) => Err(error.into()),
        Ok(metadata) => {
            let is_regular = metadata.is_file() && !wechat_platform::is_link(&metadata);
            if access == ReadDirectoryAccess::SymlinkReadOnly {
                Ok(is_regular)
            } else {
                ensure!(is_regular, codes::MEDIA_STORAGE_UNSAFE);
                Ok(true)
            }
        }
    }
}
/// Read one payload. A file that was deleted is reported as `media_not_cached`;
/// nothing is downloaded or rebuilt to replace it.
pub(crate) fn read(directory: &Path, name: &str) -> Result<Vec<u8>> {
    let mut sealed = vec![];
    open(directory, name)?.read_to_end(&mut sealed)?;
    Ok(sealed)
}
/// Open one payload for streaming, with the same checks as [`read`].
///
/// An existing regular payload file owned by this user with open permissions
/// (such as mode `0644`) is tightened in place through the opened handle when
/// `agent/media` is a normal owned directory. When `agent/media` is a symlink,
/// already-private files remain readable with the same leaf checks and nothing
/// is repaired through the link. Symlinks at the payload leaf, non-regular
/// files, hard-linked files with open permissions, and entries owned by
/// another user are refused with [`codes::MEDIA_STORAGE_UNSAFE`].
pub(crate) fn open(directory: &Path, name: &str) -> Result<fs::File> {
    ensure!(valid(name), "invalid media file name");
    let access = inspect_media_directory_for_read(directory)?;
    let path = directory.join(name);
    match fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            bail!(codes::MEDIA_NOT_CACHED)
        }
        #[cfg(unix)]
        Err(error) if error.raw_os_error() == Some(libc::ENOTDIR) => {
            return Err(anyhow::Error::new(error).context(codes::MEDIA_STORAGE_UNSAFE));
        }
        Err(error) => return Err(error.into()),
        Ok(metadata) => ensure!(
            metadata.is_file() && !wechat_platform::is_link(&metadata),
            codes::MEDIA_STORAGE_UNSAFE
        ),
    }
    let file = open_media_file_nofollow(&path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && wechat_platform::same_path_file(&path, &file)?,
        codes::MEDIA_STORAGE_UNSAFE
    );
    if !wechat_platform::private_file(&file)? {
        // Never tighten permissions through a symlinked media directory.
        ensure!(
            access == ReadDirectoryAccess::OwnedDirectory,
            codes::MEDIA_STORAGE_UNSAFE
        );
        tighten_media_file(&file)?;
        ensure!(
            wechat_platform::private_file(&file)? && wechat_platform::same_path_file(&path, &file)?,
            codes::MEDIA_STORAGE_UNSAFE
        );
    }
    Ok(file)
}
/// Strip any trailing path separator lexically so `lstat` and `O_NOFOLLOW`
/// always inspect the final path component instead of resolving a symlink.
fn normalize_directory_path(directory: &Path) -> PathBuf {
    directory.components().collect()
}
/// Ensure `directory` (`agent/media`) exists and is private to this user.
///
/// `wechat_platform::private_dir` keeps its strict refusal for `dataDir` and
/// control databases. When `agent/media` already exists with group or other
/// access and is owned by this user, tighten only that directory through an
/// opened handle (no path-based chmod, no recursion). Symlinks,
/// non-directories, and foreign-owned directories are refused with
/// [`codes::MEDIA_STORAGE_UNSAFE`].
fn ensure_media_directory(directory: &Path) -> Result<()> {
    let directory = normalize_directory_path(directory);
    match wechat_platform::private_dir(&directory) {
        Ok(()) => Ok(()),
        Err(initial) => tighten_media_directory(&directory, initial),
    }
}
#[cfg(unix)]
fn tighten_media_directory(directory: &Path, initial: std::io::Error) -> Result<()> {
    tighten_media_directory_for_owner(directory, initial, unsafe { libc::geteuid() })
}
#[cfg(unix)]
fn tighten_media_directory_for_owner(
    directory: &Path,
    initial: std::io::Error,
    expected_uid: u32,
) -> Result<()> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};

    let dir = match fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
        .open(directory)
    {
        Ok(dir) => dir,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if fs::symlink_metadata(directory).is_ok_and(|meta| meta.is_symlink()) {
                return Err(anyhow::Error::new(error).context(codes::MEDIA_STORAGE_UNSAFE));
            }
            return Err(initial.into());
        }
        Err(error) if matches!(error.raw_os_error(), Some(libc::ELOOP | libc::ENOTDIR)) => {
            return Err(anyhow::Error::new(error).context(codes::MEDIA_STORAGE_UNSAFE));
        }
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            if let Ok(meta) = fs::symlink_metadata(directory) {
                if meta.is_symlink()
                    || !meta.is_dir()
                    || meta.uid() != expected_uid
                    || meta.mode() & 0o077 != 0
                {
                    return Err(anyhow::Error::new(error).context(codes::MEDIA_STORAGE_UNSAFE));
                }
            }
            return Err(error.into());
        }
        Err(error) => return Err(error.into()),
    };

    let meta = dir.metadata()?;
    if !meta.is_dir() || meta.uid() != expected_uid {
        bail!(codes::MEDIA_STORAGE_UNSAFE);
    }
    if meta.mode() & 0o077 != 0 {
        dir.set_permissions(fs::Permissions::from_mode(0o700))
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::PermissionDenied {
                    anyhow::Error::new(error).context(codes::MEDIA_STORAGE_UNSAFE)
                } else {
                    error.into()
                }
            })?;
    }
    let updated = dir.metadata()?;
    if !updated.is_dir() || updated.uid() != expected_uid || updated.mode() & 0o077 != 0 {
        bail!(codes::MEDIA_STORAGE_UNSAFE);
    }
    if !wechat_platform::same_path_file(directory, &dir)? {
        bail!(codes::MEDIA_STORAGE_UNSAFE);
    }
    Ok(())
}
#[cfg(windows)]
fn tighten_media_directory(directory: &Path, initial: std::io::Error) -> Result<()> {
    let meta = match fs::symlink_metadata(directory) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(initial.into());
        }
        Err(error) => return Err(error.into()),
    };
    if wechat_platform::is_link(&meta) || !meta.is_dir() {
        bail!(codes::MEDIA_STORAGE_UNSAFE);
    }
    match wechat_platform::owned_path(directory) {
        Ok(true) => {}
        Ok(false) => bail!(codes::MEDIA_STORAGE_UNSAFE),
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            return Err(anyhow::Error::new(error).context(codes::MEDIA_STORAGE_UNSAFE));
        }
        Err(error) => return Err(error.into()),
    }
    match wechat_platform::protect_path(directory, true) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            return Err(anyhow::Error::new(error).context(codes::MEDIA_STORAGE_UNSAFE));
        }
        Err(error) => return Err(error.into()),
    }
    match wechat_platform::private_dir(directory) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            Err(anyhow::Error::new(error).context(codes::MEDIA_STORAGE_UNSAFE))
        }
        Err(error) => Err(error.into()),
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum ReadDirectoryAccess {
    /// `agent/media` is a normal directory owned by this user; open single-link
    /// regular payload files may be tightened in place on read.
    OwnedDirectory,
    /// `agent/media` is a symlink/reparse point; already-private payload files
    /// remain readable with leaf checks, without tightening or modifying
    /// anything through the link.
    SymlinkReadOnly,
}
fn inspect_media_directory_for_read(directory: &Path) -> Result<ReadDirectoryAccess> {
    let directory = normalize_directory_path(directory);
    match fs::symlink_metadata(&directory) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            bail!(codes::MEDIA_NOT_CACHED)
        }
        Err(error) => Err(error.into()),
        Ok(metadata) => {
            if wechat_platform::is_link(&metadata) {
                return Ok(ReadDirectoryAccess::SymlinkReadOnly);
            }
            ensure!(metadata.is_dir(), codes::MEDIA_STORAGE_UNSAFE);
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                ensure!(
                    metadata.uid() == unsafe { libc::geteuid() },
                    codes::MEDIA_STORAGE_UNSAFE
                );
            }
            #[cfg(windows)]
            match wechat_platform::owned_path(&directory) {
                Ok(true) => {}
                Ok(false) => bail!(codes::MEDIA_STORAGE_UNSAFE),
                Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                    return Err(anyhow::Error::new(error).context(codes::MEDIA_STORAGE_UNSAFE));
                }
                Err(error) => return Err(error.into()),
            }
            Ok(ReadDirectoryAccess::OwnedDirectory)
        }
    }
}
fn verify_owned_media_directory(directory: &Path) -> Result<()> {
    match inspect_media_directory_for_read(directory)? {
        ReadDirectoryAccess::OwnedDirectory => Ok(()),
        ReadDirectoryAccess::SymlinkReadOnly => bail!(codes::MEDIA_STORAGE_UNSAFE),
    }
}
fn open_media_file_nofollow(path: &Path) -> Result<fs::File> {
    #[cfg(unix)]
    let opened = {
        use std::os::unix::fs::OpenOptionsExt;
        fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
    };
    #[cfg(windows)]
    let opened = wechat_platform::OpenOptions::new().read(true).open(path);

    match opened {
        Ok(file) => Ok(file),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            bail!(codes::MEDIA_NOT_CACHED)
        }
        Err(error) => Err(map_open_file_error(path, error)),
    }
}
fn map_open_file_error(path: &Path, error: std::io::Error) -> anyhow::Error {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if error.raw_os_error() == Some(libc::ELOOP) {
            return anyhow::Error::new(error).context(codes::MEDIA_STORAGE_UNSAFE);
        }
        if error.kind() == std::io::ErrorKind::PermissionDenied {
            if let Ok(meta) = fs::symlink_metadata(path) {
                if meta.is_symlink()
                    || !meta.is_file()
                    || meta.uid() != unsafe { libc::geteuid() }
                    || meta.mode() & 0o077 != 0
                {
                    return anyhow::Error::new(error).context(codes::MEDIA_STORAGE_UNSAFE);
                }
            }
        }
    }
    #[cfg(windows)]
    {
        let _ = path;
        if error.kind() == std::io::ErrorKind::PermissionDenied {
            return anyhow::Error::new(error).context(codes::MEDIA_STORAGE_UNSAFE);
        }
    }
    anyhow::Error::new(error).context("cannot open media file")
}
#[cfg(unix)]
fn tighten_media_file(file: &fs::File) -> Result<()> {
    tighten_media_file_for_owner(file, unsafe { libc::geteuid() })
}
#[cfg(unix)]
fn tighten_media_file_for_owner(file: &fs::File, expected_uid: u32) -> Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.uid() == expected_uid && meta.nlink() == 1,
        codes::MEDIA_STORAGE_UNSAFE
    );
    if meta.mode() & 0o077 != 0 {
        file.set_permissions(fs::Permissions::from_mode(0o600))
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::PermissionDenied {
                    anyhow::Error::new(error).context(codes::MEDIA_STORAGE_UNSAFE)
                } else {
                    error.into()
                }
            })?;
    }
    Ok(())
}
#[cfg(windows)]
fn tighten_media_file(file: &fs::File) -> Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
    };

    let meta = file.metadata()?;
    ensure!(meta.is_file(), codes::MEDIA_STORAGE_UNSAFE);
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    ensure!(info.nNumberOfLinks == 1, codes::MEDIA_STORAGE_UNSAFE);
    match wechat_platform::protect(file) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            Err(anyhow::Error::new(error).context(codes::MEDIA_STORAGE_UNSAFE))
        }
        Err(error) => Err(error.into()),
    }
}
/// Remove a file whose row no longer names it. A missing file is not an error.
pub(crate) fn remove(directory: &Path, name: &str) {
    if valid(name) && verify_owned_media_directory(directory).is_ok() {
        let _ = fs::remove_file(directory.join(name));
    }
}
fn is_ours(name: &str) -> bool {
    name.starts_with(TEMPORARY) || valid(name)
}
fn is_sweepable(name: &str, referenced: &BTreeSet<String>) -> bool {
    name.starts_with(TEMPORARY) || (valid(name) && !referenced.contains(name))
}
/// Remove every payload or unfinished temporary file that `referenced` does not
/// name. Entries this module did not create are left alone.
pub(crate) fn sweep(directory: &Path, referenced: &BTreeSet<String>) -> Result<usize> {
    match verify_owned_media_directory(directory) {
        Ok(()) => {}
        Err(error) if codes::MEDIA_NOT_CACHED.is(&error) => return Ok(0),
        Err(error) => return Err(error),
    }
    let entries = match fs::read_dir(directory) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        entries => entries?,
    };
    let mut removed = 0;
    for entry in entries {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if is_sweepable(&name, referenced)
            && entry.file_type()?.is_file()
            && fs::remove_file(entry.path()).is_ok()
        {
            removed += 1;
        }
    }
    Ok(removed)
}
/// Count payload and temporary files in `directory` that `referenced` does not
/// name, without modifying anything on disk.
pub(crate) fn count_sweepable(directory: &Path, referenced: &BTreeSet<String>) -> Result<usize> {
    match verify_owned_media_directory(directory) {
        Ok(()) => {}
        Err(error) if codes::MEDIA_NOT_CACHED.is(&error) => return Ok(0),
        Err(error) => return Err(error),
    }
    let entries = match fs::read_dir(directory) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        entries => entries?,
    };
    let mut count = 0;
    for entry in entries {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if is_sweepable(&name, referenced) && entry.file_type()?.is_file() {
            count += 1;
        }
    }
    Ok(count)
}
/// Count all payload and temporary files owned by this module in `directory`.
pub(crate) fn count_ours(directory: &Path) -> Result<usize> {
    match verify_owned_media_directory(directory) {
        Ok(()) => {}
        Err(error) if codes::MEDIA_NOT_CACHED.is(&error) => return Ok(0),
        Err(error) => return Err(error),
    }
    let entries = match fs::read_dir(directory) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        entries => entries?,
    };
    let mut count = 0;
    for entry in entries {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if is_ours(&name) && entry.file_type()?.is_file() {
            count += 1;
        }
    }
    Ok(count)
}

#[cfg(test)]
#[path = "media_files_tests.rs"]
mod tests;
