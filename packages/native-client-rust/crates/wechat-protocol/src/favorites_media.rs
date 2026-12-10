//! Pictures and videos added to Favorites: the digests and keys the official
//! client gives their files, the fast-upload check that may find a file
//! already on the Favorites CDN (CGI 8756 `batchcheckfastupload`), and the
//! encrypted upload to the Favorites CDN storage
//! ([`crate::media::CdnClient::upload_favorite_async`]).
//!
//! The data and the thumbnail of an item are separate files. Each is
//! encrypted with its own random AES-128 key; the item's XML carries the CDN
//! file ID and that key, so the server needs neither in the upload.
use crate::media::AsyncUploadSource;
use crate::transport::TransportFuture;
use crate::{protobuf as p, wire, AccountState};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::sync::Arc;
use zeroize::Zeroize;

pub(crate) const CHECK_CGI: u16 = 8756;
pub(crate) const CHECK_PATH: &str = "/cgi-bin/micromsg-bin/batchcheckfastupload";

/// Most files one fast-upload check names; the official client checks in
/// batches of this size.
pub const CHECK_LIMIT: usize = 10;
/// Former in-memory Favorites upload bound (25 MiB minus 17 bytes), kept for
/// compatibility. It no longer limits any upload in this crate: files up to
/// [`FAVORITE_V4_THRESHOLD`] (25 MiB) use `/uploadstorage`, and larger files up
/// to [`super::NOTE_FILE_SIZE_LIMIT`] (200 MiB) stream through
/// [`PreparedFavoriteSource`] to `/uploadstoragev4`. Check sizes against those
/// two constants instead.
pub const FAVORITE_UPLOAD_LIMIT: usize = crate::media::MAX_NATIVE_UPLOAD_BYTES;
/// Plaintext size threshold (25 MiB) above which Favorites CDN uploads switch
/// from `/uploadstorage` (128 KiB chunks) to `/uploadstoragev4` (`filetype = 10007`,
/// 512 KiB chunks).
pub const FAVORITE_V4_THRESHOLD: usize = 25 * 1024 * 1024;
const MAX_ID: usize = 4096;
const MAX_RESULTS: usize = 1024;
/// Fixed slice size when hashing a streaming upload source.
const DIGEST_STREAM_STEP: usize = 64 * 1024;

/// The CDN file type of a Favorites upload. It follows the item, not the
/// file: a video's thumbnail is uploaded as a video file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum FavoriteFileType {
    /// A picture's data or thumbnail (10001). A note's body file and file
    /// attachments are uploaded with this type too.
    Image,
    /// A video's data or thumbnail (10002).
    Video,
}

impl FavoriteFileType {
    /// The number the official client sends as `filetype`.
    pub fn code(self) -> u32 {
        match self {
            Self::Image => 10001,
            Self::Video => 10002,
        }
    }
}

/// The digests the official client records for a file: lowercase hex MD5s of
/// its first 256 bytes (zero-padded when shorter) and of the whole file, and
/// its size, all of the plaintext.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FavoriteFileDigest {
    /// MD5 of the first 256 bytes, padded with zeros to 256.
    pub head256md5: String,
    /// MD5 of the whole file.
    pub full_md5: String,
    /// Size in bytes.
    pub size: u32,
}

impl FavoriteFileDigest {
    /// The digests of `bytes`, which must not be empty or over
    /// [`super::NOTE_FILE_SIZE_LIMIT`].
    pub fn of(bytes: &[u8]) -> Result<Self> {
        ensure!(
            !bytes.is_empty() && bytes.len() as u64 <= super::NOTE_FILE_SIZE_LIMIT,
            "Favorite file is empty or too large"
        );
        let mut head = [0u8; 256];
        let take = bytes.len().min(head.len());
        head[..take].copy_from_slice(&bytes[..take]);
        Ok(Self {
            head256md5: hex::encode(crate::crypto::md5(&head)),
            full_md5: hex::encode(crate::crypto::md5(bytes)),
            size: bytes.len() as u32,
        })
    }

    /// Compute the digests of `source` by streaming in fixed-size slices without
    /// buffering the whole file. Rejects empty sources and sources over
    /// [`super::NOTE_FILE_SIZE_LIMIT`] before reading any bytes.
    pub async fn from_source(source: &dyn AsyncUploadSource, length: u64) -> Result<Self> {
        ensure!(
            length > 0 && length <= super::NOTE_FILE_SIZE_LIMIT,
            "Favorite file is empty or too large"
        );
        let mut head = [0u8; 256];
        let mut head_filled = 0usize;
        let mut hasher = crate::crypto::Md5Hasher::new()?;
        let mut buf = zeroize::Zeroizing::new(vec![0u8; DIGEST_STREAM_STEP]);
        let mut offset = 0u64;
        while offset < length {
            let take = ((length - offset).min(DIGEST_STREAM_STEP as u64)) as usize;
            source.read_at(offset, &mut buf[..take]).await?;
            if head_filled < head.len() {
                let copy = (head.len() - head_filled).min(take);
                head[head_filled..head_filled + copy].copy_from_slice(&buf[..copy]);
                head_filled += copy;
            }
            hasher.update(&buf[..take])?;
            offset += take as u64;
        }
        Ok(Self {
            head256md5: hex::encode(crate::crypto::md5(&head)),
            full_md5: hex::encode(hasher.finish()?),
            size: u32::try_from(length)?,
        })
    }
}

/// The `filekey` of a Favorites upload, as the official client forms it: the
/// lowercase hex MD5 of the data item ID, the file's full MD5 and `_data`, or
/// `_thumb` for a thumbnail.
pub fn favorite_file_key(data_id: &str, full_md5: &str, thumbnail: bool) -> String {
    let suffix = if thumbnail { "_thumb" } else { "_data" };
    hex::encode(crate::crypto::md5(
        format!("{data_id}{full_md5}{suffix}").as_bytes(),
    ))
}

/// One file to look for on the Favorites CDN before uploading it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FavoriteFastUploadCheck {
    /// The data item ID followed by `0` for its data or `1` for its thumbnail.
    pub data_id: String,
    /// The file's digests.
    pub digest: FavoriteFileDigest,
    /// The item's source type ([`super::FavoriteSourceType::code`]).
    pub source_type: u32,
    /// The data item's source ID (its `datasourceid`).
    pub source_id: String,
}

/// What the server said about one checked file.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FavoriteFastUploadResult {
    /// The checked data ID, as echoed.
    pub data_id: String,
    /// The CDN file ID when the file is already there, else empty.
    pub file_id: String,
    /// The file's AES key as the server gave it, when it is already there.
    pub aes_key: String,
    /// The server's status for the file, or 0 when it gave none.
    pub status: u32,
}

impl fmt::Debug for FavoriteFastUploadResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FavoriteFastUploadResult")
            .field("data_id", &self.data_id)
            .field("found", &self.found())
            .field("status", &self.status)
            .finish()
    }
}

impl FavoriteFastUploadResult {
    /// True when the file is already on the CDN and need not be uploaded.
    pub fn found(&self) -> bool {
        !self.file_id.is_empty() && !self.aes_key.is_empty()
    }
}

fn check_checks(checks: &[FavoriteFastUploadCheck]) -> Result<()> {
    ensure!(
        !checks.is_empty() && checks.len() <= CHECK_LIMIT,
        "Favorites fast-upload check needs 1 to {CHECK_LIMIT} files"
    );
    for check in checks {
        ensure!(
            !check.data_id.is_empty() && check.data_id.len() <= MAX_ID,
            "Favorites data ID is empty or too long"
        );
        ensure!(
            check.source_id.len() <= MAX_ID && check.digest.size != 0,
            "Invalid Favorites fast-upload check"
        );
    }
    Ok(())
}

pub(crate) fn check_request(
    state: &AccountState,
    checks: &[FavoriteFastUploadCheck],
) -> Result<Vec<u8>> {
    check_checks(checks)?;
    check_body(wire::base_request(&state.device, state.uin, 0)?, checks)
}

/// BaseRequest, then one record per file: data ID, head and full MD5, size
/// and `{source type, source ID}`.
fn check_body(base: Vec<u8>, checks: &[FavoriteFastUploadCheck]) -> Result<Vec<u8>> {
    check_checks(checks)?;
    let mut parts = vec![p::bytes(1, &base)];
    for check in checks {
        let option = p::message(&[
            p::uint(2, u64::from(check.source_type)),
            p::bytes(3, check.source_id.as_bytes()),
        ])?;
        let record = p::message(&[
            p::bytes(1, check.data_id.as_bytes()),
            p::bytes(2, check.digest.head256md5.as_bytes()),
            p::bytes(3, check.digest.full_md5.as_bytes()),
            p::uint(4, u64::from(check.digest.size)),
            p::bytes(5, &option),
        ])?;
        parts.push(p::bytes(2, &record));
    }
    p::message(&parts)
}

fn text(fields: &[p::Field], number: u32) -> Result<String> {
    let value = p::optional_data(fields, number)?.unwrap_or_default();
    ensure!(
        value.len() <= MAX_ID,
        "Favorites fast-upload field too long"
    );
    String::from_utf8(value.to_vec()).context("Invalid Favorites fast-upload field")
}

/// Decode a fast-upload reply. A refused request is a
/// [`crate::ServiceRejected`]; a file without a found copy has an empty file ID.
pub(crate) fn decode_check(raw: &[u8]) -> Result<Vec<FavoriteFastUploadResult>> {
    let fields = p::decode(raw)?;
    crate::errors::ServiceRejected::check(
        crate::errors::Service::Favorites,
        p::base_code(&fields)?,
    )?;
    let mut results = vec![];
    for field in fields.iter().filter(|field| field.number == 2) {
        ensure!(
            results.len() < MAX_RESULTS,
            "Favorites fast-upload results exceed limit"
        );
        let p::Value::Bytes(record) = &field.value else {
            bail!("Invalid Favorites fast-upload result");
        };
        let record = p::decode(record)?;
        let (file_id, aes_key) = match p::optional_data(&record, 5)? {
            Some(found) => {
                let found = p::decode(found)?;
                (text(&found, 1)?, text(&found, 2)?)
            }
            None => (String::new(), String::new()),
        };
        let status = match p::optional(&record, 6)? {
            Some(p::Value::Varint(value)) => u32::try_from(*value).unwrap_or(u32::MAX),
            None => 0,
            _ => bail!("Invalid Favorites fast-upload status"),
        };
        results.push(FavoriteFastUploadResult {
            data_id: text(&record, 1)?,
            file_id,
            aes_key,
            status,
        });
    }
    Ok(results)
}

/// One file encrypted for the Favorites CDN storage.
#[derive(Clone, Serialize, Deserialize)]
pub struct PreparedFavoriteUpload {
    /// CDN file type.
    pub file_type: FavoriteFileType,
    /// The random AES-128 key.
    pub aes_key: Vec<u8>,
    /// The upload's `filekey` ([`favorite_file_key`]).
    pub file_key: String,
    /// AES-128-ECB ciphertext with PKCS#7 padding.
    pub encrypted: Vec<u8>,
    /// The plaintext's digests.
    pub digest: FavoriteFileDigest,
}

impl Drop for PreparedFavoriteUpload {
    fn drop(&mut self) {
        self.aes_key.zeroize();
        self.encrypted.zeroize();
    }
}

impl fmt::Debug for PreparedFavoriteUpload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PreparedFavoriteUpload")
            .field("file_type", &self.file_type)
            .field("size", &self.digest.size)
            .field("material", &"[redacted]")
            .finish()
    }
}

impl PreparedFavoriteUpload {
    /// Encrypt `raw` with a new random key. Accepts up to
    /// [`FAVORITE_V4_THRESHOLD`] (25 MiB); use [`PreparedFavoriteSource`] to
    /// stream larger files up to [`super::NOTE_FILE_SIZE_LIMIT`].
    pub fn prepare(raw: &[u8], file_type: FavoriteFileType, file_key: &str) -> Result<Self> {
        Self::with_key(raw, file_type, file_key, &crate::crypto::random::<16>()?)
    }

    /// Encrypt `raw` with `key`. Accepts up to [`FAVORITE_V4_THRESHOLD`]
    /// (25 MiB); use [`PreparedFavoriteSource`] to stream larger files.
    pub fn with_key(
        raw: &[u8],
        file_type: FavoriteFileType,
        file_key: &str,
        key: &[u8],
    ) -> Result<Self> {
        ensure!(
            !raw.is_empty() && raw.len() <= FAVORITE_V4_THRESHOLD,
            "Favorite file is empty or too large"
        );
        let digest = FavoriteFileDigest::of(raw)?;
        ensure!(
            key.len() == 16
                && file_key.len() == 32
                && file_key.bytes().all(|b| b.is_ascii_hexdigit()),
            "Invalid Favorites upload material"
        );
        Ok(Self {
            file_type,
            aes_key: key.to_vec(),
            file_key: file_key.to_owned(),
            encrypted: crate::crypto::aes_128_ecb_encrypt(key, raw)?,
            digest,
        })
    }

    /// The AES key as the item's XML carries it: 32 lowercase hex digits.
    pub fn key_hex(&self) -> String {
        hex::encode(&self.aes_key)
    }

    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            self.aes_key.len() == 16
                && self.file_key.len() == 32
                && self.file_key.bytes().all(|b| b.is_ascii_hexdigit())
                && self.digest.size != 0
                && self.digest.size as usize <= FAVORITE_V4_THRESHOLD
                && self.encrypted.len() == (self.digest.size as usize / 16 + 1) * 16,
            "Invalid prepared Favorites upload"
        );
        Ok(())
    }
}

/// In-memory [`AsyncUploadSource`] for small Favorites payloads such as note
/// HTML bodies and thumbnails.
struct BytesUploadSource(Arc<[u8]>);

impl AsyncUploadSource for BytesUploadSource {
    fn read_at<'a>(&'a self, offset: u64, buf: &'a mut [u8]) -> TransportFuture<'a, Result<()>> {
        let result = (|| {
            let start = usize::try_from(offset)?;
            let end = start
                .checked_add(buf.len())
                .filter(|&end| end <= self.0.len())
                .ok_or_else(|| anyhow::anyhow!("Upload source changed"))?;
            buf.copy_from_slice(&self.0[start..end]);
            Ok(())
        })();
        Box::pin(std::future::ready(result))
    }
}

/// One file ready to stream to the Favorites CDN storage from an
/// [`AsyncUploadSource`], encrypted one chunk at a time without holding the
/// whole file in memory.
///
/// Files up to [`FAVORITE_V4_THRESHOLD`] (25 MiB) upload over `/uploadstorage`
/// in 128 KiB chunks; files above it up to [`super::NOTE_FILE_SIZE_LIMIT`]
/// (200 MiB) upload over `/uploadstoragev4` (`filetype = 10007`) in 512 KiB
/// chunks.
#[derive(Clone)]
pub struct PreparedFavoriteSource {
    /// CDN file type for `/uploadstorage` uploads (`<= 25 MiB`). Uploads over
    /// `/uploadstoragev4` send `filetype = 10007`.
    pub file_type: FavoriteFileType,
    /// The random AES-128 key.
    pub aes_key: Vec<u8>,
    /// The upload's `filekey` ([`favorite_file_key`]).
    pub file_key: String,
    /// The plaintext's digests and byte size.
    pub digest: FavoriteFileDigest,
    source: Arc<dyn AsyncUploadSource>,
}

impl Drop for PreparedFavoriteSource {
    fn drop(&mut self) {
        self.aes_key.zeroize();
    }
}

impl fmt::Debug for PreparedFavoriteSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PreparedFavoriteSource")
            .field("file_type", &self.file_type)
            .field("size", &self.digest.size)
            .field("uses_v4", &self.uses_v4())
            .field("material", &"[redacted]")
            .finish()
    }
}

impl PreparedFavoriteSource {
    /// Prepare a streaming upload backed by `source` with a new random AES-128
    /// key. Plaintext length must be between 1 byte and
    /// [`super::NOTE_FILE_SIZE_LIMIT`] (200 MiB).
    pub fn prepare(
        source: Arc<dyn AsyncUploadSource>,
        digest: FavoriteFileDigest,
        file_type: FavoriteFileType,
        file_key: &str,
    ) -> Result<Self> {
        Self::with_key(
            source,
            digest,
            file_type,
            file_key,
            &crate::crypto::random::<16>()?,
        )
    }

    /// Prepare a streaming upload backed by `source` with `key`. Plaintext
    /// length must be between 1 byte and [`super::NOTE_FILE_SIZE_LIMIT`]
    /// (200 MiB).
    pub fn with_key(
        source: Arc<dyn AsyncUploadSource>,
        digest: FavoriteFileDigest,
        file_type: FavoriteFileType,
        file_key: &str,
        key: &[u8],
    ) -> Result<Self> {
        let prepared = Self {
            file_type,
            aes_key: key.to_vec(),
            file_key: file_key.to_owned(),
            digest,
            source,
        };
        prepared.validate()?;
        Ok(prepared)
    }

    /// Prepare a streaming upload from an in-memory byte slice, for small
    /// payloads such as note HTML bodies and thumbnails.
    pub fn from_bytes(raw: &[u8], file_type: FavoriteFileType, file_key: &str) -> Result<Self> {
        let digest = FavoriteFileDigest::of(raw)?;
        let source: Arc<dyn AsyncUploadSource> = Arc::new(BytesUploadSource(Arc::from(raw)));
        Self::prepare(source, digest, file_type, file_key)
    }

    /// Prepare a streaming upload from an open file on native targets, using
    /// its precomputed `digest`. Rejects files above
    /// [`super::NOTE_FILE_SIZE_LIMIT`] before reading any bytes.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn from_file(
        file: std::fs::File,
        digest: FavoriteFileDigest,
        file_type: FavoriteFileType,
        file_key: &str,
    ) -> Result<Self> {
        ensure!(
            digest.size != 0 && u64::from(digest.size) <= super::NOTE_FILE_SIZE_LIMIT,
            "Favorite file is empty or too large"
        );
        let source = crate::media::FileUploadSource::new(file, u64::from(digest.size))?;
        Self::prepare(Arc::new(source), digest, file_type, file_key)
    }

    /// The AES key as the item's XML carries it: 32 lowercase hex digits.
    pub fn key_hex(&self) -> String {
        hex::encode(&self.aes_key)
    }

    /// Ciphertext byte length (plaintext padded with PKCS#7 to a 16-byte boundary).
    pub fn encrypted_len(&self) -> u64 {
        ((u64::from(self.digest.size) / 16) + 1) * 16
    }

    /// True when the plaintext exceeds [`FAVORITE_V4_THRESHOLD`] (25 MiB) and
    /// therefore uploads through `/uploadstoragev4` (`filetype = 10007`, 512 KiB chunks).
    pub fn uses_v4(&self) -> bool {
        u64::from(self.digest.size) > FAVORITE_V4_THRESHOLD as u64
    }

    pub(crate) fn source(&self) -> &dyn AsyncUploadSource {
        &*self.source
    }

    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            self.aes_key.len() == 16
                && self.file_key.len() == 32
                && self.file_key.bytes().all(|b| b.is_ascii_hexdigit())
                && self.digest.size != 0
                && u64::from(self.digest.size) <= super::NOTE_FILE_SIZE_LIMIT,
            "Invalid prepared Favorites upload"
        );
        Ok(())
    }
}

/// A file on the Favorites CDN, as an item's data item names it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FavoriteCdnFile {
    /// CDN file ID (`cdn_dataurl` or `cdn_thumburl`).
    pub url: String,
    /// AES key (`cdn_datakey` or `cdn_thumbkey`).
    pub key: String,
    /// The plaintext's digests.
    pub digest: FavoriteFileDigest,
}

impl fmt::Debug for FavoriteCdnFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FavoriteCdnFile")
            .field("digest", &self.digest)
            .field("location", &"[redacted]")
            .finish()
    }
}

/// A picture or video favorite read back from the XML stored for it, to send
/// it again: its content and the time it was made.
#[derive(Clone, Debug, PartialEq)]
pub struct FavoriteStoredMedia {
    /// [`super::FavoriteMessageContent::Image`] or `Video`.
    pub content: super::FavoriteMessageContent,
    /// `<source><createtime>`, or 0.
    pub created_at: u32,
}

const MAX_STORED_XML: usize = 4 * 1024 * 1024;

/// Read a picture or video favorite back from its `<favitem>` XML, as
/// [`super::FavoriteChatItem::xml`] writes it. None for other XML.
pub fn stored_favorite_media(xml: &str) -> Option<FavoriteStoredMedia> {
    if xml.len() > MAX_STORED_XML {
        return None;
    }
    let doc = roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 8192,
            ..Default::default()
        },
    )
    .ok()?;
    let root = doc.root_element();
    if !root.has_tag_name("favitem") {
        return None;
    }
    fn child(node: roxmltree::Node<'_, '_>, name: &str) -> String {
        node.children()
            .find(|child| child.is_element() && child.has_tag_name(name))
            .and_then(|child| child.text())
            .unwrap_or_default()
            .to_owned()
    }
    fn number(node: roxmltree::Node<'_, '_>, name: &str) -> u32 {
        child(node, name).trim().parse().unwrap_or(0)
    }
    let item = root
        .children()
        .find(|node| node.has_tag_name("datalist"))?
        .children()
        .find(|node| node.has_tag_name("dataitem"))?;
    let file = |url: &str, key: &str, head: &str, full: &str, size: &str| {
        let url = child(item, url);
        (!url.is_empty()).then(|| FavoriteCdnFile {
            url,
            key: child(item, key),
            digest: FavoriteFileDigest {
                head256md5: child(item, head),
                full_md5: child(item, full),
                size: number(item, size),
            },
        })
    };
    let media = super::FavoriteMediaContent {
        data_id: item.attribute("dataid").unwrap_or_default().to_owned(),
        format: child(item, "datafmt"),
        duration: number(item, "duration"),
        data: file(
            "cdn_dataurl",
            "cdn_datakey",
            "head256md5",
            "fullmd5",
            "fullsize",
        ),
        thumb: file(
            "cdn_thumburl",
            "cdn_thumbkey",
            "thumbhead256md5",
            "thumbfullmd5",
            "thumbfullsize",
        ),
    };
    let content = match root.attribute("type")? {
        "2" => super::FavoriteMessageContent::Image(media),
        "4" => super::FavoriteMessageContent::Video(media),
        _ => return None,
    };
    let created_at = root
        .children()
        .find(|node| node.has_tag_name("source"))
        .map_or(0, |source| number(source, "createtime"));
    Some(FavoriteStoredMedia {
        content,
        created_at,
    })
}

impl super::FavoriteMediaContent {
    /// Forget the CDN files an add was refused for, as the official client
    /// does after [`super::ADD_MISSING_FILES`]: those whose file ID is in
    /// `failed`, or all of them when `failed` is empty. They are uploaded
    /// again before the add is repeated.
    pub fn clear_files(&mut self, failed: &[String]) {
        let gone = |file: &Option<FavoriteCdnFile>| {
            failed.is_empty() || file.as_ref().is_some_and(|file| failed.contains(&file.url))
        };
        if gone(&self.data) {
            self.data = None;
        }
        if gone(&self.thumb) {
            self.thumb = None;
        }
    }
}

#[cfg(test)]
#[path = "favorites_media_tests.rs"]
mod tests;
