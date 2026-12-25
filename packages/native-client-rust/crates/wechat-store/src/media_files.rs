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
    // Payloads are re-creatable and only this account reads them, so an
    // existing directory the system left world-readable is tightened rather
    // than refused. Refusing here surfaced as an instant HTTP 500 at offset 0
    // of every multipart write until the tree was chmodded by hand. Security
    // critical roots keep the strict `private_dir` behaviour.
    wechat_platform::adopt_private_dir(directory)?;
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
}
