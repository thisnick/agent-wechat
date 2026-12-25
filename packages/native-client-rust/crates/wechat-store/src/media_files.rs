//! Encrypted media payloads kept as private files beside an account's
//! `control.sqlite`. The database row names its file; the bytes are the same
//! vault ciphertext that earlier schema versions stored in a BLOB column.
//!
//! A file is published under its final name before the row that names it
//! commits, and a replaced or released file is removed after that commit. A
//! crash can therefore leave a file that no row names, never a row whose file
//! was not written. `sweep` removes those leftovers.
use anyhow::{bail, ensure, Context, Result};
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
    adopt(directory)?;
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
    match fs::symlink_metadata(directory.join(name)) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
        Ok(metadata) => Ok(metadata.is_file() && !wechat_platform::is_link(&metadata)),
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
pub(crate) fn open(directory: &Path, name: &str) -> Result<fs::File> {
    ensure!(valid(name), "invalid media file name");
    let path = directory.join(name);
    match fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            bail!(codes::MEDIA_NOT_CACHED)
        }
        Err(error) => return Err(error.into()),
        Ok(metadata) => ensure!(
            metadata.is_file() && !wechat_platform::is_link(&metadata),
            "media file must be a regular file"
        ),
    }
    let file = wechat_platform::OpenOptions::new()
        .read(true)
        .open(&path)
        .context("cannot open media file")?;
    ensure!(
        wechat_platform::private_file(&file)? && wechat_platform::same_path_file(&path, &file)?,
        "media file must be private and stable"
    );
    Ok(file)
}
/// Remove a file whose row no longer names it. A missing file is not an error.
pub(crate) fn remove(directory: &Path, name: &str) {
    if valid(name) {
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

/// Make the payload directory exist and be private.
///
/// `private_dir` refuses a directory that already exists with group or other
/// access, and that refusal must stay: it is what protects the store root and
/// the control databases. Payload files are re-creatable and only this account
/// reads them, so a directory an older build or the system left public is
/// tightened here instead. Refusing it surfaced as an instant HTTP 500 at
/// offset 0 of every multipart write until someone chmodded the tree by hand.
fn adopt(directory: &Path) -> Result<()> {
    match wechat_platform::private_dir(directory) {
        Ok(()) => Ok(()),
        Err(error) => {
            // Take over only an existing directory this user owns. A link, a
            // missing path or another owner's directory keeps the original
            // refusal instead of being rewritten.
            let takeable =
                wechat_platform::owned_path(directory).unwrap_or(false) && directory.is_dir();
            if !takeable {
                return Err(error.into());
            }
            wechat_platform::protect_path(directory, true)?;
            wechat_platform::private_dir(directory)?;
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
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
    #[test]
    #[cfg(unix)]
    fn a_public_payload_directory_is_tightened_instead_of_refused() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let temp = tempfile::tempdir().unwrap();
        let directory = temp.path().join("agent").join("media");
        fs::create_dir_all(&directory).unwrap();
        // An older build or the system can leave the payload directory with
        // group or other access. Writing must take it over, not fail: refusing
        // it surfaced as an instant 500 at offset 0 of every multipart write.
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o755)).unwrap();
        let name = write(&directory, b"sealed").unwrap();
        assert_eq!(read(&directory, &name).unwrap(), b"sealed");
        assert_eq!(
            fs::symlink_metadata(&directory).unwrap().mode() & 0o777,
            0o700
        );
    }
    #[test]
    #[cfg(unix)]
    fn a_payload_directory_that_is_a_symlink_is_still_refused() {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir().unwrap();
        let outside = temp.path().join("outside");
        fs::create_dir(&outside).unwrap();
        let directory = temp.path().join("media");
        symlink(&outside, &directory).unwrap();
        assert!(write(&directory, b"sealed").is_err());
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
    }
}
