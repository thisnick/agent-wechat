//! Official Favorites media cache under `<account_dir>/business/favorite/`.
//!
//! The official client stores downloaded Favorites attachments under
//! `business/favorite/{data|thumb}/<file_id[0..2]>/<file_id>` (no file
//! extension), where `file_id` is the 32-character lowercase hex MD5 of
//! `<dataid><fullmd5>_data` (or `_data_md` for Markdown notes, or
//! `<dataid><thumbfullmd5>_thumb` for thumbnails). Every file in `data/` and
//! `thumb/` uses WeChat 4.x V2 at-rest encryption with the account's
//! [`ImageDatKey`]: a 15-byte header (`\x07\x08V2\x08\x07`, little-endian AES
//! plaintext length `min(len, 1024)`, little-endian XOR tail length
//! `min(len - aes_len, 1 MiB)`, control byte `1`), followed by the AES-128-ECB
//! PKCS#7 head, raw unencrypted middle, and single-byte XORed tail.
//!
//! Writes and reads stream in fixed-size steps so files up to
//! [`MAX_FAVORITE_MEDIA_BYTES`] (512 MiB) and arbitrary byte ranges stay
//! bounded in memory.
use crate::{
    ImageDatKey, KeyFile, MediaPayload, ProfileError, ProfileLocation, ProfileReader, Result,
    WriteOptions,
};
use aes::Aes128;
use cipher::{generic_array::GenericArray, BlockDecrypt, BlockEncrypt, KeyInit};
use md5::{Digest, Md5};
use sha2::Sha256;
use std::{
    fs,
    io::{self, Read, Seek, SeekFrom, Write},
    path::Path,
    time::SystemTime,
};
use zeroize::Zeroizing;

const V2_MAGIC: &[u8; 6] = b"\x07\x08V2\x08\x07";
const V2_HEADER_LEN: usize = 15;
const V2_CONTROL_BYTE: u8 = 1;
const V2_AES_HEAD_MAX: u64 = 1024;
const V2_XOR_TAIL_MAX: u64 = 1024 * 1024;
const STREAM_STEP: usize = 256 * 1024;

/// Largest Favorites attachment cached in the official profile (512 MiB).
pub const MAX_FAVORITE_MEDIA_BYTES: usize = 512 * 1024 * 1024;

/// Subdirectory under `business/favorite/` holding one copy of a Favorites
/// attachment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum FavoriteMediaSlot {
    /// Full data copy (`business/favorite/data/<file_id[0..2]>/<file_id>`).
    Data,
    /// Thumbnail copy (`business/favorite/thumb/<file_id[0..2]>/<file_id>`).
    Thumb,
}

impl FavoriteMediaSlot {
    fn folder(self) -> &'static str {
        match self {
            Self::Data => "data",
            Self::Thumb => "thumb",
        }
    }
}

/// Verified metadata of one Favorites attachment already present in the
/// official profile cache.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedFavoriteMedia {
    /// Relative path under the account directory.
    pub relative_path: String,
    /// Verified plaintext size in bytes.
    pub byte_length: u64,
    /// Plaintext MD5, lowercase hex.
    pub md5: String,
    /// Plaintext SHA-256, lowercase hex.
    pub sha256: String,
    /// Underlying encrypted file size on disk, used to detect external changes.
    pub file_length: u64,
    /// Underlying file modification time, used to detect external changes.
    pub modified: SystemTime,
}

/// An opened Favorites cache entry positioned for streaming decryption of the
/// whole file or one inclusive byte range.
pub struct OpenedFavoriteMedia {
    /// Streaming V2 decryptor reading only the selected byte range.
    pub reader: FavoriteMediaReader,
    /// Relative path under the account directory.
    pub relative_path: String,
    /// Underlying encrypted file size on disk.
    pub file_length: u64,
    /// Total plaintext size in bytes.
    pub byte_length: u64,
    /// Underlying file modification time.
    pub modified: SystemTime,
}

/// Streaming reader that decrypts a WeChat 4.x V2 Favorites cache file in
/// O(1) memory, supporting both full reads and arbitrary byte ranges.
pub struct FavoriteMediaReader {
    file: fs::File,
    head: Zeroizing<Vec<u8>>,
    data_offset: u64,
    tail_start: u64,
    start: u64,
    pos: u64,
    end: u64,
    xor_key: u8,
}

impl Seek for FavoriteMediaReader {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        let length = self.end - self.start;
        let current = self.pos - self.start;
        let next = match from {
            SeekFrom::Start(offset) => offset,
            SeekFrom::End(delta) => (length as i128)
                .checked_add(i128::from(delta))
                .and_then(|v| u64::try_from(v).ok())
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid seek"))?,
            SeekFrom::Current(delta) => (current as i128)
                .checked_add(i128::from(delta))
                .and_then(|v| u64::try_from(v).ok())
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid seek"))?,
        };
        self.pos = self.start.saturating_add(next).min(self.end);
        Ok(self.pos - self.start)
    }
}

impl Read for FavoriteMediaReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.end || buf.is_empty() {
            return Ok(0);
        }
        let max_take = ((self.end - self.pos) as usize).min(buf.len());
        let head_len = self.head.len() as u64;
        if self.pos < head_len {
            let start = self.pos as usize;
            let count = max_take.min(self.head.len() - start);
            buf[..count].copy_from_slice(&self.head[start..start + count]);
            self.pos += count as u64;
            return Ok(count);
        }
        let file_pos = self.data_offset + (self.pos - head_len);
        self.file.seek(SeekFrom::Start(file_pos))?;
        let in_tail = self.pos >= self.tail_start;
        let limit = if in_tail {
            max_take
        } else {
            max_take.min((self.tail_start - self.pos) as usize)
        };
        let read = loop {
            match self.file.read(&mut buf[..limit]) {
                Ok(0) => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "truncated favorite media cache file",
                    ));
                }
                Ok(n) => break n,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
        };
        if in_tail {
            for byte in &mut buf[..read] {
                *byte ^= self.xor_key;
            }
        }
        self.pos += read as u64;
        Ok(read)
    }
}

/// Relative path of one Favorites cache file under the account directory:
/// `business/favorite/{data|thumb}/<file_id[0..2]>/<file_id>`.
///
/// Fails with [`ProfileError::InvalidMetadata`] when `file_id` is not a
/// 32-character lowercase hex MD5.
pub fn favorite_media_path(slot: FavoriteMediaSlot, file_id: &str) -> Result<String> {
    if file_id.len() != 32
        || !file_id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(ProfileError::InvalidMetadata);
    }
    Ok(format!(
        "business/favorite/{}/{}/{}",
        slot.folder(),
        &file_id[..2],
        file_id
    ))
}

/// Write verified Favorites attachment bytes into the official V2 cache under
/// `business/favorite/{data|thumb}/<file_id[0..2]>/<file_id>`.
///
/// Requires exclusive profile ownership, a durable intent ID, and the account's
/// `image_dat` key. Returns `Ok(true)` when a new cache file was published,
/// `Ok(false)` when an existing file already held the exact same plaintext, and
/// `Err(ProfileError::SourceChanged)` if an existing file disagrees.
pub fn apply_favorite_media(
    location: &ProfileLocation,
    keys: &KeyFile,
    slot: FavoriteMediaSlot,
    file_id: &str,
    payload: MediaPayload<'_>,
    options: &WriteOptions,
) -> Result<bool> {
    crate::projection::ownership(location, keys, options)?;
    let key = keys
        .image_dat
        .as_ref()
        .ok_or(ProfileError::ImageKeyUnavailable)?;
    let plain_len = payload.len();
    if plain_len == 0 || plain_len > MAX_FAVORITE_MEDIA_BYTES as u64 {
        return Err(ProfileError::ResourceLimit);
    }
    let relative = favorite_media_path(slot, file_id)?;
    let target = location.root.join(&relative);
    let parent = ensure_cache_directories(&location.root, &target)?;
    if fs::symlink_metadata(&target).is_ok() {
        return if existing_matches(&location.root, Path::new(&relative), key, payload)? {
            Ok(false)
        } else {
            Err(ProfileError::SourceChanged)
        };
    }
    let mut temp = wechat_platform::private_tempfile_in(parent, ".wx-fav-")?;
    {
        let mut output = io::BufWriter::with_capacity(STREAM_STEP, &mut temp);
        encode_v2_payload(payload, plain_len, key, &mut output)?;
        output.flush()?;
    }
    temp.as_file().sync_all()?;
    temp.persist_noclobber(&target)
        .map_err(|e| ProfileError::Io(e.error))?;
    wechat_platform::sync_dir(parent)?;
    Ok(true)
}

impl ProfileReader {
    /// Verify one Favorites attachment already cached in the official profile
    /// (`business/favorite/{data|thumb}/<file_id[0..2]>/<file_id>`), decrypting
    /// and hashing it in fixed-size steps. Returns [`ProfileError::NotCached`]
    /// when no file is present.
    pub fn verified_favorite_media(
        &self,
        slot: FavoriteMediaSlot,
        file_id: &str,
    ) -> Result<VerifiedFavoriteMedia> {
        let opened = self.open_favorite_media(slot, file_id, None)?;
        let relative = opened.relative_path;
        let path = self.snapshot.location.root.join(&relative);
        let mut reader = opened.reader;
        let (mut md5, mut sha256) = (Md5::new(), Sha256::new());
        let mut read_len = 0u64;
        let mut buf = vec![0u8; STREAM_STEP];
        loop {
            let n = match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error.into()),
            };
            md5.update(&buf[..n]);
            sha256.update(&buf[..n]);
            read_len += n as u64;
        }
        let after = reader.file.metadata()?;
        if read_len != opened.byte_length
            || after.len() != opened.file_length
            || after.modified()? != opened.modified
            || !wechat_platform::same_path_file(&path, &reader.file)?
        {
            return Err(ProfileError::SourceChanged);
        }
        Ok(VerifiedFavoriteMedia {
            relative_path: relative,
            byte_length: opened.byte_length,
            md5: hex::encode(md5.finalize()),
            sha256: hex::encode(sha256.finalize()),
            file_length: opened.file_length,
            modified: opened.modified,
        })
    }

    /// Open a cached Favorites attachment for streaming decryption of either
    /// the whole file (`range = None`) or one inclusive plaintext byte range.
    pub fn open_favorite_media(
        &self,
        slot: FavoriteMediaSlot,
        file_id: &str,
        range: Option<(u64, u64)>,
    ) -> Result<OpenedFavoriteMedia> {
        let key = self
            .snapshot
            .keys
            .image_dat
            .as_ref()
            .ok_or(ProfileError::ImageKeyUnavailable)?;
        let relative = favorite_media_path(slot, file_id)?;
        let (reader, file_length, byte_length, modified) = open_v2_reader(
            &self.snapshot.location.root,
            Path::new(&relative),
            key,
            range,
        )?;
        Ok(OpenedFavoriteMedia {
            reader,
            relative_path: relative,
            file_length,
            byte_length,
            modified,
        })
    }
}

fn ensure_cache_directories<'a>(root: &Path, target: &'a Path) -> Result<&'a Path> {
    let parent = target.parent().ok_or(ProfileError::InvalidMetadata)?;
    let mut here = root.to_path_buf();
    for component in parent
        .strip_prefix(root)
        .map_err(|_| ProfileError::InvalidMetadata)?
        .components()
    {
        here.push(component.as_os_str());
        match fs::symlink_metadata(&here) {
            Ok(meta) => {
                if !meta.is_dir() || wechat_platform::is_link(&meta) {
                    return Err(ProfileError::UnsupportedFile);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                fs::create_dir(&here)?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    fs::set_permissions(&here, fs::Permissions::from_mode(0o700))?;
                }
                wechat_platform::sync_dir(here.parent().ok_or(ProfileError::InvalidMetadata)?)?;
            }
            Err(error) => return Err(error.into()),
        }
    }
    Ok(parent)
}

fn open_regular_readonly(path: &Path) -> io::Result<fs::File> {
    let mut opts = wechat_platform::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    opts.open(path)
}

fn read_retry_interrupted(reader: &mut dyn Read, buf: &mut [u8]) -> io::Result<usize> {
    loop {
        match reader.read(buf) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            other => return other,
        }
    }
}

fn encode_v2_payload(
    payload: MediaPayload<'_>,
    plain_len: u64,
    key: &ImageDatKey,
    output: &mut dyn Write,
) -> Result<()> {
    match payload {
        MediaPayload::Bytes(mut bytes) => {
            if bytes.len() as u64 != plain_len {
                return Err(ProfileError::SourceChanged);
            }
            encode_v2_stream(&mut bytes, plain_len, key, output)
        }
        MediaPayload::File { path, length } => {
            if length != plain_len {
                return Err(ProfileError::SourceChanged);
            }
            let mut file = open_regular_readonly(path)?;
            if file.metadata()?.len() != plain_len {
                return Err(ProfileError::SourceChanged);
            }
            encode_v2_stream(&mut file, plain_len, key, output)?;
            if file.metadata()?.len() != plain_len {
                return Err(ProfileError::SourceChanged);
            }
            Ok(())
        }
    }
}

fn encode_v2_stream(
    input: &mut dyn Read,
    plain_len: u64,
    key: &ImageDatKey,
    output: &mut dyn Write,
) -> Result<()> {
    let aes_plain = plain_len.min(V2_AES_HEAD_MAX) as usize;
    let xor_bytes = (plain_len - aes_plain as u64).min(V2_XOR_TAIL_MAX);
    let middle_bytes = plain_len - aes_plain as u64 - xor_bytes;
    let cipher_bytes = (aes_plain / 16 + 1) * 16;

    let mut head = Zeroizing::new(vec![0u8; cipher_bytes]);
    read_exact_source(input, &mut head[..aes_plain])?;
    let pad = (cipher_bytes - aes_plain) as u8;
    head[aes_plain..].fill(pad);
    let cipher = Aes128::new_from_slice(key.aes.expose()).map_err(|_| ProfileError::InvalidDat)?;
    for block in head.chunks_exact_mut(16) {
        cipher.encrypt_block(GenericArray::from_mut_slice(block));
    }

    output.write_all(V2_MAGIC)?;
    output.write_all(&(aes_plain as u32).to_le_bytes())?;
    output.write_all(&(xor_bytes as u32).to_le_bytes())?;
    output.write_all(&[V2_CONTROL_BYTE])?;
    output.write_all(&head)?;

    let mut buf = vec![0u8; STREAM_STEP];
    copy_region(input, output, &mut buf, middle_bytes, None)?;
    copy_region(input, output, &mut buf, xor_bytes, Some(key.xor))?;

    // Refuse a source that grew past `plain_len`.
    let mut extra = [0u8; 1];
    if read_retry_interrupted(input, &mut extra)? != 0 {
        return Err(ProfileError::SourceChanged);
    }
    Ok(())
}

fn read_exact_source(input: &mut dyn Read, mut dst: &mut [u8]) -> Result<()> {
    while !dst.is_empty() {
        match input.read(dst) {
            Ok(0) => return Err(ProfileError::SourceChanged),
            Ok(n) => dst = &mut dst[n..],
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

fn copy_region(
    input: &mut dyn Read,
    output: &mut dyn Write,
    buf: &mut [u8],
    mut remaining: u64,
    xor: Option<u8>,
) -> Result<()> {
    while remaining > 0 {
        let take = (remaining as usize).min(buf.len());
        let read = match input.read(&mut buf[..take]) {
            Ok(0) => return Err(ProfileError::SourceChanged),
            Ok(n) => n,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.into()),
        };
        if let Some(xor_byte) = xor {
            for byte in &mut buf[..read] {
                *byte ^= xor_byte;
            }
        }
        output.write_all(&buf[..read])?;
        remaining -= read as u64;
    }
    Ok(())
}

fn open_v2_reader(
    root: &Path,
    relative: &Path,
    key: &ImageDatKey,
    range: Option<(u64, u64)>,
) -> Result<(FavoriteMediaReader, u64, u64, SystemTime)> {
    let path = root.join(relative);
    let components = relative.components().collect::<Vec<_>>();
    let mut current = root.to_path_buf();
    for (idx, component) in components.iter().enumerate() {
        current.push(component.as_os_str());
        let meta = match fs::symlink_metadata(&current) {
            Ok(meta) => meta,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(ProfileError::NotCached);
            }
            Err(error) => return Err(error.into()),
        };
        let is_leaf = idx + 1 == components.len();
        if wechat_platform::is_link(&meta)
            || (is_leaf && !meta.is_file())
            || (!is_leaf && !meta.is_dir())
        {
            return Err(ProfileError::UnsupportedFile);
        }
    }
    let max_encoded = MAX_FAVORITE_MEDIA_BYTES as u64 + 31;
    let mut file = open_regular_readonly(&path).map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            ProfileError::NotCached
        } else {
            ProfileError::Io(error)
        }
    })?;
    let before = file.metadata()?;
    let file_length = before.len();
    if !before.is_file() || !wechat_platform::same_path_file(&path, &file)? {
        return Err(ProfileError::SourceChanged);
    }
    if file_length < V2_HEADER_LEN as u64 || file_length > max_encoded {
        return Err(ProfileError::InvalidDat);
    }
    let mut header = [0u8; V2_HEADER_LEN];
    file.read_exact(&mut header)
        .map_err(|_| ProfileError::InvalidDat)?;
    if &header[..6] != V2_MAGIC || header[14] != V2_CONTROL_BYTE {
        return Err(ProfileError::InvalidDat);
    }
    let aes_plain = u32::from_le_bytes(header[6..10].try_into().unwrap()) as usize;
    let xor_bytes = u32::from_le_bytes(header[10..14].try_into().unwrap()) as u64;
    if aes_plain == 0 || aes_plain > crate::MAX_DAT_PLAINTEXT_BYTES {
        return Err(ProfileError::InvalidDat);
    }
    let cipher_bytes = (aes_plain / 16 + 1) * 16;
    let data_offset = (V2_HEADER_LEN + cipher_bytes) as u64;
    if file_length < data_offset || file_length - data_offset < xor_bytes {
        return Err(ProfileError::InvalidDat);
    }
    let plain_len = aes_plain as u64 + (file_length - data_offset);
    if plain_len > MAX_FAVORITE_MEDIA_BYTES as u64 {
        return Err(ProfileError::ResourceLimit);
    }
    let mut head = Zeroizing::new(vec![0u8; cipher_bytes]);
    file.read_exact(&mut head)
        .map_err(|_| ProfileError::InvalidDat)?;
    let cipher = Aes128::new_from_slice(key.aes.expose()).map_err(|_| ProfileError::InvalidDat)?;
    for block in head.chunks_exact_mut(16) {
        cipher.decrypt_block(GenericArray::from_mut_slice(block));
    }
    let pad = usize::from(*head.last().ok_or(ProfileError::InvalidDat)?);
    if !(1..=16).contains(&pad)
        || pad > head.len()
        || head[head.len() - pad..]
            .iter()
            .any(|b| usize::from(*b) != pad)
    {
        return Err(ProfileError::InvalidDat);
    }
    let unpadded_len = head.len() - pad;
    head.truncate(unpadded_len);
    if head.len() != aes_plain {
        return Err(ProfileError::InvalidDat);
    }
    let (pos, end) = match range {
        Some((start, end_inclusive)) => {
            if start > end_inclusive || end_inclusive >= plain_len {
                return Err(ProfileError::InvalidQuery);
            }
            (start, end_inclusive + 1)
        }
        None => (0, plain_len),
    };
    Ok((
        FavoriteMediaReader {
            file,
            head,
            data_offset,
            tail_start: plain_len - xor_bytes,
            start: pos,
            pos,
            end,
            xor_key: key.xor,
        },
        file_length,
        plain_len,
        before.modified()?,
    ))
}

fn existing_matches(
    root: &Path,
    relative: &Path,
    key: &ImageDatKey,
    payload: MediaPayload<'_>,
) -> Result<bool> {
    let (mut existing, _, plain_len, _) = match open_v2_reader(root, relative, key, None) {
        Ok(opened) => opened,
        Err(ProfileError::InvalidDat) => return Ok(false),
        Err(error) => return Err(error),
    };
    if plain_len != payload.len() {
        return Ok(false);
    }
    let mut expected = payload.reader()?;
    let (mut a, mut b) = (vec![0u8; STREAM_STEP], vec![0u8; STREAM_STEP]);
    loop {
        let n = read_retry_interrupted(&mut *expected, &mut a)?;
        if n == 0 {
            return Ok(read_retry_interrupted(&mut existing, &mut b[..1])? == 0);
        }
        let mut filled = 0;
        while filled < n {
            let m = read_retry_interrupted(&mut existing, &mut b[filled..n])?;
            if m == 0 {
                return Ok(false);
            }
            filled += m;
        }
        if a[..n] != b[..n] {
            return Ok(false);
        }
    }
}

#[cfg(test)]
#[path = "media_tests.rs"]
mod tests;
