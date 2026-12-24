//! Reading Mini Program packages (`.wxapkg`).
//!
//! A package comes from a third party, so everything in it is untrusted. This crate checks
//! its size, file count and file names, and hands out the files as bytes. It never runs
//! them, and it doesn't use the network or write to disk.

use aes::cipher::{block_padding::NoPadding, BlockDecryptMut, KeyIvInit};
use anyhow::{ensure, Context, Result};
use std::{collections::BTreeMap, ops::Range};

/// The largest package that is downloaded or opened.
pub const MAX_PACKAGE_BYTES: usize = 32 * 1024 * 1024;
/// The most files one package may list.
const MAX_FILES: usize = 20_000;
/// The longest file name, in bytes.
const MAX_NAME_BYTES: usize = 4096;
/// Magic byte, info number, index length, data length, magic byte and file count.
const HEADER_BYTES: usize = 18;

/// What an encrypted package starts with.
const ENCRYPTED_MAGIC: &[u8] = b"V1MMWX";
/// The part after the magic that is AES encrypted. The rest is only masked.
const ENCRYPTED_HEAD_BYTES: usize = 1024;
const ENCRYPTED_SALT: &[u8] = b"saltiest";
const ENCRYPTED_IV: &[u8; 16] = b"the iv: 16 bytes";
const ENCRYPTED_ROUNDS: u32 = 1000;

/// Whether `value` is a Mini Program's public AppID: `wx` and 16 lowercase hex digits.
pub fn valid_app_id(value: &str) -> bool {
    value.len() == 18
        && value.starts_with("wx")
        && value.as_bytes()[2..]
            .iter()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(byte))
}

/// Whether the bytes start like a package, encrypted or not. It says nothing about the file
/// list, which [`Archive::open`] checks.
pub fn starts_like_package(bytes: &[u8]) -> bool {
    bytes.starts_with(ENCRYPTED_MAGIC) || has_header(bytes)
}

fn has_header(bytes: &[u8]) -> bool {
    bytes.first() == Some(&0xbe) && bytes.get(13) == Some(&0xed)
}

/// An opened package. Its files stay in memory.
pub struct Archive {
    bytes: Vec<u8>,
    /// Each file's place in `bytes`, or `None` when the package lists the name twice.
    entries: BTreeMap<String, Option<Range<usize>>>,
}

impl Archive {
    /// Decrypt the package if it is encrypted, and read its list of files.
    pub fn open(app_id: &str, bytes: Vec<u8>) -> Result<Self> {
        ensure!(valid_app_id(app_id), "Invalid Mini Program AppID");
        ensure!(
            (HEADER_BYTES..=MAX_PACKAGE_BYTES).contains(&bytes.len()),
            "Invalid Mini Program package size"
        );
        let bytes = if bytes.starts_with(ENCRYPTED_MAGIC) {
            decrypt(app_id, &bytes)?
        } else {
            bytes
        };
        let entries = entries(&bytes)?;
        Ok(Self { bytes, entries })
    }

    /// Every file, in name order. A name the package lists twice has no contents, because
    /// nothing says which of the two is meant.
    pub fn files(&self) -> impl Iterator<Item = (&str, Option<&[u8]>)> {
        self.entries.iter().map(|(name, range)| {
            let contents = range.as_ref().map(|range| &self.bytes[range.clone()]);
            (name.as_str(), contents)
        })
    }
}

/// Read the index. Two files may share the same bytes, and real packages do.
fn entries(bytes: &[u8]) -> Result<BTreeMap<String, Option<Range<usize>>>> {
    ensure!(has_header(bytes), "Invalid Mini Program package header");
    let index_end = 14usize
        .checked_add(word(bytes, 5)?)
        .context("Invalid Mini Program package bounds")?;
    let count = word(bytes, 14)?;
    ensure!(
        index_end >= HEADER_BYTES
            && index_end.checked_add(word(bytes, 9)?) == Some(bytes.len())
            && count <= MAX_FILES,
        "Invalid Mini Program package bounds"
    );
    let mut entries = BTreeMap::new();
    let mut at = HEADER_BYTES;
    for _ in 0..count {
        ensure!(at + 12 <= index_end, "Invalid Mini Program package index");
        let length = word(bytes, at)?;
        ensure!(
            (1..=MAX_NAME_BYTES).contains(&length),
            "Invalid Mini Program file name"
        );
        let name_end = at + 4 + length;
        ensure!(
            name_end + 8 <= index_end,
            "Invalid Mini Program package index"
        );
        let name = std::str::from_utf8(&bytes[at + 4..name_end])?;
        let name = name.strip_prefix('/').unwrap_or(name);
        ensure!(safe_name(name), "Unsafe Mini Program file name");
        let start = word(bytes, name_end)?;
        let size = word(bytes, name_end + 4)?;
        let end = start
            .checked_add(size)
            .filter(|end| *end <= bytes.len())
            .context("Invalid Mini Program file bounds")?;
        ensure!(
            size == 0 || start >= index_end,
            "Invalid Mini Program file bounds"
        );
        entries
            .entry(name.to_owned())
            .and_modify(|range| *range = None)
            .or_insert(Some(start..end));
        at = name_end + 8;
    }
    ensure!(at == index_end, "Invalid Mini Program package index");
    Ok(entries)
}

/// A relative path that stays inside the directory it is joined to.
fn safe_name(name: &str) -> bool {
    !name.chars().any(|c| c == '\\' || c.is_control())
        && name.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

fn word(bytes: &[u8], offset: usize) -> Result<usize> {
    let bytes = bytes
        .get(offset..offset + 4)
        .context("Truncated Mini Program package")?;
    Ok(u32::from_be_bytes(bytes.try_into()?) as usize)
}

/// Undo the encryption WeChat may deliver a package in. The key comes from the public AppID:
/// AES-256-CBC covers the first 1,024 bytes, which hold 1,023 bytes and one of padding, and
/// one character of the AppID masks the rest.
fn decrypt(app_id: &str, wrapped: &[u8]) -> Result<Vec<u8>> {
    let body = &wrapped[ENCRYPTED_MAGIC.len()..];
    ensure!(
        body.len() >= ENCRYPTED_HEAD_BYTES,
        "Truncated encrypted Mini Program package"
    );
    let (head, rest) = body.split_at(ENCRYPTED_HEAD_BYTES);
    let mut key = [0; 32];
    pbkdf2::pbkdf2_hmac::<sha1::Sha1>(
        app_id.as_bytes(),
        ENCRYPTED_SALT,
        ENCRYPTED_ROUNDS,
        &mut key,
    );
    let mut bytes = head.to_vec();
    cbc::Decryptor::<aes::Aes256>::new(&key.into(), ENCRYPTED_IV.into())
        .decrypt_padded_mut::<NoPadding>(&mut bytes)
        .map_err(|_| anyhow::anyhow!("Invalid encrypted Mini Program package"))?;
    bytes.truncate(ENCRYPTED_HEAD_BYTES - 1);
    let mask = app_id.as_bytes()[16];
    bytes.extend(rest.iter().map(|byte| byte ^ mask));
    Ok(bytes)
}

#[cfg(test)]
mod tests;
