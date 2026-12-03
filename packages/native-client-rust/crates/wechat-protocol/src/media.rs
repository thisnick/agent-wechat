//! Bounded native CDN transport. This uses the observed HTTP carrier on port 443,
//! not HTTPS. Media encryption and advertised size/digests are checked separately.
// This module defines or still uses the blocking APIs deprecated in 3.2;
// 4.0 removes them (#701).
#![allow(deprecated)]
use crate::errors::{Service, ServiceRejected};
use crate::transport::{
    find_transport_error, Clock, HttpMethod, HttpRequest, HttpTransport, TransportError,
    TransportFuture,
};
use crate::{
    crypto::{
        aes_128_cbc_encrypt, aes_128_ecb_decrypt, aes_128_ecb_encrypt, md5, random, sha256,
        Aes128EcbDecryptor, Md5Hasher, Sha256Hasher,
    },
    protobuf as p, AccountState,
};
use anyhow::{bail, ensure, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fmt,
    net::Ipv4Addr,
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};
#[cfg(not(target_arch = "wasm32"))]
use std::{io::Read, net::SocketAddr, time::Instant};
use zeroize::Zeroize;
pub type CdnFields = BTreeMap<String, Vec<u8>>;
const MAX_CDN_BODY: usize = 2 * 1024 * 1024;
const UPLOAD_CHUNK: usize = 65536;
pub const MAX_CDN_TRANSFER_BYTES: usize = 25 * 1024 * 1024;
pub const MAX_NATIVE_UPLOAD_BYTES: usize = 25 * 1024 * 1024 - 17;
pub const MAX_LARGE_FILE_BYTES: usize = wechat_media::MAX_FILE_BYTES;
/// Incoming video plaintext limit, matching the ordinary-file download and
/// automatic-download ceiling. Every such transfer stays bound to the
/// advertised length and MD5. Outgoing preparation keeps the separate
/// `wechat_media::MAX_VIDEO_SOURCE_BYTES` source limit.
pub const MAX_VIDEO_DOWNLOAD_BYTES: usize = wechat_media::MAX_FILE_BYTES;
/// A video advertised at or below the ordinary transfer threshold is fetched
/// before its length is compared, so its reply keeps the earlier 50 MiB bound.
const MAX_SMALL_VIDEO_REPLY_BYTES: usize = 50 * 1024 * 1024;
#[path = "large_cdn_config.rs"]
mod large_cdn_config;
#[path = "large_file.rs"]
mod large_file;
pub use large_cdn_config::{decode_large_cdn_config, LargeCdnRoute};
#[path = "avatar.rs"]
mod avatar;
pub use avatar::*;
#[path = "link_thumbnail.rs"]
mod link_thumbnail;
pub use link_thumbnail::*;
#[path = "channels_video.rs"]
mod channels_video;
pub use channels_video::*;
#[path = "sticker.rs"]
mod sticker;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use sticker::public_ip;
pub use sticker::*;
#[path = "tp_media.rs"]
mod tp_media;
pub use tp_media::*;
#[path = "upload_source.rs"]
mod upload_source;
#[cfg(not(target_arch = "wasm32"))]
pub use upload_source::FileUploadSource;
use upload_source::UploadRef;
pub use upload_source::{
    AsyncDownloadSink, AsyncUploadSource, PreparedAsyncUpload, PreparedFileUpload,
};

/// Name a standalone download's transport failure with that downloader's own
/// error codes: an oversized body, a refused destination, or anything else.
pub(crate) fn download_failure(
    error: &anyhow::Error,
    too_large: &'static str,
    not_public: &'static str,
    failed: &'static str,
) -> anyhow::Error {
    match find_transport_error(error) {
        Some(TransportError::ResponseTooLarge) => anyhow::anyhow!(too_large),
        Some(TransportError::DestinationNotAllowed) => anyhow::anyhow!(not_public),
        _ => anyhow::anyhow!(failed),
    }
}

#[derive(Clone, Copy, Serialize, Deserialize)]
pub struct CdnLocation {
    pub province: u32,
    pub city: u32,
    pub isp: u32,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct CdnConfig {
    pub version: u32,
    pub uin: u64,
    pub client_version: u32,
    pub client_os_type: String,
    pub auth_key: Vec<u8>,
    pub server_ips: Vec<Ipv4Addr>,
    #[serde(default)]
    pub front_id: u32,
    #[serde(default)]
    pub location: Option<CdnLocation>,
}
impl Drop for CdnConfig {
    fn drop(&mut self) {
        self.auth_key.zeroize();
    }
}
impl fmt::Debug for CdnConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CdnConfig")
            .field("credentials", &"[redacted]")
            .finish()
    }
}
impl CdnConfig {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.uin != 0
                && !self.auth_key.is_empty()
                && self.auth_key.len() <= 65536
                && !self.client_os_type.is_empty()
                && self.client_os_type.len() <= 1024
                && !self.server_ips.is_empty()
                && self.server_ips.len() <= 32,
            "Invalid CDN config"
        );
        for ip in &self.server_ips {
            ensure!(public_ipv4(*ip), "CDN endpoint is not public IPv4");
        }
        Ok(())
    }
}
pub fn decode_cdn_config(input: &[u8], account: &AccountState) -> Result<CdnConfig> {
    let f = p::decode(input)?;
    let code = p::base_code(&f)?;
    ServiceRejected::check(Service::CdnBootstrap, code)?;
    let group = p::decode(p::data(&f, 2)?)?;
    let version = u32::try_from(p::scalar(&group, 1)?)?;
    let uin = p::scalar(&group, 2)?;
    ensure!(uin == account.uin as u64, "CDN account identity mismatch");
    let auth_key = p::unbuffer(p::data(&group, 8)?)?;
    let mut server_ips = vec![];
    for field in group.iter().filter(|f| f.number == 6) {
        let p::Value::Bytes(raw) = &field.value else {
            bail!("Invalid CDN endpoint record");
        };
        let ip = p::decode(raw)?;
        server_ips.push(std::str::from_utf8(p::data(&ip, 1)?)?.parse()?);
    }
    let conf = CdnConfig {
        version,
        uin,
        client_version: account.device.client_version as u32,
        client_os_type: account.device.device_type.clone(),
        auth_key,
        server_ips,
        front_id: 0,
        location: None,
    };
    conf.validate()?;
    Ok(conf)
}
fn public_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(a == 0
        || a == 10
        || a == 127
        || a >= 224
        || (a == 100 && (64..=127).contains(&b))
        || (a == 169 && b == 254)
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && (b == 0 || b == 168 || (b == 2 && c == 0)))
        || (a == 198 && (b == 18 || b == 19 || (b == 51 && c == 100)))
        || (a == 203 && b == 0 && c == 113))
}
pub fn pack_cdn(fields: &CdnFields) -> Result<Vec<u8>> {
    // A 512 MiB completion can contain 1025 ordered block etags. The byte
    // envelope remains independently bounded, including individual values.
    ensure!(fields.len() <= 2048, "Too many CDN fields");
    let mut out = vec![];
    for (k, v) in fields {
        ensure!(
            !k.is_empty()
                && k.len() <= 128
                && k.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'),
            "Invalid CDN key"
        );
        for b in [k.as_bytes(), v.as_slice()] {
            ensure!(b.len() <= MAX_CDN_BODY, "CDN field too large");
            out.extend((b.len() as u32).to_be_bytes());
            out.extend(b);
            ensure!(out.len() <= MAX_CDN_BODY, "CDN request exceeds limit");
        }
    }
    Ok(out)
}
pub fn unpack_cdn(input: &[u8]) -> Result<CdnFields> {
    ensure!(input.len() <= MAX_CDN_BODY, "CDN reply exceeds limit");
    let mut c = crate::mmtls::Cursor::new(input);
    let mut out = CdnFields::new();
    let mut consumed = 0;
    while consumed < input.len() {
        ensure!(out.len() < 256, "Too many CDN reply fields");
        let key = c.sized(4)?;
        let value = c.sized(4)?;
        consumed += 8 + key.len() + value.len();
        ensure!(
            !key.is_empty()
                && key.len() <= 128
                && key
                    .iter()
                    .all(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-'),
            "Invalid CDN reply key"
        );
        let key = std::str::from_utf8(key)?.to_string();
        ensure!(
            out.insert(key, value.to_vec()).is_none(),
            "Duplicate CDN reply key"
        );
    }
    c.end()?;
    Ok(out)
}
fn integer(fields: &CdnFields, key: &str) -> Result<i64> {
    let raw = fields
        .get(key)
        .ok_or_else(|| anyhow::anyhow!("Missing CDN integer {key}"))?;
    let text = std::str::from_utf8(raw)?;
    ensure!(
        !text.is_empty()
            && text.len() <= 16
            && text
                .bytes()
                .enumerate()
                .all(|(i, b)| b.is_ascii_digit() || (i == 0 && b == b'-')),
        "Invalid CDN integer {key}"
    );
    Ok(text.parse()?)
}
fn put(fields: &mut CdnFields, key: &str, value: impl ToString) {
    fields.insert(key.to_string(), value.to_string().into_bytes());
}
fn shared(conf: &CdnConfig, sequence: u32, filetype: u32) -> CdnFields {
    let mut f = CdnFields::new();
    for (k, v) in [
        ("ver", conf.version as u64),
        ("weixinnum", conf.uin),
        ("seq", sequence as u64),
        ("clientversion", conf.client_version as u64),
        ("nettype", 1),
        ("acceptdupack", 1),
        ("safeproto", 1),
        ("filetype", filetype as u64),
        ("wxchattype", 0),
        ("lastretcode", 0),
        ("ipseq", 0),
        ("largesvideo", 0),
        ("sourceflag", 0),
    ] {
        put(&mut f, k, v);
    }
    f.insert(
        "clientostype".into(),
        conf.client_os_type.as_bytes().to_vec(),
    );
    f.insert("authkey".into(), conf.auth_key.clone());
    f
}
pub fn encrypt_recipient(destination: &str) -> Result<String> {
    ensure!(
        !destination.is_empty()
            && destination.len() <= 512
            && !destination
                .chars()
                .any(|c| c.is_control() || c.is_whitespace()),
        "Invalid CDN recipient"
    );
    let key = b"wxusrname2016cdn";
    let encrypted = aes_128_cbc_encrypt(key, key, destination.as_bytes())?;
    Ok(format!("@cdn2_{}", hex::encode(encrypted)))
}
fn ecb_encrypt(raw: &[u8], key: &[u8]) -> Result<Vec<u8>> {
    aes_128_ecb_encrypt(key, raw)
}
pub fn decrypt_cdn(encrypted: &[u8], key: &[u8]) -> Result<Vec<u8>> {
    ensure!(
        key.len() == 16
            && !encrypted.is_empty()
            && encrypted.len().is_multiple_of(16)
            && encrypted.len() <= MAX_LARGE_FILE_BYTES + 16,
        "Invalid CDN ciphertext"
    );
    aes_128_ecb_decrypt(key, encrypted)
}

#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MediaQuality {
    Original,
    Standard,
    Thumbnail,
    Video,
    File,
    LargeFile,
}
impl MediaQuality {
    pub fn filetype(self) -> u32 {
        match self {
            Self::Original => 1,
            Self::Standard => 2,
            Self::Thumbnail => 3,
            Self::Video => 4,
            Self::File => 5,
            Self::LargeFile => 7,
        }
    }
}
/// Largest voice payload accepted on the CDN download path (16 MiB, matching
/// official profile `VoiceInfo` storage bounds).
pub const MAX_VOICE_CDN_BYTES: usize = 16 * 1024 * 1024;
/// Descriptor for an incoming voice note downloaded over WeChat CDN (`filetype = 15`).
#[derive(Clone, Serialize, Deserialize)]
pub struct VoiceCdnDescriptor {
    /// CDN file identifier from `<voicemsg voiceurl="..."/>`.
    pub file_id: String,
    /// 16-byte AES-128-ECB key from `<voicemsg aeskey="..."/>`.
    pub aes_key: Vec<u8>,
    /// Advertised byte length from `<voicemsg length="..."/>`, if present.
    pub expected_bytes: Option<u64>,
}
impl Drop for VoiceCdnDescriptor {
    fn drop(&mut self) {
        self.aes_key.zeroize();
        self.file_id.zeroize();
    }
}
impl fmt::Debug for VoiceCdnDescriptor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VoiceCdnDescriptor")
            .field("expected_bytes", &self.expected_bytes)
            .field("metadata", &"[redacted]")
            .finish()
    }
}
enum DownloadRoute<'a> {
    Standard,
    Storage(&'a str),
    Voice,
}
fn upload_plaintext_limit(kind: MediaQuality) -> usize {
    match kind {
        MediaQuality::File => MAX_CDN_TRANSFER_BYTES,
        MediaQuality::LargeFile => MAX_LARGE_FILE_BYTES,
        MediaQuality::Video => wechat_media::MAX_VIDEO_SOURCE_BYTES,
        _ => MAX_NATIVE_UPLOAD_BYTES,
    }
}
#[derive(Clone, Serialize, Deserialize)]
pub struct MediaDescriptor {
    pub file_id: String,
    pub aes_key: Vec<u8>,
    pub quality: MediaQuality,
    pub expected_bytes: Option<u64>,
    pub expected_md5: Option<String>,
    /// Whether a mismatch with `expected_bytes` fails the download. For
    /// `MediaQuality::Original` and `MediaQuality::Video`, a non-strict
    /// descriptor still enforces `expected_bytes` unless the CDN reply
    /// explicitly identifies a server-selected or transcoded representation
    /// (`rsppicformat=1`, `substituteftype=1`, JPEG SOI prefix for images).
    pub strict_size: bool,
    pub expires_at: Option<u64>,
}
impl Drop for MediaDescriptor {
    fn drop(&mut self) {
        self.aes_key.zeroize();
        self.file_id.zeroize();
    }
}
impl fmt::Debug for MediaDescriptor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MediaDescriptor")
            .field("quality", &self.quality)
            .field("metadata", &"[redacted]")
            .finish()
    }
}
pub struct DownloadedMedia {
    pub bytes: Vec<u8>,
    pub requested_quality: MediaQuality,
    pub substituted_filetype: Option<u32>,
    pub picture_format: Option<u32>,
    pub md5: String,
    pub sha256: String,
    pub advertised_size_matches: Option<bool>,
}
/// What a download into a writer verified: everything [`DownloadedMedia`]
/// reports except the bytes, which went to the writer.
#[derive(Clone, Debug)]
pub struct DownloadReceipt {
    /// Plaintext bytes written.
    pub byte_length: u64,
    /// Quality the download asked for.
    pub requested_quality: MediaQuality,
    /// File type the CDN substituted for the requested one, when it said so.
    pub substituted_filetype: Option<u32>,
    /// Picture format the CDN reported, when it said so.
    pub picture_format: Option<u32>,
    /// Lowercase hex MD5 of the plaintext.
    pub md5: String,
    /// Lowercase hex SHA-256 of the plaintext.
    pub sha256: String,
    /// Whether the plaintext length matched the advertised size, when one was advertised.
    pub advertised_size_matches: Option<bool>,
}
impl DownloadedMedia {
    /// The bytes and the receipt describing them.
    pub fn into_parts(self) -> (Vec<u8>, DownloadReceipt) {
        let receipt = DownloadReceipt {
            byte_length: self.bytes.len() as u64,
            requested_quality: self.requested_quality,
            substituted_filetype: self.substituted_filetype,
            picture_format: self.picture_format,
            md5: self.md5,
            sha256: self.sha256,
            advertised_size_matches: self.advertised_size_matches,
        };
        (self.bytes, receipt)
    }
    pub(super) fn from_receipt(receipt: DownloadReceipt, bytes: Vec<u8>) -> Self {
        Self {
            bytes,
            requested_quality: receipt.requested_quality,
            substituted_filetype: receipt.substituted_filetype,
            picture_format: receipt.picture_format,
            md5: receipt.md5,
            sha256: receipt.sha256,
            advertised_size_matches: receipt.advertised_size_matches,
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
pub struct PreparedUpload {
    pub kind: MediaQuality,
    pub aes_key: Vec<u8>,
    pub file_key: String,
    pub encrypted: Vec<u8>,
    pub plaintext_bytes: u32,
    pub md5: String,
    pub sha256: String,
    pub file_name: String,
    pub destination: String,
}
impl Drop for PreparedUpload {
    fn drop(&mut self) {
        self.aes_key.zeroize();
        self.file_key.zeroize();
        self.encrypted.zeroize();
    }
}
impl fmt::Debug for PreparedUpload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PreparedUpload")
            .field("kind", &self.kind)
            .field("plaintext_bytes", &self.plaintext_bytes)
            .field("material", &"[redacted]")
            .finish()
    }
}
impl PreparedUpload {
    /// Generate independent upload material. Persist either this result or the
    /// source bytes and its key/file-key before the first upload request.
    pub fn prepare(
        raw: &[u8],
        kind: MediaQuality,
        file_name: &str,
        destination: &str,
    ) -> Result<Self> {
        Self::with_material(
            raw,
            kind,
            file_name,
            destination,
            &random::<16>()?,
            &hex::encode(random::<16>()?),
        )
    }
    /// Rebuild exactly the same encrypted upload from durable owned source bytes.
    pub fn with_material(
        raw: &[u8],
        kind: MediaQuality,
        file_name: &str,
        destination: &str,
        key: &[u8],
        file_key: &str,
    ) -> Result<Self> {
        ensure!(
            !raw.is_empty()
                && raw.len() <= upload_plaintext_limit(kind)
                && [
                    MediaQuality::File,
                    MediaQuality::LargeFile,
                    MediaQuality::Original,
                    MediaQuality::Video
                ]
                .contains(&kind),
            "Unsupported upload profile"
        );
        ensure!(
            !file_name.is_empty()
                && file_name.len() <= 255
                && file_name != "."
                && file_name != ".."
                && !file_name.contains(['/', '\\'])
                && !file_name.chars().any(|c| c.is_control()),
            "Invalid upload filename"
        );
        ensure!(
            key.len() == 16
                && file_key.len() == 32
                && file_key.bytes().all(|b| b.is_ascii_hexdigit()),
            "Invalid durable upload material"
        );
        encrypt_recipient(destination)?;
        Ok(Self {
            kind,
            aes_key: key.to_vec(),
            file_key: file_key.to_string(),
            encrypted: ecb_encrypt(raw, key)?,
            plaintext_bytes: raw.len() as u32,
            md5: hex::encode(md5(raw)),
            sha256: hex::encode(sha256(raw)),
            file_name: file_name.into(),
            destination: destination.into(),
        })
    }
    fn validate(&self) -> Result<()> {
        ensure!(
            self.aes_key.len() == 16
                && self.file_key.len() == 32
                && self.file_key.bytes().all(|b| b.is_ascii_hexdigit())
                && self.plaintext_bytes > 0
                && self.plaintext_bytes as usize <= upload_plaintext_limit(self.kind)
                && self.encrypted.len() == ((self.plaintext_bytes as usize / 16) + 1) * 16,
            "Invalid prepared upload"
        );
        // Validate persisted ciphertext without allocating a second whole file.
        let mut decryptor = Aes128EcbDecryptor::new(&self.aes_key)?;
        let mut buffer = zeroize::Zeroizing::new(vec![0; 128 * 1024 + 16]);
        let mut md5 = Md5Hasher::new()?;
        let mut sha256 = Sha256Hasher::new()?;
        let mut plaintext_bytes = 0usize;
        for chunk in self.encrypted.chunks(128 * 1024) {
            let written = decryptor.update(chunk, &mut buffer)?;
            md5.update(&buffer[..written])?;
            sha256.update(&buffer[..written])?;
            plaintext_bytes += written;
        }
        let written = decryptor.finalize(&mut buffer)?;
        md5.update(&buffer[..written])?;
        sha256.update(&buffer[..written])?;
        plaintext_bytes += written;
        ensure!(
            plaintext_bytes == self.plaintext_bytes as usize
                && hex::encode(md5.finish()?) == self.md5
                && hex::encode(sha256.finish()?) == self.sha256,
            "Prepared upload digest mismatch"
        );
        Ok(())
    }
}
#[derive(Clone, Serialize, Deserialize)]
pub struct UploadedMedia {
    pub descriptor: MediaDescriptor,
    pub plaintext_bytes: u32,
    pub md5: String,
    pub sha256: String,
    pub file_name: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
}
#[cfg(not(target_arch = "wasm32"))]
const CDN_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
#[cfg(not(target_arch = "wasm32"))]
const CDN_POOL_IDLE_TIMEOUT: Duration = Duration::from_secs(15);
const CDN_RETRY_SLEEP_SLICE: Duration = Duration::from_millis(100);
const CDN_RETRY_BACKOFFS: [Duration; 5] = [
    Duration::from_millis(150),
    Duration::from_millis(400),
    Duration::from_millis(1_000),
    Duration::from_millis(2_000),
    Duration::from_millis(4_000),
];
/// How long an address that failed or returned a retryable server error is
/// deprioritized when other authenticated CDN addresses are available.
const CDN_IP_COOLDOWN_MS: u64 = 120_000;
/// Concurrent range requests for multi-range async CDN downloads.
const CDN_DOWNLOAD_CONCURRENCY: usize = 4;

#[derive(Clone, Copy)]
struct RetryPolicy {
    backoffs: &'static [Duration],
    sleep_slice: Duration,
}

impl RetryPolicy {
    const DEFAULT: Self = Self {
        backoffs: &CDN_RETRY_BACKOFFS,
        sleep_slice: CDN_RETRY_SLEEP_SLICE,
    };
}

enum PostAttemptError {
    Retryable {
        error: anyhow::Error,
        prefer_failover: bool,
    },
    Fatal(anyhow::Error),
}

/// A CDN reply that arrived with HTTP 200 but was empty or could not be parsed.
/// Every CDN session retries it like a dropped connection. A download range is a
/// read, `/uploadv3` chunks are already resent after a drop, and the CDN answers a
/// repeated large-file request, even an already accepted block, with the same
/// reply; the official client also retries such replies.
#[derive(Clone, Copy, Debug)]
struct UnreadableCdnReply {
    empty: bool,
}

impl fmt::Display for UnreadableCdnReply {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.empty {
            "Empty CDN reply"
        } else {
            "Unreadable CDN reply"
        })
    }
}

impl std::error::Error for UnreadableCdnReply {}

/// Decode a CDN reply body that arrived with HTTP 200.
fn decode_cdn_reply(raw: &[u8]) -> std::result::Result<CdnFields, PostAttemptError> {
    if raw.len() > MAX_CDN_BODY {
        return Err(PostAttemptError::Fatal(anyhow::anyhow!(
            "CDN reply exceeds limit"
        )));
    }
    if raw.is_empty() {
        return Err(PostAttemptError::Retryable {
            error: anyhow::Error::new(UnreadableCdnReply { empty: true }),
            prefer_failover: false,
        });
    }
    unpack_cdn(raw).map_err(|error| PostAttemptError::Retryable {
        error: error.context(UnreadableCdnReply { empty: false }),
        prefer_failover: false,
    })
}

/// Where a large-file CDN upload stopped and why. It is attached to the upload's
/// error and holds only fixed values: no server text, addresses, keys or file data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LargeFileUploadFailure {
    /// The request that failed: `apply`, `uploadblock`, `fin` or `complete`.
    pub phase: &'static str,
    /// Zero-based index of the block, for `uploadblock`.
    pub block: Option<u32>,
    /// HTTP attempts made for the request that failed, including the session's
    /// resends of that request. Zero when the upload stopped outside a request.
    pub attempts: u32,
    /// CDN errors retried with a new request during the upload before it stopped.
    pub server_retries: u32,
    /// Why the upload stopped.
    pub cause: LargeFileUploadCause,
}

impl fmt::Display for LargeFileUploadFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Large-file upload stopped at {}", self.phase)?;
        if let Some(block) = self.block {
            write!(f, " block {block}")?;
        }
        Ok(())
    }
}

impl std::error::Error for LargeFileUploadFailure {}

impl LargeFileUploadFailure {
    /// Find this failure anywhere in an error and its causes.
    pub fn find(error: &anyhow::Error) -> Option<&Self> {
        crate::errors::find(error)
    }
}

/// Why a large-file CDN upload stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LargeFileUploadCause {
    /// The CDN answered with a nonzero `retcode` that is not retried, or kept
    /// answering with one after the retries the official client allows.
    ServiceRejected,
    /// A reply parsed but did not match its request: sequence, version, offset or a missing field.
    ReplyInvalid,
    /// Replies stayed empty or unparseable after the session's retries.
    ReplyUnreadable,
    /// The CDN answered with an HTTP error status.
    HttpStatus,
    /// The connection failed or timed out after the session's retries.
    Transport,
    /// The upload stopped locally: cancellation, logout, a changed source or a local error.
    Local,
}

impl LargeFileUploadCause {
    /// Fixed snake_case name, as shown in job diagnostics.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ServiceRejected => "service_rejected",
            Self::ReplyInvalid => "reply_invalid",
            Self::ReplyUnreadable => "reply_unreadable",
            Self::HttpStatus => "http_status",
            Self::Transport => "transport",
            Self::Local => "local",
        }
    }
}

/// A CDN request the session gave up on, with the attempts it made. Used by the
/// large-file upload to say where and why it stopped.
pub(crate) struct CdnPostFailure {
    pub(crate) error: anyhow::Error,
    pub(crate) attempts: u32,
    pub(crate) cause: LargeFileUploadCause,
}

impl CdnPostFailure {
    /// A failure before any request was sent, or while waiting between attempts.
    fn local(error: anyhow::Error, attempts: u32) -> Self {
        Self {
            error,
            attempts,
            cause: LargeFileUploadCause::Local,
        }
    }

    /// A failure returned by an HTTP attempt.
    fn attempt(error: anyhow::Error, attempts: u32) -> Self {
        let cause = if crate::errors::find::<UnreadableCdnReply>(&error).is_some() {
            LargeFileUploadCause::ReplyUnreadable
        } else if error
            .chain()
            // The message built for a non-200 status; wechat-core reads it the same way.
            .any(|cause| cause.to_string().starts_with("CDN HTTP status "))
        {
            LargeFileUploadCause::HttpStatus
        } else {
            LargeFileUploadCause::Transport
        };
        Self {
            error,
            attempts,
            cause,
        }
    }
}

/// Check a request's sequence and path and encode its body. A session sends the
/// same bytes on every attempt: the CDN answers a repeated request only when it
/// is unchanged.
fn cdn_request_body<E>(
    path: &str,
    fields: &CdnFields,
    uin: u64,
    endpoints: &[E],
) -> Result<(u32, Vec<u8>)> {
    let sequence = u32::try_from(integer(fields, "seq")?)?;
    ensure!(sequence != 0, "Invalid CDN sequence");
    ensure!(
        ["/download", "/downloadbig", "/downloadstorage", "/uploadv3"].contains(&path)
            || large_file_path(path, uin, sequence),
        "Invalid CDN path"
    );
    ensure!(!endpoints.is_empty(), "Invalid CDN config");
    Ok((sequence, pack_cdn(fields)?))
}

fn is_retryable_http_status(status: u16) -> bool {
    matches!(status, 408 | 429 | 500..=599)
}

#[cfg(not(target_arch = "wasm32"))]
fn sleep_with_fence(
    delay: Duration,
    slice: Duration,
    check_fence: &mut dyn FnMut() -> Result<()>,
) -> Result<()> {
    if delay.is_zero() {
        return check_fence();
    }
    let slice = slice.max(Duration::from_millis(1));
    let deadline = Instant::now() + delay;
    loop {
        check_fence()?;
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return Ok(());
        };
        if remaining.is_zero() {
            return Ok(());
        }
        std::thread::sleep(remaining.min(slice));
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn build_cdn_http_client(timeout: Duration) -> Result<reqwest::blocking::Client> {
    Ok(reqwest::blocking::Client::builder()
        .timeout(timeout)
        .connect_timeout(timeout.min(CDN_CONNECT_TIMEOUT))
        .pool_max_idle_per_host(1)
        .pool_idle_timeout(CDN_POOL_IDLE_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .build()?)
}

// Legacy blocking `reqwest::blocking` CDN session and blocking `CdnClient` methods
// are kept for 3.x native compatibility (#701). Prefer `AsyncCdnSession` and the
// `CdnClient::*_async` methods over `HttpTransport` + `Clock` for new code.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct CdnSession<'a> {
    client: &'a CdnClient,
    endpoints: Vec<SocketAddr>,
    policy: RetryPolicy,
    http: Option<reqwest::blocking::Client>,
    current_ip: usize,
    had_success_on_current_ip: bool,
}

#[cfg(not(target_arch = "wasm32"))]
impl<'a> CdnSession<'a> {
    fn new(client: &'a CdnClient, endpoints: Vec<SocketAddr>, policy: RetryPolicy) -> Self {
        let current_ip = if endpoints.is_empty() {
            0
        } else {
            client.preferred_ip.load(Ordering::Relaxed) % endpoints.len()
        };
        Self {
            client,
            endpoints,
            policy,
            http: None,
            current_ip,
            had_success_on_current_ip: false,
        }
    }

    fn http_client(&mut self) -> Result<&reqwest::blocking::Client> {
        if self.http.is_none() {
            self.http = Some(build_cdn_http_client(self.client.timeout)?);
        }
        Ok(self.http.as_ref().unwrap())
    }

    fn post_once(
        &mut self,
        endpoint: SocketAddr,
        path: &str,
        sequence: u32,
        body: &[u8],
    ) -> std::result::Result<CdnFields, PostAttemptError> {
        let http = self.http_client().map_err(PostAttemptError::Fatal)?;
        let mut response = http
            .post(format!("http://{endpoint}{path}"))
            .header("Accept", "*/*")
            .header("Content-Type", "application/octet-stream")
            .header("User-Agent", "MicroMessenger Client")
            .header("C-Seq", sequence)
            .body(body.to_vec())
            .send()
            .map_err(|error| {
                let prefer_failover = error.is_connect();
                PostAttemptError::Retryable {
                    error: anyhow::Error::new(error),
                    prefer_failover,
                }
            })?;
        let status = response.status().as_u16();
        if status != 200 {
            let error = anyhow::anyhow!("CDN HTTP status {status}");
            return if is_retryable_http_status(status) {
                Err(PostAttemptError::Retryable {
                    error,
                    prefer_failover: true,
                })
            } else {
                Err(PostAttemptError::Fatal(error))
            };
        }
        let mut raw = vec![];
        response
            .by_ref()
            .take((MAX_CDN_BODY + 1) as u64)
            .read_to_end(&mut raw)
            .map_err(|error| PostAttemptError::Retryable {
                error: anyhow::Error::new(error).context("CDN connection read failed"),
                prefer_failover: false,
            })?;
        decode_cdn_reply(&raw)
    }

    pub(crate) fn post(
        &mut self,
        path: &str,
        fields: &CdnFields,
        check_fence: &mut dyn FnMut() -> Result<()>,
    ) -> Result<CdnFields> {
        self.post_counted(path, fields, check_fence)
            .map(|(reply, _)| reply)
            .map_err(|failure| failure.error)
    }

    /// [`Self::post`], also returning how many HTTP attempts the request took and,
    /// on failure, why the session gave up.
    pub(crate) fn post_counted(
        &mut self,
        path: &str,
        fields: &CdnFields,
        check_fence: &mut dyn FnMut() -> Result<()>,
    ) -> std::result::Result<(CdnFields, u32), CdnPostFailure> {
        let (sequence, body) =
            cdn_request_body(path, fields, self.client.config.uin, &self.endpoints)
                .map_err(|error| CdnPostFailure::local(error, 0))?;
        let mut ip_index = self.current_ip % self.endpoints.len();
        let mut retried_same_ip = false;
        let max_attempts = self.policy.backoffs.len() + 1;
        for attempt in 0..max_attempts {
            let attempts = attempt as u32 + 1;
            let endpoint = self.endpoints[ip_index];
            match self.post_once(endpoint, path, sequence, &body) {
                Ok(reply) => {
                    self.current_ip = ip_index;
                    self.had_success_on_current_ip = true;
                    self.client.preferred_ip.store(ip_index, Ordering::Relaxed);
                    return Ok((reply, attempts));
                }
                Err(PostAttemptError::Fatal(error)) => {
                    return Err(CdnPostFailure::attempt(error, attempts))
                }
                Err(PostAttemptError::Retryable {
                    error,
                    prefer_failover,
                }) => {
                    // Drop any pooled socket before retrying so a stale or half-open
                    // keep-alive connection is never reused.
                    self.http = None;
                    let Some(&delay) = self.policy.backoffs.get(attempt) else {
                        return Err(CdnPostFailure::attempt(error, attempts));
                    };
                    let retry_same_ip =
                        !prefer_failover && self.had_success_on_current_ip && !retried_same_ip;
                    if retry_same_ip {
                        retried_same_ip = true;
                    } else if self.endpoints.len() > 1 {
                        ip_index = (ip_index + 1) % self.endpoints.len();
                        self.current_ip = ip_index;
                        self.had_success_on_current_ip = false;
                        retried_same_ip = false;
                    }
                    sleep_with_fence(delay, self.policy.sleep_slice, check_fence)
                        .map_err(|error| CdnPostFailure::local(error, attempts))?;
                }
            }
        }
        unreachable!("max_attempts is always at least 1")
    }

    /// Move to the next CDN address on a new connection, as the official client
    /// does after a server error it retries.
    pub(crate) fn switch_endpoint(&mut self) {
        self.http = None;
        if self.endpoints.len() > 1 {
            self.current_ip = (self.current_ip + 1) % self.endpoints.len();
            self.had_success_on_current_ip = false;
        }
    }

    /// One large-file request, first moving to the next CDN address when asked.
    pub(crate) fn post_large(
        &mut self,
        path: &str,
        fields: &CdnFields,
        check_fence: &mut dyn FnMut() -> Result<()>,
        switch_endpoint: bool,
    ) -> std::result::Result<(CdnFields, u32), CdnPostFailure> {
        if switch_endpoint {
            self.switch_endpoint();
        }
        self.post_counted(path, fields, check_fence)
    }
}

async fn sleep_with_fence_async(
    clock: &dyn Clock,
    delay: Duration,
    slice: Duration,
    check_fence: &mut impl FnMut() -> Result<()>,
) -> Result<()> {
    if delay.is_zero() {
        return check_fence();
    }
    let slice = slice.max(Duration::from_millis(1));
    let mut remaining = delay;
    while !remaining.is_zero() {
        check_fence()?;
        let step = remaining.min(slice);
        let before_ms = clock.monotonic_ms();
        clock.sleep(step).await;
        let elapsed = Duration::from_millis(clock.monotonic_ms().saturating_sub(before_ms));
        remaining = remaining.saturating_sub(step.max(elapsed));
    }
    check_fence()
}

enum PoolEvent<T> {
    Completed(Vec<(usize, T)>),
    Timer,
}

/// Poll all in-flight futures and an optional lazy sleep timer without extra
/// crate dependencies, remaining `Send` on native targets and compatible with
/// `wasm32`. Polling every in-flight future in one pass guarantees newly
/// dispatched requests begin I/O immediately even when an earlier slot is
/// already ready, and creating the sleep timer lazily avoids invoking
/// `clock.sleep` when an in-flight future is already ready.
async fn poll_pool_or_timer<T>(
    in_flight: &mut [TransportFuture<'_, T>],
    clock: &dyn Clock,
    sleep_step: Option<Duration>,
) -> PoolEvent<T> {
    let mut timer: Option<TransportFuture<'_, ()>> = None;
    std::future::poll_fn(|cx| {
        let mut completed = Vec::new();
        for (index, future) in in_flight.iter_mut().enumerate() {
            if let std::task::Poll::Ready(output) = future.as_mut().poll(cx) {
                completed.push((index, output));
            }
        }
        if !completed.is_empty() {
            return std::task::Poll::Ready(PoolEvent::Completed(completed));
        }
        if let Some(step) = sleep_step {
            let sleep = timer.get_or_insert_with(|| clock.sleep(step));
            if sleep.as_mut().poll(cx).is_ready() {
                return std::task::Poll::Ready(PoolEvent::Timer);
            }
        }
        std::task::Poll::Pending
    })
    .await
}

async fn post_cdn_once(
    http: &dyn HttpTransport,
    timeout: Duration,
    ip: Ipv4Addr,
    path: String,
    sequence: u32,
    body: Vec<u8>,
    close_connection: bool,
) -> std::result::Result<CdnFields, PostAttemptError> {
    let url = url::Url::parse(&format!("http://{ip}:443{path}"))
        .map_err(|error| PostAttemptError::Fatal(anyhow::Error::new(error)))?;
    let mut headers = vec![
        ("Accept".into(), "*/*".into()),
        ("Content-Type".into(), "application/octet-stream".into()),
        ("User-Agent".into(), "MicroMessenger Client".into()),
        ("C-Seq".into(), sequence.to_string()),
    ];
    if close_connection {
        headers.push(("Connection".into(), "close".into()));
    }
    let request = HttpRequest {
        method: HttpMethod::Post,
        url,
        headers,
        body,
        timeout,
        max_response_bytes: MAX_CDN_BODY,
    };
    let response =
        http.send(request)
            .await
            .map_err(|error| match find_transport_error(&error) {
                Some(TransportError::Disconnected) => PostAttemptError::Retryable {
                    error,
                    prefer_failover: true,
                },
                Some(TransportError::Timeout | TransportError::Interrupted) => {
                    PostAttemptError::Retryable {
                        error,
                        prefer_failover: false,
                    }
                }
                Some(TransportError::ResponseTooLarge | TransportError::DestinationNotAllowed)
                | None => PostAttemptError::Fatal(error),
            })?;
    let status = response.status;
    if status != 200 {
        let error = anyhow::anyhow!("CDN HTTP status {status}");
        return if is_retryable_http_status(status) {
            Err(PostAttemptError::Retryable {
                error,
                prefer_failover: true,
            })
        } else {
            Err(PostAttemptError::Fatal(error))
        };
    }
    decode_cdn_reply(&response.body)
}

pub(crate) struct AsyncCdnSession<'a> {
    client: &'a CdnClient,
    endpoints: Vec<Ipv4Addr>,
    policy: RetryPolicy,
    http: &'a dyn HttpTransport,
    clock: &'a dyn Clock,
    current_ip: usize,
    had_success_on_current_ip: bool,
    ip_cooldown_until_ms: Vec<u64>,
    force_close_next: bool,
}

impl<'a> AsyncCdnSession<'a> {
    fn new(
        client: &'a CdnClient,
        endpoints: Vec<Ipv4Addr>,
        policy: RetryPolicy,
        http: &'a dyn HttpTransport,
        clock: &'a dyn Clock,
    ) -> Self {
        let current_ip = if endpoints.is_empty() {
            0
        } else {
            client.preferred_ip.load(Ordering::Relaxed) % endpoints.len()
        };
        let ip_cooldown_until_ms = vec![0; endpoints.len()];
        Self {
            client,
            endpoints,
            policy,
            http,
            clock,
            current_ip,
            had_success_on_current_ip: false,
            ip_cooldown_until_ms,
            force_close_next: false,
        }
    }

    pub(crate) fn endpoints(&self) -> &[Ipv4Addr] {
        &self.endpoints
    }

    pub(crate) fn ip(&self, index: usize) -> Ipv4Addr {
        self.endpoints[index % self.endpoints.len()]
    }

    pub(crate) fn current_ip(&self) -> usize {
        self.current_ip % self.endpoints.len()
    }

    pub(crate) fn http(&self) -> &'a dyn HttpTransport {
        self.http
    }

    pub(crate) fn clock(&self) -> &'a dyn Clock {
        self.clock
    }

    pub(crate) fn timeout(&self) -> Duration {
        self.client.timeout
    }

    pub(crate) fn backoff(&self, attempt: usize) -> Option<Duration> {
        self.policy.backoffs.get(attempt).copied()
    }

    pub(crate) fn sleep_slice(&self) -> Duration {
        self.policy.sleep_slice
    }

    pub(crate) fn take_force_close(&mut self) -> bool {
        std::mem::take(&mut self.force_close_next)
    }

    pub(crate) fn mark_ip_success(&mut self, ip_index: usize) {
        let now = self.clock.monotonic_ms();
        let cooled = self
            .ip_cooldown_until_ms
            .get(ip_index)
            .is_some_and(|&until| until > now);
        if cooled && self.current_ip != ip_index {
            // A sibling request already in flight before failover succeeded;
            // keep the cooldown and stay on the switched endpoint.
            return;
        }
        if let Some(slot) = self.ip_cooldown_until_ms.get_mut(ip_index) {
            *slot = 0;
        }
        self.current_ip = ip_index;
        self.had_success_on_current_ip = true;
        self.client.preferred_ip.store(ip_index, Ordering::Relaxed);
    }

    fn mark_ip_cooldown(&mut self, ip_index: usize) {
        if let Some(slot) = self.ip_cooldown_until_ms.get_mut(ip_index) {
            *slot = self.clock.monotonic_ms().saturating_add(CDN_IP_COOLDOWN_MS);
        }
    }

    fn pick_next_ip(&self, exclude: usize) -> usize {
        if self.endpoints.len() <= 1 {
            return 0;
        }
        let now = self.clock.monotonic_ms();
        let mut fallback = (exclude + 1) % self.endpoints.len();
        let mut earliest = self.ip_cooldown_until_ms[fallback];
        for step in 1..self.endpoints.len() {
            let candidate = (exclude + step) % self.endpoints.len();
            let until = self.ip_cooldown_until_ms[candidate];
            if until <= now {
                return candidate;
            }
            if until < earliest {
                earliest = until;
                fallback = candidate;
            }
        }
        fallback
    }

    pub(crate) fn choose_retry_ip(
        &mut self,
        failed_ip: usize,
        prefer_failover: bool,
        retried_same_ip: &mut bool,
    ) -> usize {
        let retry_same_ip = !prefer_failover
            && self.had_success_on_current_ip
            && self.current_ip == failed_ip
            && !*retried_same_ip;
        if retry_same_ip {
            *retried_same_ip = true;
            return failed_ip;
        }
        self.mark_ip_cooldown(failed_ip);
        let next = self.pick_next_ip(failed_ip);
        if self.current_ip == failed_ip && next != failed_ip {
            self.current_ip = next;
            self.had_success_on_current_ip = false;
        }
        *retried_same_ip = false;
        next
    }

    async fn post_once(
        &self,
        ip: Ipv4Addr,
        path: &str,
        sequence: u32,
        body: &[u8],
        close_connection: bool,
    ) -> std::result::Result<CdnFields, PostAttemptError> {
        post_cdn_once(
            self.http,
            self.client.timeout,
            ip,
            path.to_owned(),
            sequence,
            body.to_vec(),
            close_connection,
        )
        .await
    }

    pub(crate) async fn post(
        &mut self,
        path: &str,
        fields: &CdnFields,
        check_fence: impl FnMut() -> Result<()>,
    ) -> Result<CdnFields> {
        self.post_counted(path, fields, check_fence)
            .await
            .map(|(reply, _)| reply)
            .map_err(|failure| failure.error)
    }

    /// [`Self::post`], also returning how many HTTP attempts the request took and,
    /// on failure, why the session gave up.
    pub(crate) async fn post_counted(
        &mut self,
        path: &str,
        fields: &CdnFields,
        mut check_fence: impl FnMut() -> Result<()>,
    ) -> std::result::Result<(CdnFields, u32), CdnPostFailure> {
        let (sequence, body) =
            cdn_request_body(path, fields, self.client.config.uin, &self.endpoints)
                .map_err(|error| CdnPostFailure::local(error, 0))?;
        let mut ip_index = self.current_ip();
        let mut retried_same_ip = false;
        let mut close_connection = self.take_force_close();
        let max_attempts = self.policy.backoffs.len() + 1;
        for attempt in 0..max_attempts {
            let attempts = attempt as u32 + 1;
            let ip = self.endpoints[ip_index];
            match self
                .post_once(ip, path, sequence, &body, close_connection)
                .await
            {
                Ok(reply) => {
                    self.mark_ip_success(ip_index);
                    return Ok((reply, attempts));
                }
                Err(PostAttemptError::Fatal(error)) => {
                    return Err(CdnPostFailure::attempt(error, attempts))
                }
                Err(PostAttemptError::Retryable {
                    error,
                    prefer_failover,
                }) => {
                    let Some(&delay) = self.policy.backoffs.get(attempt) else {
                        return Err(CdnPostFailure::attempt(error, attempts));
                    };
                    ip_index =
                        self.choose_retry_ip(ip_index, prefer_failover, &mut retried_same_ip);
                    close_connection = true;
                    sleep_with_fence_async(
                        self.clock,
                        delay,
                        self.policy.sleep_slice,
                        &mut check_fence,
                    )
                    .await
                    .map_err(|error| CdnPostFailure::local(error, attempts))?;
                }
            }
        }
        unreachable!("max_attempts is always at least 1")
    }

    /// Move to the next CDN address and force a fresh connection on the next
    /// request, as the official client does after a server error it retries.
    pub(crate) fn switch_endpoint(&mut self) {
        let current = self.current_ip();
        self.switch_endpoint_from(current);
    }

    /// Move away from `failed_ip`, deprioritizing it for [`CDN_IP_COOLDOWN_MS`]
    /// and forcing a fresh connection on the next request.
    pub(crate) fn switch_endpoint_from(&mut self, failed_ip: usize) -> usize {
        self.force_close_next = true;
        self.mark_ip_cooldown(failed_ip);
        let next = self.pick_next_ip(failed_ip);
        if self.current_ip == failed_ip && next != failed_ip {
            self.current_ip = next;
            self.had_success_on_current_ip = false;
        }
        next
    }

    /// Wait before retrying a server error, polling the caller's fence.
    pub(crate) async fn wait(
        &self,
        delay: Duration,
        check_fence: &mut impl FnMut() -> Result<()>,
    ) -> Result<()> {
        sleep_with_fence_async(self.clock, delay, self.policy.sleep_slice, check_fence).await
    }
}

pub struct CdnClient {
    config: CdnConfig,
    timeout: Duration,
    preferred_ip: AtomicUsize,
}
fn large_file_path(path: &str, uin: u64, sequence: u32) -> bool {
    let parts: Vec<_> = path.split('/').collect();
    parts.len() == 6
        && parts[0].is_empty()
        && parts[1] == "cdn"
        && parts[2] == uin.to_string()
        && sequence > 0
        && parts[3] == sequence.to_string()
        && matches!(parts[4], "4" | "5" | "7")
        && matches!(parts[5], "apply" | "uploadblock" | "fin" | "complete")
}
impl CdnClient {
    pub fn new(config: CdnConfig, timeout: Duration) -> Result<Self> {
        config.validate()?;
        ensure!(
            !timeout.is_zero() && timeout <= Duration::from_secs(120),
            "Invalid CDN timeout"
        );
        Ok(Self {
            config,
            timeout,
            preferred_ip: AtomicUsize::new(0),
        })
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn session(&self) -> CdnSession<'_> {
        let mut endpoints = Vec::with_capacity(self.config.server_ips.len());
        for ip in &self.config.server_ips {
            let endpoint = SocketAddr::from((*ip, 443));
            if !endpoints.contains(&endpoint) {
                endpoints.push(endpoint);
            }
        }
        CdnSession::new(self, endpoints, RetryPolicy::DEFAULT)
    }
    pub(crate) fn async_session<'a>(
        &'a self,
        http: &'a dyn HttpTransport,
        clock: &'a dyn Clock,
    ) -> AsyncCdnSession<'a> {
        let mut endpoints = Vec::with_capacity(self.config.server_ips.len());
        for ip in &self.config.server_ips {
            if !endpoints.contains(ip) {
                endpoints.push(*ip);
            }
        }
        AsyncCdnSession::new(self, endpoints, RetryPolicy::DEFAULT, http, clock)
    }
    /// Download and decrypt one bounded CDN media object into memory.
    #[deprecated(
        since = "3.2.0",
        note = "use `CdnClient::download_async`; blocking APIs are removed in 4.0 (#701)"
    )]
    #[cfg(not(target_arch = "wasm32"))]
    pub fn download(&self, descriptor: &MediaDescriptor) -> Result<DownloadedMedia> {
        self.download_with_progress(descriptor, |_, _| Ok(()))
    }
    /// Asynchronously download and decrypt one bounded CDN media object into
    /// memory using a pluggable [`HttpTransport`] and [`Clock`].
    pub async fn download_async(
        &self,
        descriptor: &MediaDescriptor,
        http: &dyn HttpTransport,
        clock: &dyn Clock,
    ) -> Result<DownloadedMedia> {
        self.download_with_progress_async(descriptor, http, clock, |_, _| Ok(()))
            .await
    }
    /// Download and decrypt one bounded CDN media object into memory while
    /// reporting cumulative ciphertext progress before each chunk.
    #[deprecated(
        since = "3.2.0",
        note = "use `CdnClient::download_with_progress_async`; blocking APIs are removed in 4.0 (#701)"
    )]
    #[cfg(not(target_arch = "wasm32"))]
    pub fn download_with_progress(
        &self,
        descriptor: &MediaDescriptor,
        progress: impl FnMut(u64, Option<u64>) -> Result<()>,
    ) -> Result<DownloadedMedia> {
        let mut session = self.session();
        let mut bytes = vec![];
        let receipt = self.download_on_route(
            descriptor,
            DownloadRoute::Standard,
            progress,
            |path, fields, fence| session.post(path, fields, fence),
            &mut bytes,
        )?;
        Ok(DownloadedMedia::from_receipt(receipt, bytes))
    }
    /// Asynchronously download and decrypt one bounded CDN media object into
    /// memory while reporting cumulative ciphertext progress before each chunk.
    pub async fn download_with_progress_async(
        &self,
        descriptor: &MediaDescriptor,
        http: &dyn HttpTransport,
        clock: &dyn Clock,
        progress: impl FnMut(u64, Option<u64>) -> Result<()>,
    ) -> Result<DownloadedMedia> {
        let mut session = self.async_session(http, clock);
        let mut bytes = vec![];
        let receipt = self
            .download_on_route_async(
                descriptor,
                DownloadRoute::Standard,
                clock,
                progress,
                &mut session,
                &mut bytes,
            )
            .await?;
        Ok(DownloadedMedia::from_receipt(receipt, bytes))
    }
    /// Download into `sink`, decrypting each piece as it arrives, so the object
    /// is never held in memory. Every check [`Self::download_with_progress`]
    /// makes is made on the returned receipt. Until this returns `Ok`, the
    /// bytes in `sink` are unverified: on an error the caller must discard them.
    #[deprecated(
        since = "3.2.0",
        note = "use `CdnClient::download_to_with_progress_async`; blocking APIs are removed in 4.0 (#701)"
    )]
    #[cfg(not(target_arch = "wasm32"))]
    pub fn download_to_with_progress(
        &self,
        descriptor: &MediaDescriptor,
        progress: impl FnMut(u64, Option<u64>) -> Result<()>,
        sink: &mut dyn std::io::Write,
    ) -> Result<DownloadReceipt> {
        let mut session = self.session();
        self.download_on_route(
            descriptor,
            DownloadRoute::Standard,
            progress,
            |path, fields, fence| session.post(path, fields, fence),
            sink,
        )
    }
    /// Asynchronously download into `sink`, decrypting each piece as it arrives
    /// without buffering the whole object in memory. Until this returns `Ok`,
    /// bytes written to `sink` are unverified and must be discarded on error.
    pub async fn download_to_with_progress_async(
        &self,
        descriptor: &MediaDescriptor,
        http: &dyn HttpTransport,
        clock: &dyn Clock,
        progress: impl FnMut(u64, Option<u64>) -> Result<()>,
        sink: &mut (impl AsyncDownloadSink + ?Sized),
    ) -> Result<DownloadReceipt> {
        let mut session = self.async_session(http, clock);
        self.download_on_route_async(
            descriptor,
            DownloadRoute::Standard,
            clock,
            progress,
            &mut session,
            sink,
        )
        .await
    }
    /// Download a storage object, as the official client does for sticker pack
    /// archives: `POST /downloadstorage` with the storage request fields
    /// (`apptype` 10, `isstorevideo` 0, `nocheckaeskey` 1, `enablehit` 1,
    /// `existancecheck` 0 and `filekey`). `file_key` is the caller's task ID
    /// for the object; it correlates requests and is not a credential. Only
    /// whole-file descriptors are accepted; the downloaded bytes get the same
    /// size and integrity checks as an ordinary file download.
    #[deprecated(
        since = "3.2.0",
        note = "use `CdnClient::download_storage_with_progress_async`; blocking APIs are removed in 4.0 (#701)"
    )]
    #[cfg(not(target_arch = "wasm32"))]
    pub fn download_storage_with_progress(
        &self,
        descriptor: &MediaDescriptor,
        file_key: &str,
        progress: impl FnMut(u64, Option<u64>) -> Result<()>,
    ) -> Result<DownloadedMedia> {
        let mut session = self.session();
        let mut bytes = vec![];
        let receipt = self.download_on_route(
            descriptor,
            DownloadRoute::Storage(file_key),
            progress,
            |path, fields, fence| session.post(path, fields, fence),
            &mut bytes,
        )?;
        Ok(DownloadedMedia::from_receipt(receipt, bytes))
    }
    /// Asynchronously download a CDN storage object (`POST /downloadstorage`)
    /// using a pluggable [`HttpTransport`] and [`Clock`].
    pub async fn download_storage_with_progress_async(
        &self,
        descriptor: &MediaDescriptor,
        file_key: &str,
        http: &dyn HttpTransport,
        clock: &dyn Clock,
        progress: impl FnMut(u64, Option<u64>) -> Result<()>,
    ) -> Result<DownloadedMedia> {
        let mut session = self.async_session(http, clock);
        let mut bytes = vec![];
        let receipt = self
            .download_on_route_async(
                descriptor,
                DownloadRoute::Storage(file_key),
                clock,
                progress,
                &mut session,
                &mut bytes,
            )
            .await?;
        Ok(DownloadedMedia::from_receipt(receipt, bytes))
    }
    /// Download an incoming voice note over CDN (`POST /download` with `filetype = 15`),
    /// bounded to [`MAX_VOICE_CDN_BYTES`] (16 MiB) and tolerating transcoded length
    /// differences from `expected_bytes`.
    #[deprecated(
        since = "3.2.0",
        note = "use `CdnClient::download_voice_with_progress_async`; blocking APIs are removed in 4.0 (#701)"
    )]
    #[cfg(not(target_arch = "wasm32"))]
    pub fn download_voice_with_progress(
        &self,
        descriptor: &VoiceCdnDescriptor,
        progress: impl FnMut(u64, Option<u64>) -> Result<()>,
    ) -> Result<Vec<u8>> {
        let mut session = self.session();
        let internal = MediaDescriptor {
            file_id: descriptor.file_id.clone(),
            aes_key: descriptor.aes_key.clone(),
            quality: MediaQuality::File,
            expected_bytes: descriptor.expected_bytes,
            expected_md5: None,
            strict_size: false,
            expires_at: None,
        };
        let mut bytes = vec![];
        self.download_on_route(
            &internal,
            DownloadRoute::Voice,
            progress,
            |path, fields, fence| session.post(path, fields, fence),
            &mut bytes,
        )?;
        Ok(bytes)
    }
    /// Asynchronously download an incoming voice note over CDN (`POST /download`
    /// with `filetype = 15`), bounded to [`MAX_VOICE_CDN_BYTES`] (16 MiB) and
    /// tolerating transcoded length differences from `expected_bytes`.
    pub async fn download_voice_with_progress_async(
        &self,
        descriptor: &VoiceCdnDescriptor,
        http: &dyn HttpTransport,
        clock: &dyn Clock,
        progress: impl FnMut(u64, Option<u64>) -> Result<()>,
    ) -> Result<Vec<u8>> {
        let mut session = self.async_session(http, clock);
        let internal = MediaDescriptor {
            file_id: descriptor.file_id.clone(),
            aes_key: descriptor.aes_key.clone(),
            quality: MediaQuality::File,
            expected_bytes: descriptor.expected_bytes,
            expected_md5: None,
            strict_size: false,
            expires_at: None,
        };
        let mut bytes = vec![];
        self.download_on_route_async(
            &internal,
            DownloadRoute::Voice,
            clock,
            progress,
            &mut session,
            &mut bytes,
        )
        .await?;
        Ok(bytes)
    }
    #[cfg(all(test, not(target_arch = "wasm32")))]
    fn download_voice_with_transport(
        &self,
        descriptor: &VoiceCdnDescriptor,
        progress: impl FnMut(u64, Option<u64>) -> Result<()>,
        mut post: impl FnMut(&str, &CdnFields) -> Result<CdnFields>,
    ) -> Result<Vec<u8>> {
        let internal = MediaDescriptor {
            file_id: descriptor.file_id.clone(),
            aes_key: descriptor.aes_key.clone(),
            quality: MediaQuality::File,
            expected_bytes: descriptor.expected_bytes,
            expected_md5: None,
            strict_size: false,
            expires_at: None,
        };
        let mut bytes = vec![];
        self.download_on_route(
            &internal,
            DownloadRoute::Voice,
            progress,
            |path, fields, _| post(path, fields),
            &mut bytes,
        )?;
        Ok(bytes)
    }
    #[cfg(all(test, not(target_arch = "wasm32")))]
    fn download_with_transport(
        &self,
        descriptor: &MediaDescriptor,
        progress: impl FnMut(u64, Option<u64>) -> Result<()>,
        mut post: impl FnMut(&str, &CdnFields) -> Result<CdnFields>,
    ) -> Result<DownloadedMedia> {
        let mut bytes = vec![];
        let receipt = self.download_on_route(
            descriptor,
            DownloadRoute::Standard,
            progress,
            |path, fields, _| post(path, fields),
            &mut bytes,
        )?;
        Ok(DownloadedMedia::from_receipt(receipt, bytes))
    }
    #[cfg(not(target_arch = "wasm32"))]
    fn download_on_route(
        &self,
        descriptor: &MediaDescriptor,
        route: DownloadRoute<'_>,
        mut progress: impl FnMut(u64, Option<u64>) -> Result<()>,
        mut post: impl FnMut(&str, &CdnFields, &mut dyn FnMut() -> Result<()>) -> Result<CdnFields>,
        sink: &mut dyn std::io::Write,
    ) -> Result<DownloadReceipt> {
        let now_unix_secs = if descriptor.expires_at.is_some() {
            Some(crate::wire::unix_time()? as u64)
        } else {
            None
        };
        let mut state = DownloadState::new(descriptor, route, now_unix_secs)?;
        for sequence in 1..=state.max_sequences {
            let (position, total) = state.progress_snapshot();
            progress(position, total)?;
            let (path, fields) = state.build_request(&self.config, sequence);
            let reply = post(path, &fields, &mut || progress(position, total))?;
            let (count, done) = state.accept_reply_plaintext(sequence, &reply)?;
            if count > 0 {
                sink.write_all(&state.plain[..count])?;
            }
            let (next_position, next_total) = state.progress_snapshot();
            progress(next_position, next_total)?;
            if done {
                break;
            }
        }
        let count = state.finalize_plaintext()?;
        if count > 0 {
            sink.write_all(&state.plain[..count])?;
        }
        sink.flush()?;
        state.into_receipt()
    }
    #[expect(clippy::too_many_lines)]
    async fn download_on_route_async(
        &self,
        descriptor: &MediaDescriptor,
        route: DownloadRoute<'_>,
        clock: &dyn Clock,
        mut progress: impl FnMut(u64, Option<u64>) -> Result<()>,
        session: &mut AsyncCdnSession<'_>,
        sink: &mut (impl AsyncDownloadSink + ?Sized),
    ) -> Result<DownloadReceipt> {
        struct DownloadRangeJob {
            start: usize,
            requested_end: usize,
            seq: u32,
            path: &'static str,
            body: Vec<u8>,
            ip_index: usize,
            attempt: usize,
            retried_same_ip: bool,
            close_connection: bool,
        }
        struct PendingDownloadRange {
            job: DownloadRangeJob,
            remaining: Duration,
        }

        let now_unix_secs = if descriptor.expires_at.is_some() {
            Some(u64::from(clock.unix_time_secs()?))
        } else {
            None
        };
        let mut state = DownloadState::new(descriptor, route, now_unix_secs)?;

        // Fetch range 0 first to establish the authoritative total size and
        // response metadata before pipelining subsequent ranges.
        let (position, total) = state.progress_snapshot();
        progress(position, total)?;
        let (path, fields) = state.build_request(&self.config, 1);
        let reply = session
            .post(path, &fields, || progress(position, total))
            .await?;
        let (count, mut done) = state.accept_reply_plaintext(1, &reply)?;
        if count > 0 {
            sink.write_all(&state.plain[..count]).await?;
        }
        let (next_position, next_total) = state.progress_snapshot();
        progress(next_position, next_total)?;

        if !done {
            let mut next_sequence = 2u32;
            let mut accepted_ranges = 1u32;
            let mut concurrency = if state.position < state.chunk_bytes {
                1
            } else {
                CDN_DOWNLOAD_CONCURRENCY
            };
            let mut next_dispatch_pos = state.position;
            let mut in_flight_jobs: Vec<DownloadRangeJob> = Vec::new();
            let mut in_flight_futs: Vec<
                TransportFuture<'_, std::result::Result<CdnFields, PostAttemptError>>,
            > = Vec::new();
            let mut pending: Vec<PendingDownloadRange> = Vec::new();
            let mut ready: BTreeMap<usize, (u32, usize, CdnFields)> = BTreeMap::new();
            let slice = session.sleep_slice().max(Duration::from_millis(1));

            while !done {
                let mut i = 0;
                while i < pending.len() {
                    if pending[i].remaining.is_zero() {
                        let (position, total) = state.progress_snapshot();
                        progress(position, total)?;
                        let job = pending.swap_remove(i).job;
                        let ip = session.ip(job.ip_index);
                        let fut = Box::pin(post_cdn_once(
                            session.http(),
                            session.timeout(),
                            ip,
                            job.path.to_owned(),
                            job.seq,
                            job.body.clone(),
                            job.close_connection,
                        ));
                        in_flight_jobs.push(job);
                        in_flight_futs.push(fut);
                    } else {
                        i += 1;
                    }
                }

                while next_dispatch_pos < state.total
                    && in_flight_jobs.len() + pending.len() + ready.len() < concurrency
                    && accepted_ranges
                        .saturating_add((in_flight_jobs.len() + pending.len() + ready.len()) as u32)
                        < state.max_sequences
                {
                    let (position, total) = state.progress_snapshot();
                    progress(position, total)?;
                    let start = next_dispatch_pos;
                    let requested_end = (state.total - 1).min(start + state.chunk_bytes - 1);
                    let seq = next_sequence;
                    next_sequence = next_sequence
                        .checked_add(1)
                        .ok_or_else(|| anyhow::anyhow!("CDN sequence overflow"))?;
                    let (path, fields) =
                        state.build_request_range(&self.config, seq, start, requested_end);
                    let (_, body) =
                        cdn_request_body(path, &fields, self.config.uin, session.endpoints())?;
                    let ip_index = session.current_ip();
                    let close_connection = session.take_force_close();
                    let ip = session.ip(ip_index);
                    let fut = Box::pin(post_cdn_once(
                        session.http(),
                        session.timeout(),
                        ip,
                        path.to_owned(),
                        seq,
                        body.clone(),
                        close_connection,
                    ));
                    in_flight_jobs.push(DownloadRangeJob {
                        start,
                        requested_end,
                        seq,
                        path,
                        body,
                        ip_index,
                        attempt: 0,
                        retried_same_ip: false,
                        close_connection,
                    });
                    in_flight_futs.push(fut);
                    next_dispatch_pos = requested_end + 1;
                }

                if in_flight_futs.is_empty() && pending.is_empty() {
                    break;
                }

                let sleep_step = pending
                    .iter()
                    .map(|item| item.remaining)
                    .min()
                    .map(|min| min.min(slice));
                let before_ms = session.clock().monotonic_ms();
                match poll_pool_or_timer(&mut in_flight_futs, session.clock(), sleep_step).await {
                    PoolEvent::Timer => {
                        let elapsed = Duration::from_millis(
                            session.clock().monotonic_ms().saturating_sub(before_ms),
                        );
                        let advance = sleep_step.unwrap().max(elapsed);
                        for item in &mut pending {
                            item.remaining = item.remaining.saturating_sub(advance);
                        }
                        let (position, total) = state.progress_snapshot();
                        progress(position, total)?;
                    }
                    PoolEvent::Completed(completed) => {
                        if !pending.is_empty() {
                            let elapsed = Duration::from_millis(
                                session.clock().monotonic_ms().saturating_sub(before_ms),
                            );
                            for item in &mut pending {
                                item.remaining = item.remaining.saturating_sub(elapsed);
                            }
                        }
                        let mut finished = Vec::with_capacity(completed.len());
                        for (idx, outcome) in completed.into_iter().rev() {
                            let job = in_flight_jobs.swap_remove(idx);
                            drop(in_flight_futs.swap_remove(idx));
                            finished.push((job, outcome));
                        }
                        finished.reverse();
                        for (mut job, outcome) in finished {
                            match outcome {
                                Ok(reply) => {
                                    session.mark_ip_success(job.ip_index);
                                    ready.insert(job.start, (job.seq, job.requested_end, reply));
                                }
                                Err(PostAttemptError::Fatal(error)) => return Err(error),
                                Err(PostAttemptError::Retryable {
                                    error,
                                    prefer_failover,
                                }) => {
                                    let Some(delay) = session.backoff(job.attempt) else {
                                        return Err(error);
                                    };
                                    job.ip_index = session.choose_retry_ip(
                                        job.ip_index,
                                        prefer_failover,
                                        &mut job.retried_same_ip,
                                    );
                                    job.attempt += 1;
                                    job.close_connection = true;
                                    pending.push(PendingDownloadRange {
                                        job,
                                        remaining: delay,
                                    });
                                }
                            }
                        }
                    }
                }

                while let Some((seq, requested_end, reply)) = ready.remove(&state.position) {
                    let expected_next = requested_end + 1;
                    let (count, chunk_done) = state.accept_reply_plaintext(seq, &reply)?;
                    accepted_ranges += 1;
                    if count > 0 {
                        sink.write_all(&state.plain[..count]).await?;
                    }
                    let (next_position, next_total) = state.progress_snapshot();
                    progress(next_position, next_total)?;
                    if chunk_done {
                        done = true;
                        break;
                    }
                    if state.position != expected_next {
                        // A non-strict endpoint returned a shorter range than
                        // requested; discard prefetched ranges and continue
                        // sequentially from the actual position.
                        in_flight_jobs.clear();
                        in_flight_futs.clear();
                        pending.clear();
                        ready.clear();
                        next_dispatch_pos = state.position;
                        concurrency = 1;
                        break;
                    }
                }
            }
        }
        let count = state.finalize_plaintext()?;
        if count > 0 {
            sink.write_all(&state.plain[..count]).await?;
        }
        sink.flush().await?;
        state.into_receipt()
    }
    /// Upload one prepared in-memory media object to WeChat CDN.
    #[deprecated(
        since = "3.2.0",
        note = "use `CdnClient::upload_async`; blocking APIs are removed in 4.0 (#701)"
    )]
    #[cfg(not(target_arch = "wasm32"))]
    pub fn upload(&self, prepared: &PreparedUpload) -> Result<UploadedMedia> {
        self.upload_with_progress(prepared, |_, _| Ok(()))
    }
    /// Asynchronously upload one prepared in-memory media object to WeChat CDN
    /// using a pluggable [`HttpTransport`] and [`Clock`].
    pub async fn upload_async(
        &self,
        prepared: &PreparedUpload,
        http: &dyn HttpTransport,
        clock: &dyn Clock,
    ) -> Result<UploadedMedia> {
        self.upload_with_progress_async(prepared, http, clock, |_, _| Ok(()))
            .await
    }
    /// Upload one prepared in-memory media object to WeChat CDN while reporting
    /// cumulative encrypted bytes sent before each chunk.
    #[deprecated(
        since = "3.2.0",
        note = "use `CdnClient::upload_with_progress_async`; blocking APIs are removed in 4.0 (#701)"
    )]
    #[cfg(not(target_arch = "wasm32"))]
    pub fn upload_with_progress(
        &self,
        prepared: &PreparedUpload,
        progress: impl FnMut(u64, Option<u64>) -> Result<()>,
    ) -> Result<UploadedMedia> {
        let mut session = self.session();
        self.upload_with_transport(
            UploadRef::Memory(prepared),
            progress,
            |path, fields, fence| session.post(path, fields, fence),
        )
    }
    /// Asynchronously upload one prepared in-memory media object while
    /// reporting cumulative encrypted bytes sent before each chunk.
    pub async fn upload_with_progress_async(
        &self,
        prepared: &PreparedUpload,
        http: &dyn HttpTransport,
        clock: &dyn Clock,
        progress: impl FnMut(u64, Option<u64>) -> Result<()>,
    ) -> Result<UploadedMedia> {
        let mut session = self.async_session(http, clock);
        self.upload_with_transport_async(UploadRef::Memory(prepared), progress, &mut session)
            .await
    }
    /// [`Self::upload_with_progress`] for an upload read from a file in steps.
    /// The requests are the same as for the equivalent in-memory upload.
    #[deprecated(
        since = "3.2.0",
        note = "use `CdnClient::upload_source_with_progress_async`; blocking APIs are removed in 4.0 (#701)"
    )]
    #[cfg(not(target_arch = "wasm32"))]
    pub fn upload_file_with_progress(
        &self,
        prepared: &PreparedFileUpload,
        progress: impl FnMut(u64, Option<u64>) -> Result<()>,
    ) -> Result<UploadedMedia> {
        let mut session = self.session();
        self.upload_with_transport(
            UploadRef::File(prepared),
            progress,
            |path, fields, fence| session.post(path, fields, fence),
        )
    }
    /// Asynchronously upload an object streamed from a [`PreparedAsyncUpload`]
    /// in steps without buffering the full ciphertext in memory.
    pub async fn upload_source_with_progress_async(
        &self,
        prepared: &PreparedAsyncUpload,
        http: &dyn HttpTransport,
        clock: &dyn Clock,
        progress: impl FnMut(u64, Option<u64>) -> Result<()>,
    ) -> Result<UploadedMedia> {
        let mut session = self.async_session(http, clock);
        self.upload_with_transport_async(UploadRef::Async(prepared), progress, &mut session)
            .await
    }
    #[cfg(not(target_arch = "wasm32"))]
    fn upload_with_transport(
        &self,
        prepared: UploadRef<'_>,
        mut progress: impl FnMut(u64, Option<u64>) -> Result<()>,
        mut post: impl FnMut(&str, &CdnFields, &mut dyn FnMut() -> Result<()>) -> Result<CdnFields>,
    ) -> Result<UploadedMedia> {
        prepared.validate()?;
        let total = prepared.encrypted_len();
        let path = legacy_upload_path(prepared.kind(), prepared.plaintext_bytes() as usize, total)?;
        let mut file_id = None;
        let mut chunks = prepared.chunks();
        let mut sequence = 0u32;
        while chunks.position() < total {
            let start = chunks.position();
            sequence += 1;
            progress(start as u64, Some(total as u64))?;
            let chunk = chunks.next(UPLOAD_CHUNK)?;
            let end = start + chunk.len() - 1;
            let mut fields = upload_fields(&self.config, prepared, sequence, start, &chunk)?;
            fields.insert("filedata".into(), chunk.to_vec());
            let reply = post(path, &fields, &mut || {
                progress(start as u64, Some(total as u64))
            })?;
            validate_upload_reply(&reply, sequence, start, end, &mut file_id)?;
            // The final correlated acknowledgement must reach the caller so it
            // can save completion before applying cancellation/logout fences.
            if end + 1 < total {
                progress((end + 1) as u64, Some(total as u64))?;
            }
        }
        let file_id =
            file_id.ok_or_else(|| anyhow::anyhow!("CDN upload returned no file identifier"))?;
        Ok(prepared.uploaded(file_id, None, None))
    }
    async fn upload_with_transport_async(
        &self,
        prepared: UploadRef<'_>,
        mut progress: impl FnMut(u64, Option<u64>) -> Result<()>,
        session: &mut AsyncCdnSession<'_>,
    ) -> Result<UploadedMedia> {
        prepared.validate()?;
        let total = prepared.encrypted_len();
        let path = legacy_upload_path(prepared.kind(), prepared.plaintext_bytes() as usize, total)?;
        let mut file_id = None;
        let mut chunks = prepared.chunks();
        let mut sequence = 0u32;
        while chunks.position() < total {
            let start = chunks.position();
            sequence += 1;
            progress(start as u64, Some(total as u64))?;
            let chunk = chunks.next_async(UPLOAD_CHUNK).await?;
            let end = start + chunk.len() - 1;
            let mut fields = upload_fields(&self.config, prepared, sequence, start, &chunk)?;
            fields.insert("filedata".into(), chunk.to_vec());
            let reply = session
                .post(path, &fields, || progress(start as u64, Some(total as u64)))
                .await?;
            validate_upload_reply(&reply, sequence, start, end, &mut file_id)?;
            if end + 1 < total {
                progress((end + 1) as u64, Some(total as u64))?;
            }
        }
        let file_id =
            file_id.ok_or_else(|| anyhow::anyhow!("CDN upload returned no file identifier"))?;
        Ok(prepared.uploaded(file_id, None, None))
    }
}

struct DownloadState<'a> {
    descriptor: &'a MediaDescriptor,
    storage_key: Option<&'a str>,
    voice: bool,
    large: bool,
    large_video: bool,
    strict_transfer: bool,
    plaintext_limit: usize,
    chunk_bytes: usize,
    ciphertext_limit: usize,
    expected_ciphertext: Option<usize>,
    max_sequences: u32,
    position: usize,
    total: usize,
    decryptor: Aes128EcbDecryptor,
    plain: zeroize::Zeroizing<Vec<u8>>,
    plaintext_bytes: usize,
    plaintext_prefix: [u8; 3],
    plaintext_prefix_len: usize,
    plaintext_md5: Md5Hasher,
    plaintext_sha256: Sha256Hasher,
    substituted_filetype: Option<u32>,
    picture_format: Option<u32>,
    server_md5: Option<String>,
    observe_video: bool,
    video_reply: VideoReplyMetadata,
    video_selected_response: Option<bool>,
    video_response_md5: Option<String>,
    video_response_bytes: Option<u64>,
}

impl<'a> DownloadState<'a> {
    fn new(
        descriptor: &'a MediaDescriptor,
        route: DownloadRoute<'a>,
        now_unix_secs: Option<u64>,
    ) -> Result<Self> {
        let storage_key = match route {
            DownloadRoute::Storage(key) => Some(key),
            _ => None,
        };
        let voice = matches!(route, DownloadRoute::Voice);
        if let Some(key) = storage_key {
            ensure!(
                descriptor.quality == MediaQuality::File
                    && !key.is_empty()
                    && key.len() <= 1024
                    && !key.chars().any(char::is_control),
                "Invalid storage download"
            );
        }
        ensure!(
            !descriptor.file_id.is_empty()
                && descriptor.file_id.len() <= 8192
                && !descriptor.file_id.chars().any(|c| c.is_control())
                && descriptor.aes_key.len() == 16,
            "Invalid download descriptor"
        );
        if let Some(expiry) = descriptor.expires_at {
            let now = now_unix_secs.ok_or_else(|| anyhow::anyhow!("Missing clock timestamp"))?;
            ensure!(expiry > now, "media_expired");
        }
        let large = !voice && descriptor.quality == MediaQuality::LargeFile;
        let large_video = !voice
            && descriptor.quality == MediaQuality::Video
            && descriptor.expected_bytes.unwrap_or(0) > MAX_CDN_TRANSFER_BYTES as u64;
        let strict_transfer = large || large_video;
        let plaintext_limit = if voice {
            MAX_VOICE_CDN_BYTES
        } else if large {
            MAX_LARGE_FILE_BYTES
        } else if large_video {
            MAX_VIDEO_DOWNLOAD_BYTES
        } else if descriptor.quality == MediaQuality::Video && descriptor.expected_bytes.is_some() {
            MAX_SMALL_VIDEO_REPLY_BYTES
        } else {
            MAX_CDN_TRANSFER_BYTES
        };
        let chunk_bytes = if strict_transfer { 512 * 1024 } else { 65536 };
        let ciphertext_limit = (plaintext_limit / 16 + 1) * 16;
        let expected_ciphertext = if strict_transfer {
            let expected = usize::try_from(
                descriptor
                    .expected_bytes
                    .ok_or_else(|| anyhow::anyhow!("Large file size is required"))?,
            )?;
            ensure!(
                expected > 0 && expected <= plaintext_limit,
                "Invalid large file size"
            );
            Some((expected / 16 + 1) * 16)
        } else {
            ensure!(
                descriptor
                    .expected_bytes
                    .is_none_or(|size| size <= plaintext_limit as u64),
                "Advertised media size outside limit"
            );
            None
        };
        if large_video {
            ensure!(
                descriptor.expected_md5.as_ref().is_some_and(
                    |md5| md5.len() == 32 && md5.bytes().all(|b| b.is_ascii_hexdigit())
                ),
                "Large video source checksum is required"
            );
        }
        let max_sequences = u32::try_from(ciphertext_limit.div_ceil(chunk_bytes))?;
        Ok(Self {
            descriptor,
            storage_key,
            voice,
            large,
            large_video,
            strict_transfer,
            plaintext_limit,
            chunk_bytes,
            ciphertext_limit,
            expected_ciphertext,
            max_sequences,
            position: 0,
            total: 0,
            decryptor: Aes128EcbDecryptor::new(&descriptor.aes_key)?,
            plain: zeroize::Zeroizing::new(vec![]),
            plaintext_bytes: 0,
            plaintext_prefix: [0; 3],
            plaintext_prefix_len: 0,
            plaintext_md5: Md5Hasher::new()?,
            plaintext_sha256: Sha256Hasher::new()?,
            substituted_filetype: None,
            picture_format: None,
            server_md5: None,
            observe_video: descriptor.quality == MediaQuality::Video && !strict_transfer,
            video_reply: VideoReplyMetadata::default(),
            video_selected_response: None,
            video_response_md5: None,
            video_response_bytes: None,
        })
    }

    fn progress_snapshot(&self) -> (u64, Option<u64>) {
        (
            self.position as u64,
            if self.total == 0 {
                None
            } else {
                Some(self.total as u64)
            },
        )
    }

    fn requested_end(&self) -> usize {
        if self.total == 0 {
            self.chunk_bytes - 1
        } else {
            (self.total - 1).min(self.position + self.chunk_bytes - 1)
        }
    }

    fn build_request(&self, config: &CdnConfig, sequence: u32) -> (&'static str, CdnFields) {
        self.build_request_range(config, sequence, self.position, self.requested_end())
    }

    fn build_request_range(
        &self,
        config: &CdnConfig,
        sequence: u32,
        start: usize,
        requested_end: usize,
    ) -> (&'static str, CdnFields) {
        let filetype = if self.voice {
            15
        } else {
            self.descriptor.quality.filetype()
        };
        let mut fields = shared(config, sequence, filetype);
        for (k, v) in [
            ("wxautostart", 0),
            ("downpicformat", 1),
            ("rangestart", start as u64),
            ("rangeend", requested_end as u64),
        ] {
            put(&mut fields, k, v);
        }
        fields.insert("wxmsgflag".into(), vec![]);
        fields.insert("fileid".into(), self.descriptor.file_id.as_bytes().to_vec());
        if let Some(key) = self.storage_key {
            // The descriptor always carries its AES key, so the official
            // client's conditional `nocheckaeskey` is always 1 here.
            for (k, v) in [
                ("apptype", 10),
                ("isstorevideo", 0),
                ("nocheckaeskey", 1),
                ("enablehit", 1),
                ("existancecheck", 0),
            ] {
                put(&mut fields, k, v);
            }
            fields.insert("filekey".into(), key.as_bytes().to_vec());
        }
        let path = if self.storage_key.is_some() {
            "/downloadstorage"
        } else if self.large {
            "/downloadbig"
        } else {
            "/download"
        };
        (path, fields)
    }

    fn accept_reply_plaintext(
        &mut self,
        sequence: u32,
        reply: &CdnFields,
    ) -> Result<(usize, bool)> {
        let requested_end = self.requested_end();
        let code = integer(reply, "retcode")?;
        ServiceRejected::check_wide(Service::CdnDownload, code)?;
        let response_digest = reply
            .get("rawfilemd5")
            .and_then(|v| std::str::from_utf8(v).ok())
            .filter(|v| v.len() == 32 && v.bytes().all(|b| b.is_ascii_hexdigit()))
            .map(|v| v.to_ascii_lowercase());
        let server_selected = self.descriptor.quality == MediaQuality::Video
            && !self.descriptor.strict_size
            && matches!(integer(reply, "istrans").ok(), Some(13 | 999))
            && integer(reply, "videoformat").ok() == Some(1)
            && integer(reply, "ver").ok() == Some(0);
        if server_selected {
            ensure!(response_digest.is_some(), "media_integrity_failed");
            validate_large_video_reply_fields(reply)?;
            if reply.contains_key("rawfilesize") {
                let size = u64::try_from(integer(reply, "rawfilesize")?)?;
                ensure!(
                    size > 0
                        && size <= self.plaintext_limit as u64
                        && self
                            .video_response_bytes
                            .is_none_or(|previous| previous == size),
                    "Invalid video response size"
                );
                self.video_response_bytes = Some(size);
            }
            for key in [
                "retrysec",
                "isretry",
                "isoverload",
                "isgetcdn",
                "backsrcnum",
                "rsppicformat",
            ] {
                ensure!(
                    !reply.contains_key(key)
                        || (integer(reply, key)? == 0
                            || (key == "backsrcnum" && matches!(integer(reply, key)?, 0..=2))),
                    "Unsupported server_selected-video control: {key}"
                );
            }
            ensure!(
                !reply.contains_key("substituteftype")
                    || matches!(integer(reply, "substituteftype")?, 0 | 4 | 9),
                "Unsupported server_selected-video representation"
            );
        }
        if self.descriptor.quality == MediaQuality::Video {
            ensure!(
                self.video_selected_response
                    .is_none_or(|v| v == server_selected),
                "CDN representation changed during transfer"
            );
            self.video_selected_response = Some(server_selected);
            if let Some(value) = response_digest {
                ensure!(
                    self.video_response_md5.as_ref().is_none_or(|v| v == &value),
                    "CDN representation changed during transfer"
                );
                self.video_response_md5 = Some(value);
            } else if server_selected {
                anyhow::bail!("media_integrity_failed");
            }
        }
        if self.strict_transfer || reply.contains_key("seq") {
            ensure!(
                integer(reply, "seq")? == i64::from(sequence),
                "CDN download reply sequence mismatch"
            );
        }
        if self.large {
            validate_large_download_reply(reply, self.descriptor, &mut self.server_md5)?;
        } else if self.large_video && !server_selected {
            validate_large_video_download_reply(reply, self.descriptor, &mut self.server_md5)?;
        }
        let start = usize::try_from(integer(reply, "rangestart")?)?;
        let end = usize::try_from(integer(reply, "rangeend")?)?;
        let size = usize::try_from(integer(reply, "totalsize")?)?;
        let data = reply
            .get("filedata")
            .ok_or_else(|| anyhow::anyhow!("Missing CDN payload"))?;
        ensure!(
            start == self.position
                && !data.is_empty()
                && size > 0
                && size <= self.ciphertext_limit
                && (server_selected
                    || self
                        .expected_ciphertext
                        .is_none_or(|expected| expected == size))
                && size >= self.position
                && data.len() <= size - self.position
                && end <= requested_end
                && (!self.strict_transfer
                    || server_selected
                    || data.len() == (size - self.position).min(self.chunk_bytes))
                && (self.total == 0 || self.total == size)
                && end == start + data.len() - 1,
            "Inconsistent CDN range response"
        );
        self.total = size;
        self.position += data.len();
        self.plain.resize(data.len() + 16, 0);
        let count = self.decryptor.update(data, &mut self.plain)?;
        self.plaintext_bytes += count;
        ensure!(
            self.plaintext_bytes <= self.plaintext_limit,
            "Decoded CDN body too large"
        );
        self.record_plaintext_prefix(count);
        self.plaintext_md5.update(&self.plain[..count])?;
        self.plaintext_sha256.update(&self.plain[..count])?;
        if !self.large {
            for (key, target) in [
                ("substituteftype", &mut self.substituted_filetype),
                ("rsppicformat", &mut self.picture_format),
            ] {
                if reply.contains_key(key) {
                    let value = u32::try_from(integer(reply, key)?)?;
                    ensure!(
                        target.is_none_or(|previous| previous == value),
                        "CDN representation changed during transfer"
                    );
                    *target = Some(value);
                }
            }
        }
        if self.observe_video {
            self.video_reply.observe(reply);
        }
        Ok((count, self.position == self.total))
    }

    fn finalize_plaintext(&mut self) -> Result<usize> {
        ensure!(
            self.total > 0 && self.position == self.total,
            "CDN transfer did not finish within bound"
        );
        ensure!(
            self.total.is_multiple_of(16) && self.total <= MAX_LARGE_FILE_BYTES + 16,
            "Invalid CDN ciphertext"
        );
        self.plain.resize(32, 0);
        let count = self.decryptor.finalize(&mut self.plain)?;
        self.plaintext_bytes += count;
        ensure!(
            self.plaintext_bytes <= self.plaintext_limit,
            "Decoded CDN body too large"
        );
        self.record_plaintext_prefix(count);
        self.plaintext_md5.update(&self.plain[..count])?;
        self.plaintext_sha256.update(&self.plain[..count])?;
        Ok(count)
    }

    fn record_plaintext_prefix(&mut self, count: usize) {
        let need = self.plaintext_prefix.len() - self.plaintext_prefix_len;
        if need == 0 || count == 0 {
            return;
        }
        let take = need.min(count);
        self.plaintext_prefix[self.plaintext_prefix_len..self.plaintext_prefix_len + take]
            .copy_from_slice(&self.plain[..take]);
        self.plaintext_prefix_len += take;
    }

    fn into_receipt(mut self) -> Result<DownloadReceipt> {
        let size_matches = self
            .descriptor
            .expected_bytes
            .map(|n| n == self.plaintext_bytes as u64);
        let transcoded_original_jpeg = self.descriptor.quality == MediaQuality::Original
            && !self.descriptor.strict_size
            && self.picture_format == Some(1)
            && self.substituted_filetype == Some(1)
            && self.plaintext_prefix_len == 3
            && self.plaintext_prefix == [0xff, 0xd8, 0xff];
        // Normal-video plans are no longer strict so that a selected copy can be accepted, but
        // a video reply the CDN did not mark as selected must still match the advertised size.
        // Non-strict Original image plans similarly allow size divergence only for an explicit
        // CDN-transcoded JPEG response (`rsppicformat=1`, `substituteftype=1`, JPEG SOI prefix).
        let size_rejected = self.video_selected_response != Some(true)
            && (self.strict_transfer
                || self.descriptor.strict_size
                || self.descriptor.quality == MediaQuality::Video
                || (self.descriptor.quality == MediaQuality::Original
                    && !transcoded_original_jpeg))
            && size_matches == Some(false);
        let digest = hex::encode(self.plaintext_md5.finish()?);
        let digest_matches = self.descriptor.expected_md5.as_ref().map(|expected| {
            expected.len() == 32
                && expected.bytes().all(|b| b.is_ascii_hexdigit())
                && digest.eq_ignore_ascii_case(expected)
        });
        if self.observe_video
            && self.video_selected_response != Some(true)
            && (size_rejected || digest_matches == Some(false))
        {
            // Reject exactly as before, but keep comparison facts so a different
            // server-selected representation can be told apart from corruption.
            return Err(self
                .video_reply
                .mismatch(
                    self.descriptor,
                    self.plaintext_bytes,
                    &digest,
                    digest_matches,
                    self.substituted_filetype,
                )
                .into());
        }
        if self.video_selected_response == Some(true) {
            ensure!(
                self.video_response_bytes
                    .is_none_or(|size| size == self.plaintext_bytes as u64),
                "CDN video response size mismatch"
            );
            ensure!(
                self.video_response_md5.as_deref() == Some(digest.as_str()),
                "CDN video response checksum mismatch"
            );
        } else {
            ensure!(!size_rejected, "Advertised media size mismatch");
            ensure!(
                transcoded_original_jpeg || digest_matches != Some(false),
                "Advertised media checksum mismatch"
            );
        }
        if let Some(expected) = self.server_md5 {
            ensure!(
                digest.eq_ignore_ascii_case(&expected),
                "CDN source checksum mismatch"
            );
        }
        Ok(DownloadReceipt {
            byte_length: self.plaintext_bytes as u64,
            sha256: hex::encode(self.plaintext_sha256.finish()?),
            requested_quality: self.descriptor.quality,
            substituted_filetype: self.substituted_filetype,
            picture_format: self.picture_format,
            md5: digest,
            advertised_size_matches: size_matches,
        })
    }
}
/// Only these fixed, nonsecret numeric controls can enter a stored diagnostic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LargeFileDownloadControl {
    Version,
    VideoFormat,
}
impl LargeFileDownloadControl {
    pub const fn field_name(self) -> &'static str {
        match self {
            Self::Version => "ver",
            Self::VideoFormat => "videoformat",
        }
    }
}
/// Strict rejection details. Unknown keys and response bytes are never retained.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LargeFileDownloadError {
    UnknownField,
    FixedControlMismatch {
        control: LargeFileDownloadControl,
        actual: i64,
    },
}
impl fmt::Display for LargeFileDownloadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::UnknownField => "Unsupported large-file download response field",
            Self::FixedControlMismatch { .. } => "Unsupported large-file download control",
        })
    }
}
impl std::error::Error for LargeFileDownloadError {}

/// How an optional reply value relates to the selected message tuple and to
/// the bytes actually delivered. Values are compared, never retained.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourceEvidence {
    pub matches_advertised: bool,
    pub matches_delivered: bool,
}

/// A complete video transfer at or below the ordinary transfer threshold
/// decrypted successfully but did not match the selected message tuple. The
/// download is still rejected. Only fixed numeric controls and comparison
/// results are kept, so a caller can store a diagnostic without reply bytes or
/// digests. Fields use wire key names; their meanings are not established.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoRepresentationMismatch {
    pub advertised_bytes: Option<u64>,
    pub delivered_bytes: u64,
    pub advertised_digest_matches: Option<bool>,
    pub substituted_filetype: Option<u32>,
    pub istrans: Option<i64>,
    pub videoformat: Option<i64>,
    pub rawfilesize: Option<SourceEvidence>,
    pub rawfilemd5: Option<SourceEvidence>,
}
impl fmt::Display for VideoRepresentationMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Advertised video representation mismatch")
    }
}
impl std::error::Error for VideoRepresentationMismatch {}

/// First value of each optional video reply field on the ordinary path. This is
/// diagnostic only: an absent or malformed value never rejects a reply.
#[derive(Default)]
struct VideoReplyMetadata {
    istrans: Option<i64>,
    videoformat: Option<i64>,
    rawfilesize: Option<Option<u64>>,
    rawfilemd5: Option<Option<String>>,
}
impl VideoReplyMetadata {
    fn observe(&mut self, reply: &CdnFields) {
        for (key, target) in [
            ("istrans", &mut self.istrans),
            ("videoformat", &mut self.videoformat),
        ] {
            if target.is_none() {
                *target = integer(reply, key).ok();
            }
        }
        if self.rawfilesize.is_none() && reply.contains_key("rawfilesize") {
            self.rawfilesize = Some(
                integer(reply, "rawfilesize")
                    .ok()
                    .and_then(|value| u64::try_from(value).ok()),
            );
        }
        if self.rawfilemd5.is_none() {
            if let Some(raw) = reply.get("rawfilemd5") {
                self.rawfilemd5 = Some(
                    (raw.len() == 32 && raw.iter().all(u8::is_ascii_hexdigit))
                        .then(|| String::from_utf8_lossy(raw).to_ascii_lowercase()),
                );
            }
        }
    }
    fn mismatch(
        &self,
        descriptor: &MediaDescriptor,
        delivered_bytes: usize,
        delivered_md5: &str,
        advertised_digest_matches: Option<bool>,
        substituted_filetype: Option<u32>,
    ) -> VideoRepresentationMismatch {
        let delivered_bytes = delivered_bytes as u64;
        VideoRepresentationMismatch {
            advertised_bytes: descriptor.expected_bytes,
            delivered_bytes,
            advertised_digest_matches,
            substituted_filetype,
            istrans: self.istrans,
            videoformat: self.videoformat,
            rawfilesize: self.rawfilesize.map(|value| SourceEvidence {
                matches_advertised: value.is_some() && value == descriptor.expected_bytes,
                matches_delivered: value == Some(delivered_bytes),
            }),
            rawfilemd5: self.rawfilemd5.as_ref().map(|value| SourceEvidence {
                matches_advertised: value
                    .as_ref()
                    .zip(descriptor.expected_md5.as_ref())
                    .is_some_and(|(value, expected)| value.eq_ignore_ascii_case(expected)),
                matches_delivered: value.as_deref() == Some(delivered_md5),
            }),
        }
    }
}

fn validate_large_video_reply_fields(reply: &CdnFields) -> Result<()> {
    const FIELDS: &[&str] = &[
        "ver",
        "seq",
        "retcode",
        "filedata",
        "rangestart",
        "rangeend",
        "totalsize",
        "retrysec",
        "isretry",
        "isoverload",
        "isgetcdn",
        "istrans",
        "backsrcnum",
        "rawfilesize",
        "rawfilemd5",
        "substituteftype",
        "rsppicformat",
        "videoformat",
        "x-ClientIp",
    ];
    ensure!(
        reply.keys().all(|key| FIELDS.contains(&key.as_str())),
        "Unsupported large-video download response field"
    );
    Ok(())
}

// Type 4 retains the normal download endpoint. Unlike file7, representation
// and routing metadata cannot be ignored for a byte-exact original video.
fn validate_large_video_download_reply(
    reply: &CdnFields,
    descriptor: &MediaDescriptor,
    server_md5: &mut Option<String>,
) -> Result<()> {
    validate_large_video_reply_fields(reply)?;
    ensure!(
        integer(reply, "ver")? == 0,
        "Unsupported large-video download version"
    );
    for key in [
        "retrysec",
        "isretry",
        "isoverload",
        "isgetcdn",
        "backsrcnum",
        "rsppicformat",
    ] {
        if reply.contains_key(key) {
            ensure!(
                integer(reply, key)? == 0,
                "Unsupported large-video download control"
            );
        }
    }
    // Linux 4.1.13.26's normal pipeline response map discards `istrans`.
    // Its success handler's format lookup is literal `KEY_VIDEOFORMAT`
    // (CRC fb520bf9), not the retained wire key `videoformat` (dbe097e1).
    // Neither affects the selected ECB/range writer. Admit only the values
    // observed with byte-identical original-video ciphertext; retain the
    // independent representation, source size and digest checks below.
    for (key, observed) in [("istrans", 999), ("videoformat", 1)] {
        if reply.contains_key(key) {
            let value = integer(reply, key)?;
            ensure!(
                value == 0 || value == observed,
                "Unsupported large-video download control"
            );
        }
    }
    if reply.contains_key("substituteftype") {
        ensure!(
            matches!(integer(reply, "substituteftype")?, 0 | 4),
            "Unsupported large-video download representation"
        );
    }
    if reply.contains_key("rawfilesize") {
        ensure!(
            u64::try_from(integer(reply, "rawfilesize")?)?
                == descriptor.expected_bytes.unwrap_or(0),
            "Large-video download source size mismatch"
        );
    }
    if let Some(raw) = reply.get("rawfilemd5") {
        ensure!(
            raw.len() == 32 && raw.iter().all(u8::is_ascii_hexdigit),
            "Invalid CDN source checksum"
        );
        let value = std::str::from_utf8(raw)?;
        ensure!(
            server_md5
                .as_ref()
                .is_none_or(|previous| previous.eq_ignore_ascii_case(value))
                && descriptor
                    .expected_md5
                    .as_ref()
                    .is_some_and(|expected| expected.eq_ignore_ascii_case(value)),
            "CDN source checksum changed"
        );
        *server_md5 = Some(value.to_string());
    }
    Ok(())
}

fn validate_large_download_reply(
    reply: &CdnFields,
    descriptor: &MediaDescriptor,
    server_md5: &mut Option<String>,
) -> Result<()> {
    const FIELDS: &[&str] = &[
        "ver",
        "seq",
        "retcode",
        "filedata",
        "rangestart",
        "rangeend",
        "totalsize",
        "retrysec",
        "isretry",
        "isoverload",
        "isgetcdn",
        "istrans",
        "backsrcnum",
        "rawfilesize",
        "rawfilemd5",
        "substituteftype",
        "rsppicformat",
        "videoformat",
        "x-ClientIp",
    ];
    if !reply.keys().all(|key| FIELDS.contains(&key.as_str())) {
        return Err(LargeFileDownloadError::UnknownField.into());
    }
    use LargeFileDownloadControl as Control;
    for (control, expected) in [(Control::Version, 0), (Control::VideoFormat, 0)] {
        let actual = integer(reply, control.field_name())?;
        if actual != expected {
            return Err(LargeFileDownloadError::FixedControlMismatch { control, actual }.into());
        }
    }
    // Linux 4.1.13.26's file7 pipeline (0x8d12d60 -> 0x8ce3000 ->
    // 0x8ca0ec0) does not consume these on a valid retcode-zero response.
    // The first four are optional template values; the remaining four never
    // enter its response template. They do not trigger retries or substitution.
    for key in [
        "retrysec",
        "isretry",
        "isoverload",
        "isgetcdn",
        "istrans",
        "backsrcnum",
        "substituteftype",
        "rsppicformat",
    ] {
        if let Some(raw) = reply.get(key) {
            // Keep the existing 16-byte integer parser bound, with unsigned
            // syntax. This is a native parsing policy, not a service limit.
            ensure!(
                raw.iter().all(u8::is_ascii_digit),
                "Invalid large-file metadata integer"
            );
            integer(reply, key)?;
        }
    }
    // File replies can omit this redundant source size. The transfer still
    // checks the encrypted length and the final decrypted length against the
    // message descriptor. Reject conflicting metadata when it is supplied.
    if reply.contains_key("rawfilesize") {
        ensure!(
            u64::try_from(integer(reply, "rawfilesize")?)?
                == descriptor.expected_bytes.unwrap_or(0),
            "Large-file download source size mismatch"
        );
    }
    let raw = reply
        .get("rawfilemd5")
        .ok_or_else(|| anyhow::anyhow!("Missing CDN source checksum"))?;
    ensure!(
        raw.len() == 32 && raw.iter().all(u8::is_ascii_hexdigit),
        "Invalid CDN source checksum"
    );
    let value = std::str::from_utf8(raw)?;
    ensure!(
        server_md5
            .as_ref()
            .is_none_or(|previous| previous.eq_ignore_ascii_case(value))
            && descriptor
                .expected_md5
                .as_ref()
                .is_none_or(|expected| expected.eq_ignore_ascii_case(value)),
        "CDN source checksum changed"
    );
    *server_md5 = Some(value.to_string());
    Ok(())
}
fn legacy_upload_path(
    kind: MediaQuality,
    plaintext: usize,
    ciphertext: usize,
) -> Result<&'static str> {
    ensure!(
        kind != MediaQuality::LargeFile
            && (kind != MediaQuality::File || plaintext <= MAX_NATIVE_UPLOAD_BYTES)
            && ciphertext < MAX_CDN_TRANSFER_BYTES,
        "File requires multiphase upload"
    );
    Ok("/uploadv3")
}
fn escaped_component(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}
/// Fields for one `/uploadv3` request carrying `chunk`, the ciphertext that
/// starts at `start`.
fn upload_fields(
    conf: &CdnConfig,
    p: UploadRef<'_>,
    sequence: u32,
    start: usize,
    chunk: &[u8],
) -> Result<CdnFields> {
    let total = p.encrypted_len();
    ensure!(
        sequence > 0 && !chunk.is_empty() && chunk.len() <= UPLOAD_CHUNK && start < total,
        "Invalid upload range"
    );
    let end = start + chunk.len() - 1;
    ensure!(end < total, "Invalid upload range");
    let mut f = shared(conf, sequence, p.kind().filetype());
    for (k, v) in [
        ("hasthumb", 0),
        ("compresstype", 0),
        ("nocheckaeskey", 1),
        ("enablehit", 0),
        ("existancecheck", 0),
        ("apptype", 0),
        ("totalsize", total as u64),
        ("rawtotalsize", p.plaintext_bytes() as u64),
        ("thumbtotalsize", 0),
        ("rawthumbsize", 0),
        ("encthumbcrc", 0),
        ("advideoflag", 0),
        ("rangestart", start as u64),
        ("rangeend", end as u64),
    ] {
        put(&mut f, k, v);
    }
    for (k, v) in [
        ("touser", encrypt_recipient(p.destination())?),
        ("filekey", p.file_key().to_string()),
        ("localname", escaped_component(p.file_name())),
        ("filedatamd5", hex::encode(md5(chunk))),
        ("filemd5", p.md5().to_string()),
        ("rawfilemd5", p.md5().to_string()),
        ("blockmd5", hex::encode(md5(chunk))),
    ] {
        f.insert(k.into(), v.into_bytes());
    }
    f.insert("rawthumbmd5".into(), vec![]);
    Ok(f)
}
fn validate_upload_reply(
    reply: &CdnFields,
    sequence: u32,
    start: usize,
    end: usize,
    file_id: &mut Option<String>,
) -> Result<()> {
    let code = integer(reply, "retcode")?;
    ServiceRejected::check_wide(Service::CdnUpload, code)?;
    for (key, expected) in [
        ("seq", sequence as u64),
        ("rangestart", start as u64),
        ("rangeend", end as u64),
    ] {
        if reply.contains_key(key) {
            ensure!(
                u64::try_from(integer(reply, key)?)? == expected,
                "CDN upload correlation mismatch"
            );
        }
    }
    if let Some(raw) = reply.get("fileid") {
        let value = std::str::from_utf8(raw)?;
        ensure!(
            !value.is_empty()
                && value.len() <= 4096
                && value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_@.+/=".contains(&b)),
            "Invalid uploaded file identifier"
        );
        ensure!(
            file_id.as_deref().is_none_or(|previous| previous == value),
            "CDN upload file identifier changed"
        );
        *file_id = Some(value.to_string());
    }
    Ok(())
}

#[derive(Clone, Serialize, Deserialize)]
pub struct PreparedVariant {
    pub encrypted: Vec<u8>,
    pub plaintext_bytes: u32,
    pub width: u32,
    pub height: u32,
    pub md5: String,
    pub sha256: String,
    pub checksum: u32,
    pub encrypted_checksum: u32,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct PreparedImageUpload {
    pub original: PreparedUpload,
    pub standard: PreparedVariant,
    pub thumbnail: PreparedVariant,
    pub width: u32,
    pub height: u32,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct PreparedVideoUpload {
    pub video: PreparedUpload,
    pub thumbnail: PreparedVariant,
}
/// Uploaded copies offered by an image message, with an optional original.
#[derive(Clone, Serialize, Deserialize)]
pub struct UploadedImage {
    /// Original copy to offer alongside the previews; `None` offers only standard and thumbnail.
    #[serde(default)]
    pub original: Option<UploadedMedia>,
    /// Compressed main image copy.
    pub standard: UploadedMedia,
    /// Small preview image copy.
    pub thumbnail: UploadedMedia,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct UploadedVideo {
    pub video: UploadedMedia,
    pub thumbnail: UploadedMedia,
    #[serde(default)]
    pub original: Option<UploadedMedia>,
}
/// Dimensions of an image original after decoding it once. An original is not
/// held to the 65,520-byte limit of the standard and thumbnail copies, and may
/// be an unchanged camera JPEG larger than their 4,096-pixel edge limit.
fn original_jpeg_dimensions(bytes: &[u8]) -> Result<(u32, u32)> {
    ensure!(
        !bytes.is_empty() && bytes.len() <= MAX_NATIVE_UPLOAD_BYTES,
        "JPEG original outside upload limit"
    );
    let inspection = inspect_image(bytes)?;
    ensure!(
        inspection.content_type == "image/jpeg",
        "Expected JPEG original"
    );
    Ok((inspection.width, inspection.height))
}
/// Dimensions from the JPEG frame header, without decoding its pixels.
fn jpeg_header_dimensions(bytes: &[u8]) -> Result<(u32, u32)> {
    Ok(
        image::ImageReader::with_format(std::io::Cursor::new(bytes), image::ImageFormat::Jpeg)
            .into_dimensions()?,
    )
}
fn jpeg_dimensions(bytes: &[u8]) -> Result<(u32, u32)> {
    use image::GenericImageView;
    ensure!(
        !bytes.is_empty() && bytes.len() <= 65520,
        "JPEG variant outside small-object profile"
    );
    ensure!(
        image::guess_format(bytes)? == image::ImageFormat::Jpeg,
        "Expected JPEG variant"
    );
    let mut reader =
        image::ImageReader::with_format(std::io::Cursor::new(bytes), image::ImageFormat::Jpeg);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode()?;
    let (w, h) = image.dimensions();
    ensure!(
        w > 0 && h > 0 && w <= 4096 && h <= 4096,
        "JPEG dimensions outside limit"
    );
    Ok((w, h))
}
pub fn adler32_zero(bytes: &[u8]) -> u32 {
    let mut a = 0u32;
    let mut b = 0u32;
    for &v in bytes {
        a = (a + v as u32) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}
impl PreparedVariant {
    fn new(raw: &[u8], key: &[u8]) -> Result<Self> {
        let (width, height) = jpeg_dimensions(raw)?;
        let encrypted = ecb_encrypt(raw, key)?;
        Ok(Self {
            checksum: adler32_zero(raw),
            encrypted_checksum: adler32_zero(&encrypted),
            encrypted,
            plaintext_bytes: raw.len() as u32,
            width,
            height,
            md5: hex::encode(md5(raw)),
            sha256: hex::encode(sha256(raw)),
        })
    }
    fn validate(&self, key: &[u8]) -> Result<()> {
        let raw = decrypt_cdn(&self.encrypted, key)?;
        let (w, h) = jpeg_dimensions(&raw)?;
        ensure!(
            raw.len() == self.plaintext_bytes as usize
                && w == self.width
                && h == self.height
                && hex::encode(md5(&raw)) == self.md5
                && hex::encode(sha256(&raw)) == self.sha256
                && adler32_zero(&raw) == self.checksum
                && adler32_zero(&self.encrypted) == self.encrypted_checksum,
            "Prepared JPEG variant mismatch"
        );
        Ok(())
    }
}
impl PreparedImageUpload {
    pub fn with_material(
        original: &[u8],
        standard: &[u8],
        thumbnail: &[u8],
        file_name: &str,
        destination: &str,
        key: &[u8],
        file_key: &str,
    ) -> Result<Self> {
        let (width, height) = original_jpeg_dimensions(original)?;
        let original = PreparedUpload::with_material(
            original,
            MediaQuality::Original,
            file_name,
            destination,
            key,
            file_key,
        )?;
        let standard = PreparedVariant::new(standard, key)?;
        let thumbnail = PreparedVariant::new(thumbnail, key)?;
        let p = Self {
            original,
            standard,
            thumbnail,
            width,
            height,
        };
        p.validate()?;
        Ok(p)
    }
    /// Supplied variants must be independent real JPEGs. This function decodes
    /// them fully but does not resize or invent an unsupplied representation.
    pub fn prepare(
        original: &[u8],
        standard: &[u8],
        thumbnail: &[u8],
        file_name: &str,
        destination: &str,
    ) -> Result<Self> {
        let (width, height) = original_jpeg_dimensions(original)?;
        let original =
            PreparedUpload::prepare(original, MediaQuality::Original, file_name, destination)?;
        let standard = PreparedVariant::new(standard, &original.aes_key)?;
        let thumbnail = PreparedVariant::new(thumbnail, &original.aes_key)?;
        let p = Self {
            original,
            standard,
            thumbnail,
            width,
            height,
        };
        p.validate()?;
        Ok(p)
    }
    fn validate(&self) -> Result<()> {
        self.original.validate()?;
        let raw = decrypt_cdn(&self.original.encrypted, &self.original.aes_key)?;
        ensure!(
            jpeg_header_dimensions(&raw)? == (self.width, self.height),
            "Prepared original dimensions differ"
        );
        self.standard.validate(&self.original.aes_key)?;
        self.thumbnail.validate(&self.original.aes_key)?;
        ensure!(
            self.original.plaintext_bytes <= MAX_NATIVE_UPLOAD_BYTES as u32
                // A preview of a rotated camera original is drawn upright, so its
                // edges may be the original's stored edges exchanged.
                && ((self.standard.width <= self.width && self.standard.height <= self.height)
                    || (self.standard.width <= self.height
                        && self.standard.height <= self.width))
                && self.thumbnail.width <= self.standard.width
                && self.thumbnail.height <= self.standard.height
                && self.thumbnail.width <= 320
                && self.thumbnail.height <= 320,
            "Invalid JPEG variant sizes"
        );
        Ok(())
    }
}
impl PreparedVideoUpload {
    pub fn with_material(
        video: &[u8],
        thumbnail: &[u8],
        file_name: &str,
        destination: &str,
        key: &[u8],
        file_key: &str,
    ) -> Result<Self> {
        ensure!(
            video.len() >= 12 && video.len() <= MAX_NATIVE_UPLOAD_BYTES && video[4..8] == *b"ftyp",
            "Expected bounded MP4 container"
        );
        let video = PreparedUpload::with_material(
            video,
            MediaQuality::Video,
            file_name,
            destination,
            key,
            file_key,
        )?;
        let thumbnail = PreparedVariant::new(thumbnail, key)?;
        ensure!(
            thumbnail.width <= 320 && thumbnail.height <= 320,
            "Video thumbnail outside limit"
        );
        Ok(Self { video, thumbnail })
    }
    pub fn prepare(
        video: &[u8],
        thumbnail: &[u8],
        file_name: &str,
        destination: &str,
    ) -> Result<Self> {
        ensure!(
            video.len() >= 12 && video.len() <= MAX_NATIVE_UPLOAD_BYTES && video[4..8] == *b"ftyp",
            "Expected bounded MP4 container"
        );
        let video = PreparedUpload::prepare(video, MediaQuality::Video, file_name, destination)?;
        let thumbnail = PreparedVariant::new(thumbnail, &video.aes_key)?;
        ensure!(
            thumbnail.width <= 320 && thumbnail.height <= 320,
            "Video thumbnail outside limit"
        );
        Ok(Self { video, thumbnail })
    }
}
fn add_thumbnail(fields: &mut CdnFields, v: &PreparedVariant) {
    for (k, n) in [
        ("hasthumb", 1),
        ("thumbfiletype", 3),
        ("thumbtotalsize", v.encrypted.len() as u64),
        ("rawthumbsize", v.plaintext_bytes as u64),
        ("thumbcrc", v.checksum as u64),
        ("encthumbcrc", v.encrypted_checksum as u64),
    ] {
        put(fields, k, n);
    }
    fields.insert("rawthumbmd5".into(), v.md5.as_bytes().to_vec());
    fields.insert("thumbdata".into(), v.encrypted.clone());
}
fn uploaded_primary(
    prepared: &PreparedUpload,
    file_id: &str,
    width: Option<u32>,
    height: Option<u32>,
) -> UploadedMedia {
    UploadedMedia {
        descriptor: MediaDescriptor {
            file_id: file_id.to_string(),
            aes_key: prepared.aes_key.clone(),
            quality: prepared.kind,
            expected_bytes: Some(prepared.plaintext_bytes as u64),
            expected_md5: Some(prepared.md5.clone()),
            strict_size: true,
            expires_at: None,
        },
        plaintext_bytes: prepared.plaintext_bytes,
        md5: prepared.md5.clone(),
        sha256: prepared.sha256.clone(),
        file_name: prepared.file_name.clone(),
        width,
        height,
    }
}
fn uploaded_variant(
    primary: &PreparedUpload,
    v: &PreparedVariant,
    file_id: &str,
    quality: MediaQuality,
) -> UploadedMedia {
    UploadedMedia {
        descriptor: MediaDescriptor {
            file_id: file_id.to_string(),
            aes_key: primary.aes_key.clone(),
            quality,
            expected_bytes: Some(v.plaintext_bytes as u64),
            expected_md5: Some(v.md5.clone()),
            strict_size: true,
            expires_at: None,
        },
        plaintext_bytes: v.plaintext_bytes,
        md5: v.md5.clone(),
        sha256: v.sha256.clone(),
        file_name: primary.file_name.clone(),
        width: Some(v.width),
        height: Some(v.height),
    }
}
impl CdnClient {
    /// Upload an image's prepared copies (standard, thumbnail, and optional original).
    #[deprecated(
        since = "3.2.0",
        note = "use `CdnClient::upload_image_async`; blocking APIs are removed in 4.0 (#701)"
    )]
    #[cfg(not(target_arch = "wasm32"))]
    pub fn upload_image(&self, p: &PreparedImageUpload) -> Result<UploadedImage> {
        self.upload_image_with_progress(p, |_, _| Ok(()))
    }
    /// Asynchronously upload an image's prepared copies (original, standard,
    /// and thumbnail) using a pluggable [`HttpTransport`] and [`Clock`].
    pub async fn upload_image_async(
        &self,
        p: &PreparedImageUpload,
        http: &dyn HttpTransport,
        clock: &dyn Clock,
    ) -> Result<UploadedImage> {
        self.upload_image_with_progress_async(p, http, clock, |_, _| Ok(()))
            .await
    }
    /// Upload an image's original, standard and thumbnail copies, reporting the encrypted bytes
    /// of the original sent so far and their total before each request.
    #[deprecated(
        since = "3.2.0",
        note = "use `CdnClient::upload_image_with_progress_async`; blocking APIs are removed in 4.0 (#701)"
    )]
    #[cfg(not(target_arch = "wasm32"))]
    pub fn upload_image_with_progress(
        &self,
        p: &PreparedImageUpload,
        progress: impl FnMut(u64, Option<u64>) -> Result<()>,
    ) -> Result<UploadedImage> {
        let mut session = self.session();
        self.upload_image_with_checked_transport(p, progress, |path, fields, fence| {
            session.post(path, fields, fence)
        })
    }
    /// Asynchronously upload an image's original, standard, and thumbnail
    /// copies while reporting cumulative encrypted original bytes sent.
    pub async fn upload_image_with_progress_async(
        &self,
        p: &PreparedImageUpload,
        http: &dyn HttpTransport,
        clock: &dyn Clock,
        mut progress: impl FnMut(u64, Option<u64>) -> Result<()>,
    ) -> Result<UploadedImage> {
        p.validate()?;
        let original = UploadRef::Memory(&p.original);
        let total = original.encrypted_len();
        let mut session = self.async_session(http, clock);
        let mut file_id = None;
        let mut chunks = original.chunks();
        let mut sequence = 0u32;
        while chunks.position() < total {
            let start = chunks.position();
            sequence += 1;
            progress(start as u64, Some(total as u64))?;
            let chunk = chunks.next_async(UPLOAD_CHUNK).await?;
            let end = start + chunk.len() - 1;
            let f = image_upload_chunk_fields(&self.config, p, original, sequence, start, &chunk)?;
            let reply = session
                .post("/uploadv3", &f, || {
                    progress(start as u64, Some(total as u64))
                })
                .await?;
            validate_upload_reply(&reply, sequence, start, end, &mut file_id)?;
            if end + 1 < total {
                progress((end + 1) as u64, Some(total as u64))?;
            }
        }
        let id =
            file_id.ok_or_else(|| anyhow::anyhow!("Image upload returned no file identifier"))?;
        Ok(UploadedImage {
            original: Some(uploaded_primary(
                &p.original,
                &id,
                Some(p.width),
                Some(p.height),
            )),
            standard: uploaded_variant(&p.original, &p.standard, &id, MediaQuality::Standard),
            thumbnail: uploaded_variant(&p.original, &p.thumbnail, &id, MediaQuality::Thumbnail),
        })
    }
    #[cfg(all(test, not(target_arch = "wasm32")))]
    fn upload_image_with_transport(
        &self,
        p: &PreparedImageUpload,
        progress: impl FnMut(u64, Option<u64>) -> Result<()>,
        mut post: impl FnMut(&str, &CdnFields) -> Result<CdnFields>,
    ) -> Result<UploadedImage> {
        self.upload_image_with_checked_transport(p, progress, |path, fields, _| post(path, fields))
    }
    /// Upload the original in 64 KiB ranges like a video. The first request
    /// also carries the standard and thumbnail copies and the image metadata,
    /// so an original that fits one range is still a single request.
    #[cfg(not(target_arch = "wasm32"))]
    fn upload_image_with_checked_transport(
        &self,
        p: &PreparedImageUpload,
        mut progress: impl FnMut(u64, Option<u64>) -> Result<()>,
        mut post: impl FnMut(&str, &CdnFields, &mut dyn FnMut() -> Result<()>) -> Result<CdnFields>,
    ) -> Result<UploadedImage> {
        p.validate()?;
        let original = UploadRef::Memory(&p.original);
        let total = original.encrypted_len();
        let mut file_id = None;
        let mut chunks = original.chunks();
        let mut sequence = 0u32;
        while chunks.position() < total {
            let start = chunks.position();
            sequence += 1;
            progress(start as u64, Some(total as u64))?;
            let chunk = chunks.next(UPLOAD_CHUNK)?;
            let end = start + chunk.len() - 1;
            let f = image_upload_chunk_fields(&self.config, p, original, sequence, start, &chunk)?;
            let reply = post("/uploadv3", &f, &mut || {
                progress(start as u64, Some(total as u64))
            })?;
            validate_upload_reply(&reply, sequence, start, end, &mut file_id)?;
            if end + 1 < total {
                progress((end + 1) as u64, Some(total as u64))?;
            }
        }
        let id =
            file_id.ok_or_else(|| anyhow::anyhow!("Image upload returned no file identifier"))?;
        Ok(UploadedImage {
            original: Some(uploaded_primary(
                &p.original,
                &id,
                Some(p.width),
                Some(p.height),
            )),
            standard: uploaded_variant(&p.original, &p.standard, &id, MediaQuality::Standard),
            thumbnail: uploaded_variant(&p.original, &p.thumbnail, &id, MediaQuality::Thumbnail),
        })
    }
    /// Upload a video's prepared playback, thumbnail, and optional original copies.
    #[deprecated(
        since = "3.2.0",
        note = "use `CdnClient::upload_video_async`; blocking APIs are removed in 4.0 (#701)"
    )]
    #[cfg(not(target_arch = "wasm32"))]
    pub fn upload_video(&self, p: &PreparedVideoUpload) -> Result<UploadedVideo> {
        self.upload_video_with_progress(p, |_, _| Ok(()))
    }
    /// Asynchronously upload a video's prepared playback and thumbnail copies
    /// using a pluggable [`HttpTransport`] and [`Clock`].
    pub async fn upload_video_async(
        &self,
        p: &PreparedVideoUpload,
        http: &dyn HttpTransport,
        clock: &dyn Clock,
    ) -> Result<UploadedVideo> {
        self.upload_video_with_progress_async(p, http, clock, |_, _| Ok(()))
            .await
    }
    /// Upload a video's prepared copies while reporting cumulative encrypted bytes sent.
    #[deprecated(
        since = "3.2.0",
        note = "use `CdnClient::upload_video_with_progress_async`; blocking APIs are removed in 4.0 (#701)"
    )]
    #[cfg(not(target_arch = "wasm32"))]
    pub fn upload_video_with_progress(
        &self,
        p: &PreparedVideoUpload,
        progress: impl FnMut(u64, Option<u64>) -> Result<()>,
    ) -> Result<UploadedVideo> {
        let mut session = self.session();
        self.upload_video_with_transport(p, progress, |path, fields, fence| {
            session.post(path, fields, fence)
        })
    }
    /// Asynchronously upload a video's prepared copies while reporting
    /// cumulative encrypted bytes sent.
    pub async fn upload_video_with_progress_async(
        &self,
        p: &PreparedVideoUpload,
        http: &dyn HttpTransport,
        clock: &dyn Clock,
        mut progress: impl FnMut(u64, Option<u64>) -> Result<()>,
    ) -> Result<UploadedVideo> {
        validate_normal_video_upload(p)?;
        let mut session = self.async_session(http, clock);
        let mut file_id = None;
        let video = UploadRef::Memory(&p.video);
        let total = video.encrypted_len();
        let mut chunks = video.chunks();
        let mut sequence = 0u32;
        while chunks.position() < total {
            let start = chunks.position();
            sequence += 1;
            progress(start as u64, Some(total as u64))?;
            let chunk = chunks.next_async(UPLOAD_CHUNK).await?;
            let end = start + chunk.len() - 1;
            let fields =
                video_upload_chunk_fields(&self.config, p, video, sequence, start, &chunk)?;
            let reply = session
                .post("/uploadv3", &fields, || {
                    progress(start as u64, Some(total as u64))
                })
                .await?;
            validate_upload_reply(&reply, sequence, start, end, &mut file_id)?;
            if end + 1 < total {
                progress((end + 1) as u64, Some(total as u64))?;
            }
        }
        let id =
            file_id.ok_or_else(|| anyhow::anyhow!("Video upload returned no file identifier"))?;
        Ok(UploadedVideo {
            video: uploaded_primary(&p.video, &id, None, None),
            thumbnail: uploaded_variant(&p.video, &p.thumbnail, &id, MediaQuality::Thumbnail),
            original: None,
        })
    }
    #[cfg(not(target_arch = "wasm32"))]
    fn upload_video_with_transport(
        &self,
        p: &PreparedVideoUpload,
        mut progress: impl FnMut(u64, Option<u64>) -> Result<()>,
        mut post: impl FnMut(&str, &CdnFields, &mut dyn FnMut() -> Result<()>) -> Result<CdnFields>,
    ) -> Result<UploadedVideo> {
        validate_normal_video_upload(p)?;
        let mut file_id = None;
        let video = UploadRef::Memory(&p.video);
        let total = video.encrypted_len();
        let mut chunks = video.chunks();
        let mut sequence = 0u32;
        while chunks.position() < total {
            let start = chunks.position();
            sequence += 1;
            progress(start as u64, Some(total as u64))?;
            let chunk = chunks.next(UPLOAD_CHUNK)?;
            let end = start + chunk.len() - 1;
            let fields =
                video_upload_chunk_fields(&self.config, p, video, sequence, start, &chunk)?;
            let reply = post("/uploadv3", &fields, &mut || {
                progress(start as u64, Some(total as u64))
            })?;
            validate_upload_reply(&reply, sequence, start, end, &mut file_id)?;
            if end + 1 < total {
                progress((end + 1) as u64, Some(total as u64))?;
            }
        }
        let id =
            file_id.ok_or_else(|| anyhow::anyhow!("Video upload returned no file identifier"))?;
        Ok(UploadedVideo {
            video: uploaded_primary(&p.video, &id, None, None),
            thumbnail: uploaded_variant(&p.video, &p.thumbnail, &id, MediaQuality::Thumbnail),
            original: None,
        })
    }
}

fn image_upload_chunk_fields(
    config: &CdnConfig,
    p: &PreparedImageUpload,
    original: UploadRef<'_>,
    sequence: u32,
    start: usize,
    chunk: &[u8],
) -> Result<CdnFields> {
    let mut f = upload_fields(config, original, sequence, start, chunk)?;
    f.insert("filedata".into(), chunk.to_vec());
    if start == 0 {
        add_thumbnail(&mut f, &p.thumbnail);
        for (k, v) in [
            ("imgheight", p.height as u64),
            ("imgwidth", p.width as u64),
            ("midimgrawsize", p.standard.plaintext_bytes as u64),
            ("midimgtotalsize", p.standard.encrypted.len() as u64),
            ("midimgchecksum", p.standard.encrypted_checksum as u64),
            ("file_format", 0),
            ("mid_format", 0),
        ] {
            put(&mut f, k, v);
        }
        f.insert("midimgmd5".into(), p.standard.md5.as_bytes().to_vec());
        f.insert("midimgdata".into(), p.standard.encrypted.clone());
    }
    Ok(f)
}

fn validate_normal_video_upload(p: &PreparedVideoUpload) -> Result<()> {
    p.video.validate()?;
    ensure!(
        p.video.kind == MediaQuality::Video
            && p.video.plaintext_bytes as usize <= MAX_NATIVE_UPLOAD_BYTES,
        "Invalid normal video upload profile"
    );
    p.thumbnail.validate(&p.video.aes_key)?;
    ensure!(
        p.thumbnail.width <= 320 && p.thumbnail.height <= 320,
        "Video thumbnail outside limit"
    );
    Ok(())
}

fn video_upload_chunk_fields(
    config: &CdnConfig,
    p: &PreparedVideoUpload,
    video: UploadRef<'_>,
    sequence: u32,
    start: usize,
    chunk: &[u8],
) -> Result<CdnFields> {
    let mut fields = upload_fields(config, video, sequence, start, chunk)?;
    fields.insert("filedata".into(), chunk.to_vec());
    if start == 0 {
        add_thumbnail(&mut fields, &p.thumbnail);
    }
    put(&mut fields, "smallvideoflag", 0);
    Ok(fields)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn client() -> CdnClient {
        CdnClient::new(
            CdnConfig {
                version: 1,
                uin: 12345,
                client_version: 456,
                client_os_type: "synthetic-client".into(),
                auth_key: b"synthetic-auth".to_vec(),
                server_ips: vec![Ipv4Addr::new(1, 1, 1, 1)],
                front_id: 0,
                location: None,
            },
            Duration::from_secs(25),
        )
        .unwrap()
    }
    fn download_fixture(size: usize, quality: MediaQuality) -> (MediaDescriptor, Vec<u8>, Vec<u8>) {
        let raw = vec![0x5a; size];
        let key = vec![0x31; 16];
        let ciphertext = ecb_encrypt(&raw, &key).unwrap();
        let descriptor = MediaDescriptor {
            file_id: "synthetic-object".into(),
            aes_key: key,
            quality,
            expected_bytes: Some(size as u64),
            expected_md5: Some(hex::encode(md5(&raw))),
            strict_size: true,
            expires_at: None,
        };
        (descriptor, raw, ciphertext)
    }
    fn download_reply(
        fields: &CdnFields,
        descriptor: &MediaDescriptor,
        ciphertext: &[u8],
    ) -> CdnFields {
        let mut reply = CdnFields::new();
        let start = integer(fields, "rangestart").unwrap() as usize;
        let end = (integer(fields, "rangeend").unwrap() as usize).min(ciphertext.len() - 1);
        assert_eq!(fields["fileid"], descriptor.file_id.as_bytes());
        assert_eq!(integer(fields, "weixinnum").unwrap(), 12345);
        assert!(!fields.contains_key("aeskey"));
        for (key, value) in [
            ("ver", 0),
            ("seq", integer(fields, "seq").unwrap()),
            ("retcode", 0),
            ("rangestart", start as i64),
            ("rangeend", end as i64),
            ("totalsize", ciphertext.len() as i64),
        ] {
            put(&mut reply, key, value);
        }
        reply.insert("filedata".into(), ciphertext[start..=end].to_vec());
        if descriptor.quality == MediaQuality::LargeFile {
            for (key, value) in [
                ("retrysec", 0),
                ("isretry", 0),
                ("isoverload", 0),
                ("isgetcdn", 0),
                ("istrans", 999),
                ("backsrcnum", 0),
                ("substituteftype", 7),
                ("rsppicformat", 0),
                ("videoformat", 0),
                ("rawfilesize", descriptor.expected_bytes.unwrap() as i64),
            ] {
                put(&mut reply, key, value);
            }
            reply.insert(
                "rawfilemd5".into(),
                descriptor
                    .expected_md5
                    .as_ref()
                    .unwrap()
                    .as_bytes()
                    .to_vec(),
            );
        }
        reply
    }
    #[test]
    fn large_video_keeps_normal_endpoint_type_and_exact_source_bytes() {
        let (descriptor, raw, ciphertext) =
            download_fixture(MAX_CDN_TRANSFER_BYTES + 17, MediaQuality::Video);
        let mut requests = 0;
        let downloaded = client()
            .download_with_transport(
                &descriptor,
                |_, _| Ok(()),
                |path, fields| {
                    requests += 1;
                    assert_eq!(path, "/download");
                    assert_eq!(integer(fields, "filetype")?, 4);
                    assert_eq!(integer(fields, "seq")?, requests);
                    assert_eq!(integer(fields, "rangestart")?, (requests - 1) * 512 * 1024);
                    let mut reply = download_reply(fields, &descriptor, &ciphertext);
                    put(&mut reply, "substituteftype", 4);
                    put(&mut reply, "videoformat", 1);
                    put(&mut reply, "istrans", 999);
                    Ok(reply)
                },
            )
            .unwrap();
        assert_eq!(requests, 51);
        assert_eq!(downloaded.bytes, raw);
        assert_eq!(downloaded.md5, descriptor.expected_md5.as_deref().unwrap());
        assert_eq!(downloaded.sha256, hex::encode(sha256(&raw)));
        assert_eq!(downloaded.substituted_filetype, Some(4));
    }

    #[test]
    fn large_video_rejects_unknown_controls_substitution_and_unbound_source() {
        let (mut descriptor, _, ciphertext) = download_fixture(16, MediaQuality::Video);
        descriptor.expected_bytes = Some(MAX_CDN_TRANSFER_BYTES as u64 + 1);
        let fields = BTreeMap::from([
            ("rangestart".into(), b"0".to_vec()),
            ("rangeend".into(), b"31".to_vec()),
            ("seq".into(), b"1".to_vec()),
            ("weixinnum".into(), b"12345".to_vec()),
            ("fileid".into(), descriptor.file_id.as_bytes().to_vec()),
        ]);
        let valid = download_reply(&fields, &descriptor, &ciphertext);
        for (key, value) in [
            ("unknown", "private"),
            ("ver", "1"),
            ("videoformat", "2"),
            ("istrans", "1"),
            ("KEY_VIDEOFORMAT", "1"),
            ("isretry", "1"),
            ("isgetcdn", "1"),
            ("rsppicformat", "3"),
            ("substituteftype", "7"),
            ("rawfilesize", "1"),
            ("rawfilemd5", "00000000000000000000000000000000"),
        ] {
            let mut reply = valid.clone();
            reply.insert(key.into(), value.as_bytes().to_vec());
            let error = validate_large_video_download_reply(&reply, &descriptor, &mut None)
                .unwrap_err()
                .to_string();
            assert!(!error.contains("private"));
        }
        for (size, checksum) in [
            (
                Some(MAX_VIDEO_DOWNLOAD_BYTES as u64 + 1),
                descriptor.expected_md5.clone(),
            ),
            (descriptor.expected_bytes, None),
        ] {
            descriptor.expected_bytes = size;
            descriptor.expected_md5 = checksum;
            let mut requests = 0;
            assert!(client()
                .download_with_transport(
                    &descriptor,
                    |_, _| Ok(()),
                    |_, _| {
                        requests += 1;
                        bail!("must not request")
                    }
                )
                .is_err());
            assert_eq!(requests, 0);
        }
    }

    #[test]
    fn cold_large_descriptor_downloads_with_padding_and_hashes() {
        let (descriptor, raw, ciphertext) =
            download_fixture(32 * 1024 * 1024, MediaQuality::LargeFile);
        assert_eq!(ciphertext.len(), 32 * 1024 * 1024 + 16);
        let stored = serde_json::to_vec(&descriptor).unwrap();
        let cold: MediaDescriptor = serde_json::from_slice(&stored).unwrap();
        let events = std::cell::RefCell::new(Vec::new());
        let mut requests = 0;
        let mut previous = 0;
        let downloaded = client()
            .download_with_transport(
                &cold,
                |done, total| {
                    events.borrow_mut().push("progress");
                    assert!(done >= previous);
                    previous = done;
                    if let Some(total) = total {
                        assert_eq!(total, ciphertext.len() as u64);
                    }
                    Ok(())
                },
                |path, fields| {
                    events.borrow_mut().push("request");
                    requests += 1;
                    assert_eq!(path, "/downloadbig");
                    assert_eq!(integer(fields, "filetype")?, 7);
                    assert_eq!(integer(fields, "seq")?, requests);
                    assert_eq!(integer(fields, "rangestart")?, (requests - 1) * 512 * 1024);
                    Ok(download_reply(fields, &cold, &ciphertext))
                },
            )
            .unwrap();
        assert_eq!(requests, 65);
        assert_eq!(previous, ciphertext.len() as u64);
        for chunk in events.borrow().chunks(3) {
            assert_eq!(chunk, ["progress", "request", "progress"]);
        }
        assert_eq!(downloaded.bytes, raw);
        assert_eq!(
            downloaded.md5,
            descriptor.expected_md5.as_ref().unwrap().as_str()
        );
        assert_eq!(downloaded.sha256, hex::encode(sha256(&raw)));
        assert_eq!(downloaded.requested_quality, MediaQuality::LargeFile);
        assert_eq!(downloaded.substituted_filetype, None);
        assert_eq!(downloaded.picture_format, None);
        assert_eq!(downloaded.advertised_size_matches, Some(true));
    }
    #[test]
    fn large_download_accepts_missing_size_but_checks_supplied_size() {
        let (descriptor, raw, ciphertext) =
            download_fixture(512 * 1024 + 17, MediaQuality::LargeFile);
        let downloaded = client()
            .download_with_transport(
                &descriptor,
                |_, _| Ok(()),
                |_, fields| {
                    let mut reply = download_reply(fields, &descriptor, &ciphertext);
                    reply.remove("rawfilesize");
                    Ok(reply)
                },
            )
            .unwrap();
        assert_eq!(downloaded.bytes, raw);
        for value in ["", "invalid", "-1", "1"] {
            let result = client().download_with_transport(
                &descriptor,
                |_, _| Ok(()),
                |_, fields| {
                    let mut reply = download_reply(fields, &descriptor, &ciphertext);
                    reply.insert("rawfilesize".into(), value.as_bytes().to_vec());
                    Ok(reply)
                },
            );
            assert!(result.is_err(), "Accepted invalid source size {value}");
        }
    }
    #[test]
    fn large_download_rejections_expose_only_typed_static_control_details() {
        use LargeFileDownloadControl as Control;
        let (descriptor, _, ciphertext) =
            download_fixture(512 * 1024 + 17, MediaQuality::LargeFile);
        for (control, actual) in [(Control::Version, 1), (Control::VideoFormat, 1)] {
            let mut calls = 0;
            let error = client()
                .download_with_transport(
                    &descriptor,
                    |_, _| Ok(()),
                    |_, fields| {
                        calls += 1;
                        let mut reply = download_reply(fields, &descriptor, &ciphertext);
                        put(&mut reply, control.field_name(), actual);
                        Ok(reply)
                    },
                )
                .err()
                .unwrap();
            assert_eq!(calls, 1);
            assert_eq!(
                error.downcast_ref::<LargeFileDownloadError>(),
                Some(&LargeFileDownloadError::FixedControlMismatch { control, actual })
            );
            assert_eq!(error.to_string(), "Unsupported large-file download control");
        }
        let secret = "private-response-token-and-file-id";
        let error = client()
            .download_with_transport(
                &descriptor,
                |_, _| Ok(()),
                |_, fields| {
                    let mut reply = download_reply(fields, &descriptor, &ciphertext);
                    reply.insert(secret.into(), secret.as_bytes().to_vec());
                    Ok(reply)
                },
            )
            .err()
            .unwrap();
        assert_eq!(
            error.downcast_ref::<LargeFileDownloadError>(),
            Some(&LargeFileDownloadError::UnknownField)
        );
        assert_eq!(
            error.to_string(),
            "Unsupported large-file download response field"
        );
        assert!(!format!("{error:?}").contains(secret));
    }
    #[test]
    fn large_download_rejects_correlation_format_unknown_fields_and_ranges() {
        let (descriptor, _, ciphertext) =
            download_fixture(512 * 1024 + 17, MediaQuality::LargeFile);
        for (key, value) in [
            ("seq", 2),
            ("ver", 1),
            ("retcode", -1),
            ("videoformat", 1),
            ("rangestart", 1),
            ("rangeend", 512 * 1024),
            ("totalsize", ciphertext.len() as i64 + 16),
            ("rawfilesize", 1),
            ("futureauth", 1),
        ] {
            let mut requests = 0;
            let outcome = client().download_with_transport(
                &descriptor,
                |_, _| Ok(()),
                |_, fields| {
                    requests += 1;
                    let mut reply = download_reply(fields, &descriptor, &ciphertext);
                    put(&mut reply, key, value);
                    Ok(reply)
                },
            );
            assert!(outcome.is_err(), "Accepted invalid {key}");
            assert_eq!(requests, 1);
        }
        for missing in ["seq", "ver", "videoformat", "rawfilemd5", "filedata"] {
            assert!(
                client()
                    .download_with_transport(
                        &descriptor,
                        |_, _| Ok(()),
                        |_, fields| {
                            let mut reply = download_reply(fields, &descriptor, &ciphertext);
                            reply.remove(missing);
                            Ok(reply)
                        }
                    )
                    .is_err(),
                "Accepted missing {missing}"
            );
        }
    }
    #[test]
    fn file7_success_metadata_is_optional_and_does_not_change_verified_bytes() {
        // These eight names come from the reference template/consumer join,
        // independently of the native validator's allowlist.
        let metadata = [
            "isretry",
            "retrysec",
            "isoverload",
            "isgetcdn",
            "istrans",
            "backsrcnum",
            "substituteftype",
            "rsppicformat",
        ];
        let (descriptor, raw, ciphertext) = download_fixture(1024 * 1024, MediaQuality::LargeFile);
        assert_eq!(ciphertext.len(), 1024 * 1024 + 16);
        // Each field may be absent or vary independently on the first, middle,
        // and final padding-only ranges, without creating another request.
        for selected in metadata.into_iter().map(Some).chain([None]) {
            for omit in [false, true] {
                let mut requests = 0;
                let result = client()
                    .download_with_transport(
                        &descriptor,
                        |_, _| Ok(()),
                        |path, fields| {
                            requests += 1;
                            assert_eq!(path, "/downloadbig");
                            assert_eq!(integer(fields, "seq")?, requests);
                            let mut reply = download_reply(fields, &descriptor, &ciphertext);
                            for key in metadata {
                                if selected.is_none_or(|selected| selected == key) {
                                    if omit {
                                        reply.remove(key);
                                    } else {
                                        put(
                                            &mut reply,
                                            key,
                                            match requests {
                                                1 => 1,
                                                2 => 999,
                                                3 => 9_999_999_999_999_999i64,
                                                _ => panic!("Unexpected retry or extra range"),
                                            },
                                        );
                                    }
                                }
                            }
                            Ok(reply)
                        },
                    )
                    .unwrap();
                assert_eq!(requests, 3);
                assert_eq!(result.bytes, raw);
                assert_eq!(result.md5, descriptor.expected_md5.as_deref().unwrap());
                assert_eq!(result.sha256, hex::encode(sha256(&raw)));
                assert_eq!(result.requested_quality, MediaQuality::LargeFile);
                assert_eq!(result.substituted_filetype, None);
                assert_eq!(result.picture_format, None);
            }
        }
    }
    #[test]
    fn file7_metadata_parser_bounds_and_errors_remain_strict() {
        let (descriptor, _, ciphertext) = download_fixture(512 * 1024, MediaQuality::LargeFile);
        for key in [
            "isretry",
            "retrysec",
            "isoverload",
            "isgetcdn",
            "istrans",
            "backsrcnum",
            "substituteftype",
            "rsppicformat",
        ] {
            for malformed in [
                b"".as_slice(),
                b"-1",
                b"-0",
                b"+1",
                b" 1",
                b"1x",
                b"99999999999999999",
                b"\xff",
            ] {
                let mut requests = 0;
                assert!(
                    client()
                        .download_with_transport(
                            &descriptor,
                            |_, _| Ok(()),
                            |_, fields| {
                                requests += 1;
                                let mut reply = download_reply(fields, &descriptor, &ciphertext);
                                reply.insert(key.into(), malformed.to_vec());
                                Ok(reply)
                            },
                        )
                        .is_err(),
                    "Accepted malformed {key}"
                );
                assert_eq!(requests, 1);
            }
        }
        let mut requests = 0;
        let error = client()
            .download_with_transport(
                &descriptor,
                |_, _| Ok(()),
                |_, fields| {
                    requests += 1;
                    let mut reply = download_reply(fields, &descriptor, &ciphertext);
                    for key in ["isretry", "retrysec", "isoverload", "isgetcdn"] {
                        put(&mut reply, key, 1);
                    }
                    put(&mut reply, "retcode", -1);
                    Ok(reply)
                },
            )
            .err()
            .unwrap();
        assert_eq!(error.to_string(), "CDN download returned -1");
        assert_eq!(requests, 1);
    }
    #[test]
    fn normal_download_keeps_representation_metadata_and_consistency_checks() {
        let (descriptor, raw, ciphertext) = download_fixture(65536, MediaQuality::File);
        let result = client()
            .download_with_transport(
                &descriptor,
                |_, _| Ok(()),
                |path, fields| {
                    assert_eq!(path, "/download");
                    let mut reply = download_reply(fields, &descriptor, &ciphertext);
                    put(&mut reply, "substituteftype", 5);
                    put(&mut reply, "rsppicformat", 3);
                    Ok(reply)
                },
            )
            .unwrap();
        assert_eq!(result.bytes, raw);
        assert_eq!(result.substituted_filetype, Some(5));
        assert_eq!(result.picture_format, Some(3));
        let mut requests = 0;
        assert!(client()
            .download_with_transport(
                &descriptor,
                |_, _| Ok(()),
                |_, fields| {
                    requests += 1;
                    let mut reply = download_reply(fields, &descriptor, &ciphertext);
                    put(&mut reply, "rsppicformat", requests);
                    Ok(reply)
                },
            )
            .is_err());
        assert_eq!(requests, 2);
    }
    #[test]
    fn storage_download_uses_the_storage_route_and_fields() {
        let (descriptor, raw, ciphertext) = download_fixture(100_000, MediaQuality::File);
        let mut paths = vec![];
        let mut bytes = vec![];
        let result = client()
            .download_on_route(
                &descriptor,
                DownloadRoute::Storage("2_pack.fixture"),
                |_, _| Ok(()),
                |path, fields, _| {
                    paths.push(path.to_string());
                    assert_eq!(integer(fields, "filetype")?, 5);
                    for (key, value) in [
                        ("apptype", 10),
                        ("isstorevideo", 0),
                        ("nocheckaeskey", 1),
                        ("enablehit", 1),
                        ("existancecheck", 0),
                    ] {
                        assert_eq!(integer(fields, key)?, value, "{key}");
                    }
                    assert_eq!(fields["filekey"], b"2_pack.fixture");
                    Ok(download_reply(fields, &descriptor, &ciphertext))
                },
                &mut bytes,
            )
            .unwrap();
        assert_eq!(bytes, raw);
        assert_eq!(result.byte_length, raw.len() as u64);
        assert_eq!(result.sha256, hex::encode(sha256(&raw)));
        assert_eq!(paths, ["/downloadstorage", "/downloadstorage"]);
        // Ordinary downloads keep their route and send no storage fields.
        client()
            .download_with_transport(
                &descriptor,
                |_, _| Ok(()),
                |path, fields| {
                    assert_eq!(path, "/download");
                    assert!(!fields.contains_key("filekey") && !fields.contains_key("apptype"));
                    Ok(download_reply(fields, &descriptor, &ciphertext))
                },
            )
            .unwrap();
        // Storage keys must be usable and only whole-file descriptors qualify.
        let unused = |_: &str,
                      _: &CdnFields,
                      _: &mut dyn FnMut() -> Result<()>|
         -> Result<CdnFields> { unreachable!() };
        assert!(client()
            .download_on_route(
                &descriptor,
                DownloadRoute::Storage(""),
                |_, _| Ok(()),
                unused,
                &mut vec![]
            )
            .is_err());
        let (video, _, _) = download_fixture(1000, MediaQuality::Video);
        assert!(client()
            .download_on_route(
                &video,
                DownloadRoute::Storage("2_pack.fixture"),
                |_, _| Ok(()),
                unused,
                &mut vec![]
            )
            .is_err());
    }
    #[test]
    fn download_refuses_truncated_overlong_and_changing_source_bytes() {
        let (descriptor, _, ciphertext) =
            download_fixture(512 * 1024 + 17, MediaQuality::LargeFile);
        for failure in [
            "empty",
            "overlong",
            "source-checksum",
            "changed-checksum",
            "changed-total",
            "short-nonfinal",
        ] {
            let mut requests = 0;
            let outcome = client().download_with_transport(
                &descriptor,
                |_, _| Ok(()),
                |_, fields| {
                    requests += 1;
                    let mut reply = download_reply(fields, &descriptor, &ciphertext);
                    match failure {
                        "empty" => {
                            reply.insert("filedata".into(), vec![]);
                        }
                        "overlong" => {
                            reply.get_mut("filedata").unwrap().push(1);
                            put(&mut reply, "rangeend", 512 * 1024);
                        }
                        "source-checksum" => {
                            reply.insert(
                                "rawfilemd5".into(),
                                b"0123456789abcdef0123456789abcdef".to_vec(),
                            );
                        }
                        "changed-checksum" if requests == 2 => {
                            reply.insert(
                                "rawfilemd5".into(),
                                b"0123456789abcdef0123456789abcdef".to_vec(),
                            );
                        }
                        "changed-total" if requests == 2 => {
                            put(&mut reply, "totalsize", ciphertext.len() + 16)
                        }
                        "short-nonfinal" => {
                            reply.insert("filedata".into(), vec![1]);
                            put(&mut reply, "rangeend", integer(fields, "rangestart")?);
                        }
                        _ => {}
                    }
                    Ok(reply)
                },
            );
            assert!(outcome.is_err(), "Accepted {failure}");
            assert!(requests <= 2);
        }
    }
    #[test]
    fn large_download_checks_padding_actual_size_and_digest_independently() {
        for omit_source_size in [false, true] {
            let reply_for_test =
                |fields: &CdnFields, descriptor: &MediaDescriptor, bytes: &[u8]| {
                    let mut reply = download_reply(fields, descriptor, bytes);
                    if omit_source_size {
                        reply.remove("rawfilesize");
                    }
                    reply
                };
            let (descriptor, _, ciphertext) =
                download_fixture(512 * 1024 + 17, MediaQuality::LargeFile);
            let mut invalid_padding = ciphertext.clone();
            let block =
                crate::crypto::aes_128_ecb_encrypt_no_pad(&descriptor.aes_key, &[0u8; 16]).unwrap();
            let last = invalid_padding.len() - 16;
            invalid_padding[last..].copy_from_slice(&block);
            assert!(client()
                .download_with_transport(
                    &descriptor,
                    |_, _| Ok(()),
                    |_, fields| Ok(reply_for_test(fields, &descriptor, &invalid_padding))
                )
                .is_err());
            let mut without_advertised_md5 = descriptor.clone();
            without_advertised_md5.expected_md5 = None;
            for change_later in [false, true] {
                let mut requests = 0;
                assert!(client()
                    .download_with_transport(
                        &without_advertised_md5,
                        |_, _| Ok(()),
                        |_, fields| {
                            requests += 1;
                            let mut reply = reply_for_test(fields, &descriptor, &ciphertext);
                            if !change_later || requests == 2 {
                                reply.insert(
                                    "rawfilemd5".into(),
                                    b"0123456789abcdef0123456789abcdef".to_vec(),
                                );
                            }
                            Ok(reply)
                        }
                    )
                    .is_err());
                assert_eq!(requests, 2);
            }
            let mut wrong_source = ciphertext.clone();
            wrong_source[0] ^= 1;
            assert!(client()
                .download_with_transport(
                    &descriptor,
                    |_, _| Ok(()),
                    |_, fields| Ok(reply_for_test(fields, &descriptor, &wrong_source))
                )
                .is_err());
            let mut wrong_size = descriptor.clone();
            wrong_size.expected_bytes = Some(descriptor.expected_bytes.unwrap() + 1);
            wrong_size.strict_size = false;
            assert!(client()
                .download_with_transport(
                    &wrong_size,
                    |_, _| Ok(()),
                    |_, fields| Ok(reply_for_test(fields, &wrong_size, &ciphertext))
                )
                .is_err());
        }
    }
    #[test]
    fn cancellation_and_transport_failure_never_start_another_download_request() {
        let (descriptor, _, ciphertext) =
            download_fixture(512 * 1024 + 17, MediaQuality::LargeFile);
        for stop in [1, 2, 3, 4] {
            let mut callbacks = 0;
            let mut requests = 0;
            let outcome = client().download_with_transport(
                &descriptor,
                |_, _| {
                    callbacks += 1;
                    ensure!(callbacks != stop, "cancelled");
                    Ok(())
                },
                |_, fields| {
                    requests += 1;
                    Ok(download_reply(fields, &descriptor, &ciphertext))
                },
            );
            assert!(outcome.is_err());
            assert_eq!(callbacks, stop);
            assert_eq!(requests, stop / 2);
        }
        let mut requests = 0;
        assert!(client()
            .download_with_transport(
                &descriptor,
                |_, _| Ok(()),
                |_, _| {
                    requests += 1;
                    bail!("transport failure")
                }
            )
            .is_err());
        assert_eq!(requests, 1);
    }
    #[test]
    fn normal_download_keeps_optional_sequence_and_original_limits() {
        for quality in [
            MediaQuality::Original,
            MediaQuality::Standard,
            MediaQuality::Thumbnail,
            MediaQuality::Video,
            MediaQuality::File,
        ] {
            let (descriptor, raw, ciphertext) = download_fixture(65536 + 17, quality);
            let mut requests = 0;
            let downloaded = client()
                .download_with_transport(
                    &descriptor,
                    |_, _| Ok(()),
                    |path, fields| {
                        requests += 1;
                        assert_eq!(path, "/download");
                        assert_eq!(
                            integer(fields, "rangeend")? - integer(fields, "rangestart")? + 1,
                            if requests == 1 { 65536 } else { 32 }
                        );
                        let mut reply = download_reply(fields, &descriptor, &ciphertext);
                        reply.remove("seq");
                        Ok(reply)
                    },
                )
                .unwrap();
            assert_eq!(downloaded.bytes, raw);
            assert_eq!(requests, 2);
            assert!(client()
                .download_with_transport(
                    &descriptor,
                    |_, _| Ok(()),
                    |_, fields| {
                        let mut reply = download_reply(fields, &descriptor, &ciphertext);
                        put(&mut reply, "seq", 99);
                        Ok(reply)
                    }
                )
                .is_err());
            assert!(client()
                .download_with_transport(
                    &descriptor,
                    |_, _| Ok(()),
                    |_, fields| {
                        let mut reply = download_reply(fields, &descriptor, &ciphertext);
                        put(&mut reply, "totalsize", MAX_CDN_TRANSFER_BYTES + 32);
                        Ok(reply)
                    }
                )
                .is_err());
        }
        assert!(unpack_cdn(&vec![0; MAX_CDN_BODY + 1]).is_err());
    }
    #[test]
    fn large_descriptor_limits_fail_before_transport() {
        let (descriptor, _, _) = download_fixture(16, MediaQuality::LargeFile);
        for expected in [
            None,
            Some(0),
            Some(MAX_LARGE_FILE_BYTES as u64 + 1),
            Some(u64::MAX),
        ] {
            let mut descriptor = descriptor.clone();
            descriptor.expected_bytes = expected;
            let mut requests = 0;
            assert!(client()
                .download_with_transport(
                    &descriptor,
                    |_, _| Ok(()),
                    |_, _| {
                        requests += 1;
                        bail!("must not request")
                    }
                )
                .is_err());
            assert_eq!(requests, 0);
        }
    }

    #[test]
    fn legacy_completion_receipt_survives_cancellation_after_final_ack() {
        let prepared = PreparedUpload::prepare(
            b"synthetic source",
            MediaQuality::File,
            "source.bin",
            "filehelper",
        )
        .unwrap();
        let cancelled = std::cell::Cell::new(false);
        let calls = std::cell::Cell::new(0);
        let upload = client()
            .upload_with_transport(
                UploadRef::Memory(&prepared),
                |_, _| {
                    ensure!(!cancelled.get(), "cancelled");
                    Ok(())
                },
                |path, fields, _| {
                    assert_eq!(path, "/uploadv3");
                    calls.set(calls.get() + 1);
                    let mut reply = CdnFields::new();
                    put(&mut reply, "retcode", 0);
                    for key in ["seq", "rangestart", "rangeend"] {
                        reply.insert(key.into(), fields[key].clone());
                    }
                    reply.insert("fileid".into(), b"synthetic-completed-object".to_vec());
                    cancelled.set(true);
                    Ok(reply)
                },
            )
            .unwrap();
        assert!(cancelled.get());
        assert_eq!(calls.get(), 1);
        assert_eq!(upload.descriptor.file_id, "synthetic-completed-object");
    }

    #[test]
    fn paired_video_preserves_final_receipt_and_does_not_admit_large_normal() {
        let mut thumbnail = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut thumbnail)
            .encode_image(&image::DynamicImage::new_rgb8(16, 12))
            .unwrap();
        let p = PreparedVideoUpload::with_material(
            b"\0\0\0\x0cftypisom",
            &thumbnail,
            "normal.mp4",
            "filehelper",
            &[0x31; 16],
            "00112233445566778899aabbccddeeff",
        )
        .unwrap();
        let cancelled = std::cell::Cell::new(false);
        let uploaded = client()
            .upload_video_with_transport(
                &p,
                |_, _| {
                    ensure!(!cancelled.get(), "cancelled");
                    Ok(())
                },
                |path, fields, _| {
                    assert_eq!(path, "/uploadv3");
                    assert!(fields.contains_key("thumbdata"));
                    assert_eq!(integer(fields, "filetype")?, 4);
                    let mut reply = CdnFields::new();
                    put(&mut reply, "retcode", 0);
                    for key in ["seq", "rangestart", "rangeend"] {
                        reply.insert(key.into(), fields[key].clone());
                    }
                    reply.insert("fileid".into(), b"paired-object".to_vec());
                    cancelled.set(true);
                    Ok(reply)
                },
            )
            .unwrap();
        assert!(uploaded.original.is_none());
        assert_eq!(uploaded.video.descriptor.file_id, "paired-object");
        assert_eq!(uploaded.thumbnail.descriptor.file_id, "paired-object");
        let mut altered = p;
        altered.video.plaintext_bytes = MAX_NATIVE_UPLOAD_BYTES as u32 + 1;
        assert!(client()
            .upload_video_with_transport(
                &altered,
                |_, _| Ok(()),
                |_, _, _| { panic!("Large normal video reached legacy transport") }
            )
            .is_err());
    }
    #[test]
    fn boundary_matrix_keeps_ciphertext_and_media_kind_limits_separate() {
        let boundary = MAX_CDN_TRANSFER_BYTES;
        for (size, padded, legacy) in [
            (boundary - 17, boundary - 16, Some("/uploadv3")),
            (boundary - 16, boundary, None),
            (boundary - 1, boundary, None),
            (boundary, boundary + 16, None),
            (boundary + 1, boundary + 16, None),
            (MAX_LARGE_FILE_BYTES, MAX_LARGE_FILE_BYTES + 16, None),
            (MAX_LARGE_FILE_BYTES + 1, MAX_LARGE_FILE_BYTES + 16, None),
        ] {
            assert_eq!((size / 16 + 1) * 16, padded);
            let kind = if size > boundary {
                MediaQuality::LargeFile
            } else {
                MediaQuality::File
            };
            assert_eq!(legacy_upload_path(kind, size, padded).ok(), legacy);
            assert_eq!(
                size <= upload_plaintext_limit(kind),
                size <= MAX_LARGE_FILE_BYTES
            );
            assert_eq!(
                size <= upload_plaintext_limit(MediaQuality::Original),
                size <= MAX_NATIVE_UPLOAD_BYTES
            );
            assert_eq!(
                size <= upload_plaintext_limit(MediaQuality::Video),
                size <= wechat_media::MAX_VIDEO_SOURCE_BYTES
            );
        }
        assert_eq!(MAX_LARGE_FILE_BYTES, 536_870_912);
        assert_eq!(MAX_NATIVE_UPLOAD_BYTES, 26_214_383);
        assert_eq!(MAX_CDN_TRANSFER_BYTES, 26_214_400);
    }
    #[test]
    fn multiphase_paths_bind_account_sequence_type_and_phase() {
        for filetype in [4, 5, 7] {
            for phase in ["apply", "uploadblock", "fin", "complete"] {
                assert!(large_file_path(
                    &format!("/cdn/12345/3/{filetype}/{phase}"),
                    12345,
                    3
                ));
            }
        }
        for path in [
            "/cdn/999/3/7/apply",
            "/cdn/12345/2/7/apply",
            "/cdn/12345/03/7/apply",
            "/cdn/12345/0/7/apply",
            "/cdn/12345/3/3/apply",
            "/cdn/12345/3/7/unknown",
            "/cdn/12345/3/7/apply?x=1",
            "/cdn/12345/3/7/apply/extra",
            "//cdn/12345/3/7/apply",
            "/cdn/12345/3/7/../apply",
        ] {
            assert!(!large_file_path(path, 12345, 3), "Accepted {path}");
        }
        assert!(!large_file_path("/cdn/12345/0/7/apply", 12345, 0));
    }
    #[test]
    fn cdn_codec_rejects_duplicate_and_truncated() {
        let fields = BTreeMap::from([
            ("retcode".to_string(), b"0".to_vec()),
            ("filedata".into(), vec![0, 1, 2, 255]),
        ]);
        let packed = pack_cdn(&fields).unwrap();
        assert_eq!(unpack_cdn(&packed).unwrap(), fields);
        let one = pack_cdn(&BTreeMap::from([("x".into(), vec![1])])).unwrap();
        for n in 1..one.len() {
            assert!(unpack_cdn(&one[..n]).is_err());
        }
        let duplicate = [one.clone(), one].concat();
        assert!(unpack_cdn(&duplicate).is_err());
    }
    #[test]
    fn prepared_upload_roundtrip() {
        let p = PreparedUpload::prepare(
            b"synthetic attachment",
            MediaQuality::File,
            "test.txt",
            "filehelper",
        )
        .unwrap();
        p.validate().unwrap();
        assert_eq!(
            decrypt_cdn(&p.encrypted, &p.aes_key).unwrap(),
            b"synthetic attachment"
        );
        let mut corrupt = p.clone();
        corrupt.encrypted[0] ^= 1;
        assert!(corrupt.validate().is_err());
    }
    #[test]
    fn nonpublic_addresses_rejected() {
        for ip in [
            "0.1.2.3",
            "10.0.0.1",
            "100.64.0.1",
            "127.0.0.1",
            "169.254.1.1",
            "172.16.0.1",
            "192.168.0.1",
            "198.18.0.1",
            "192.0.2.1",
            "198.51.100.1",
            "203.0.113.1",
            "224.1.2.3",
        ] {
            assert!(!public_ipv4(ip.parse().unwrap()));
        }
        assert!(public_ipv4("8.8.8.8".parse().unwrap()));
    }
    #[test]
    fn upload_reply_correlates_ranges() {
        let mut f = CdnFields::from([
            ("retcode".into(), b"0".to_vec()),
            ("seq".into(), b"2".to_vec()),
        ]);
        assert!(validate_upload_reply(&f, 1, 0, 15, &mut None).is_err());
        put(&mut f, "seq", 1);
        put(&mut f, "rangestart", 0);
        put(&mut f, "rangeend", 15);
        f.insert("fileid".into(), b"synthetic-file-id".to_vec());
        let mut id = None;
        validate_upload_reply(&f, 1, 0, 15, &mut id).unwrap();
        assert_eq!(id, Some("synthetic-file-id".into()));
    }
    #[test]
    fn prepared_jpeg_variants_are_real_and_independent() {
        fn jpeg(w: u32, h: u32) -> Vec<u8> {
            let rgb = image::RgbImage::from_pixel(w, h, image::Rgb([12, 40, 80]));
            let mut out = vec![];
            image::codecs::jpeg::JpegEncoder::new(&mut out)
                .encode_image(&rgb)
                .unwrap();
            out
        }
        let p = PreparedImageUpload::prepare(
            &jpeg(64, 48),
            &jpeg(32, 24),
            &jpeg(16, 12),
            "image.jpg",
            "filehelper",
        )
        .unwrap();
        p.validate().unwrap();
        assert_eq!((p.width, p.height), (64, 48));
        assert_eq!((p.thumbnail.width, p.thumbnail.height), (16, 12));
        assert!(PreparedImageUpload::prepare(
            &jpeg(8, 8),
            &jpeg(16, 16),
            &jpeg(4, 4),
            "image.jpg",
            "filehelper"
        )
        .is_err());
        assert!(PreparedImageUpload::prepare(
            b"not image",
            &jpeg(4, 4),
            &jpeg(2, 2),
            "image.jpg",
            "filehelper"
        )
        .is_err());
    }
    #[test]
    fn image_original_uploads_in_ranges_with_previews_in_the_first_request() {
        fn jpeg(w: u32, h: u32, noisy: bool) -> Vec<u8> {
            let mut seed = 7u32;
            let rgb = image::RgbImage::from_fn(w, h, |_, _| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                let [r, g, b, _] = if noisy { seed } else { 0x0050_280c }.to_le_bytes();
                image::Rgb([r, g, b])
            });
            let mut out = vec![];
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 95)
                .encode_image(&rgb)
                .unwrap();
            out
        }
        // Wider than the 4,096-pixel preview limit and several ranges long.
        let original = jpeg(4200, 64, true);
        assert!(original.len() > 3 * UPLOAD_CHUNK);
        let p = PreparedImageUpload::prepare(
            &original,
            &jpeg(640, 10, false),
            &jpeg(160, 3, false),
            "wide.jpg",
            "filehelper",
        )
        .unwrap();
        assert_eq!((p.width, p.height), (4200, 64));
        let total = p.original.encrypted.len();
        let requests = std::cell::RefCell::new(vec![]);
        let reported = std::cell::RefCell::new(vec![]);
        let uploaded = client()
            .upload_image_with_transport(
                &p,
                |sent, all| {
                    assert_eq!(all, Some(total as u64));
                    reported.borrow_mut().push(sent);
                    Ok(())
                },
                |path, fields| {
                    assert_eq!(path, "/uploadv3");
                    assert_eq!(integer(fields, "filetype")?, 1);
                    assert_eq!(integer(fields, "totalsize")?, total as i64);
                    // Every request must fit the bounded CDN envelope.
                    pack_cdn(fields)?;
                    let start = integer(fields, "rangestart")? as usize;
                    let end = integer(fields, "rangeend")? as usize;
                    assert_eq!(fields["filedata"], p.original.encrypted[start..=end]);
                    let first = start == 0;
                    for key in ["thumbdata", "midimgdata", "midimgmd5", "imgwidth"] {
                        assert_eq!(fields.contains_key(key), first, "{key}");
                    }
                    assert_eq!(integer(fields, "hasthumb")?, i64::from(first));
                    requests.borrow_mut().push((start, end));
                    let mut reply = CdnFields::new();
                    put(&mut reply, "retcode", 0);
                    for key in ["seq", "rangestart", "rangeend"] {
                        reply.insert(key.into(), fields[key].clone());
                    }
                    reply.insert("fileid".into(), b"image-object".to_vec());
                    Ok(reply)
                },
            )
            .unwrap();
        let requests = requests.into_inner();
        assert_eq!(requests.len(), total.div_ceil(UPLOAD_CHUNK));
        assert_eq!(requests[0], (0, UPLOAD_CHUNK - 1));
        assert!(requests.windows(2).all(|pair| pair[0].1 + 1 == pair[1].0));
        assert_eq!(requests.last().unwrap().1, total - 1);
        assert_eq!(reported.borrow()[0], 0);
        assert!(reported.borrow().iter().all(|sent| *sent < total as u64));
        let uploaded_original = uploaded.original.as_ref().unwrap();
        assert_eq!(uploaded_original.plaintext_bytes as usize, original.len());
        assert_eq!(uploaded_original.width, Some(4200));
        for copy in [uploaded_original, &uploaded.standard, &uploaded.thumbnail] {
            assert_eq!(copy.descriptor.file_id, "image-object");
        }
        // A standard copy keeps its own limits.
        assert!(PreparedImageUpload::prepare(
            &original,
            &jpeg(4200, 64, false),
            &jpeg(160, 3, false),
            "wide.jpg",
            "filehelper"
        )
        .is_err());
    }
    fn video_mismatch(
        descriptor: &MediaDescriptor,
        ciphertext: &[u8],
        extra: &[(&str, &[u8])],
    ) -> VideoRepresentationMismatch {
        let error = client()
            .download_with_transport(
                descriptor,
                |_, _| Ok(()),
                |_, fields| {
                    let mut reply = download_reply(fields, descriptor, ciphertext);
                    for (key, value) in extra {
                        reply.insert((*key).into(), value.to_vec());
                    }
                    Ok(reply)
                },
            )
            .err()
            .expect("mismatched video must be rejected");
        let text = format!("{error:#} {error:?}");
        assert!(!text.contains(descriptor.expected_md5.as_deref().unwrap()));
        *error
            .downcast_ref::<VideoRepresentationMismatch>()
            .expect("typed video mismatch")
    }
    #[test]
    fn normal_video_of_another_length_is_rejected_with_comparison_facts_only() {
        // Synthetic values: the advertised tuple describes one object while the
        // CDN returns a complete, correctly encrypted object of another length.
        let (descriptor, _, _) = download_fixture(9_390, MediaQuality::Video);
        let delivered = vec![0x6b; 15_272];
        let delivered_md5 = hex::encode(md5(&delivered));
        let ciphertext = ecb_encrypt(&delivered, &descriptor.aes_key).unwrap();
        let bare = video_mismatch(&descriptor, &ciphertext, &[]);
        assert_eq!(
            bare,
            VideoRepresentationMismatch {
                advertised_bytes: Some(9_390),
                delivered_bytes: 15_272,
                advertised_digest_matches: Some(false),
                substituted_filetype: None,
                istrans: None,
                videoformat: None,
                rawfilesize: None,
                rawfilemd5: None,
            }
        );
        let delivered_size = delivered.len().to_string();
        let described = video_mismatch(
            &descriptor,
            &ciphertext,
            &[
                ("substituteftype", b"4"),
                ("istrans", b"7"),
                ("videoformat", b"3"),
                ("rawfilesize", delivered_size.as_bytes()),
                ("rawfilemd5", delivered_md5.to_uppercase().as_bytes()),
            ],
        );
        assert_eq!(described.substituted_filetype, Some(4));
        assert_eq!(
            (described.istrans, described.videoformat),
            (Some(7), Some(3))
        );
        let delivered_only = Some(SourceEvidence {
            matches_advertised: false,
            matches_delivered: true,
        });
        assert_eq!(described.rawfilesize, delivered_only);
        assert_eq!(described.rawfilemd5, delivered_only);
        let advertised_size = descriptor.expected_bytes.unwrap().to_string();
        let advertised_md5 = descriptor.expected_md5.clone().unwrap();
        let source = video_mismatch(
            &descriptor,
            &ciphertext,
            &[
                ("rawfilesize", advertised_size.as_bytes()),
                ("rawfilemd5", advertised_md5.as_bytes()),
            ],
        );
        let advertised_only = Some(SourceEvidence {
            matches_advertised: true,
            matches_delivered: false,
        });
        assert_eq!(source.rawfilesize, advertised_only);
        assert_eq!(source.rawfilemd5, advertised_only);
        let malformed = video_mismatch(
            &descriptor,
            &ciphertext,
            &[("rawfilesize", b"-1"), ("rawfilemd5", b"not-a-digest")],
        );
        let neither = Some(SourceEvidence {
            matches_advertised: false,
            matches_delivered: false,
        });
        assert_eq!(
            (malformed.rawfilesize, malformed.rawfilemd5),
            (neither, neither)
        );
        // A representation that only some chunks label is still refused.
        assert!(client()
            .download_with_transport(
                &descriptor,
                |_, _| Ok(()),
                |_, fields| {
                    let mut reply = download_reply(fields, &descriptor, &ciphertext);
                    put(&mut reply, "substituteftype", integer(fields, "seq")?);
                    Ok(reply)
                },
            )
            .is_err());
    }
    #[test]
    fn normal_video_digest_mismatch_and_valid_metadata_keep_existing_outcomes() {
        let (mut descriptor, raw, ciphertext) = download_fixture(9_390, MediaQuality::Video);
        // Optional metadata is diagnostic only; malformed values never reject
        // a transfer that matches its advertised tuple.
        for (key, value) in [
            ("rawfilesize", "-1"),
            ("rawfilemd5", "not-a-digest"),
            ("istrans", "x"),
            ("videoformat", "12345678901234567"),
        ] {
            let downloaded = client()
                .download_with_transport(
                    &descriptor,
                    |_, _| Ok(()),
                    |_, fields| {
                        let mut reply = download_reply(fields, &descriptor, &ciphertext);
                        reply.insert(key.into(), value.as_bytes().to_vec());
                        Ok(reply)
                    },
                )
                .unwrap();
            assert_eq!(downloaded.bytes, raw);
            assert_eq!(downloaded.advertised_size_matches, Some(true));
        }
        descriptor.expected_md5 = Some("0".repeat(32));
        let same_size = video_mismatch(&descriptor, &ciphertext, &[]);
        assert_eq!(same_size.delivered_bytes, 9_390);
        assert_eq!(same_size.advertised_digest_matches, Some(false));
        // Other kinds keep their plain messages.
        let (mut image, _, image_ciphertext) = download_fixture(9_390, MediaQuality::Original);
        image.expected_bytes = Some(9_391);
        let error = client()
            .download_with_transport(
                &image,
                |_, _| Ok(()),
                |_, fields| Ok(download_reply(fields, &image, &image_ciphertext)),
            )
            .err()
            .expect("download must fail");
        assert!(error
            .downcast_ref::<VideoRepresentationMismatch>()
            .is_none());
        assert_eq!(error.to_string(), "Advertised media size mismatch");
    }
    #[test]
    fn transcoded_original_image_without_raw_metadata_succeeds_when_not_strict() {
        let key = [0x42u8; 16];
        let mut raw = vec![0xff, 0xd8, 0xff, 0xe0];
        raw.extend((0..12_341usize).map(|i| (i % 251) as u8));
        let ciphertext = ecb_encrypt(&raw, &key).unwrap();
        let advertised_heic_len = 4_800u64;
        let advertised_heic_md5 = "11111111111111111111111111111111".to_string();
        assert_ne!(hex::encode(md5(&raw)), advertised_heic_md5);
        let mut descriptor = MediaDescriptor {
            file_id: "305f020100044b3049020100020400000001".into(),
            aes_key: key.to_vec(),
            quality: MediaQuality::Original,
            expected_bytes: Some(advertised_heic_len),
            expected_md5: Some(advertised_heic_md5),
            strict_size: false,
            expires_at: None,
        };

        let make_reply = |fields: &CdnFields,
                          desc: &MediaDescriptor,
                          ct: &[u8],
                          rsp_fmt: Option<i64>,
                          sub_ftype: Option<i64>|
         -> Result<CdnFields> {
            let mut reply = download_reply(fields, desc, ct);
            for (k, v) in [
                ("ver", 0i64),
                ("istrans", 999),
                ("videoformat", 0),
                ("backsrcnum", 0),
            ] {
                put(&mut reply, k, v);
            }
            if let Some(v) = rsp_fmt {
                put(&mut reply, "rsppicformat", v);
            }
            if let Some(v) = sub_ftype {
                put(&mut reply, "substituteftype", v);
            }
            reply.remove("rawfilesize");
            reply.remove("rawfilemd5");
            Ok(reply)
        };

        let downloaded = client()
            .download_with_transport(
                &descriptor,
                |_, _| Ok(()),
                |_, fields| {
                    assert_eq!(integer(fields, "filetype")?, 1);
                    assert_eq!(integer(fields, "downpicformat")?, 1);
                    make_reply(fields, &descriptor, &ciphertext, Some(1), Some(1))
                },
            )
            .unwrap();
        assert_eq!(downloaded.bytes, raw);
        assert_eq!(downloaded.advertised_size_matches, Some(false));
        assert_eq!(downloaded.picture_format, Some(1));
        assert_eq!(downloaded.substituted_filetype, Some(1));

        // Omitted or downgraded substituteftype / rsppicformat still enforces size and checksum.
        for (rsp_fmt, sub_ftype) in [
            (Some(1), None),
            (Some(1), Some(2)),
            (None, Some(1)),
            (Some(2), Some(1)),
        ] {
            let err = client()
                .download_with_transport(
                    &descriptor,
                    |_, _| Ok(()),
                    |_, fields| make_reply(fields, &descriptor, &ciphertext, rsp_fmt, sub_ftype),
                )
                .err()
                .expect("unconfirmed transcoded reply must fail size check");
            assert_eq!(err.to_string(), "Advertised media size mismatch");

            let mut same_size = descriptor.clone();
            same_size.expected_bytes = Some(raw.len() as u64);
            let md5_err = client()
                .download_with_transport(
                    &same_size,
                    |_, _| Ok(()),
                    |_, fields| make_reply(fields, &same_size, &ciphertext, rsp_fmt, sub_ftype),
                )
                .err()
                .expect("unconfirmed same-size reply must fail checksum");
            assert_eq!(md5_err.to_string(), "Advertised media checksum mismatch");
        }

        // Non-JPEG payloads (e.g. PNG) still enforce size and expected_md5 even with rsppicformat=1.
        let mut png_raw = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        png_raw.extend((0..4_000usize).map(|i| (i % 251) as u8));
        let png_ct = ecb_encrypt(&png_raw, &key).unwrap();
        let png_err = client()
            .download_with_transport(
                &descriptor,
                |_, _| Ok(()),
                |_, fields| make_reply(fields, &descriptor, &png_ct, Some(1), Some(1)),
            )
            .err()
            .expect("non-JPEG original with mismatched size must fail");
        assert_eq!(png_err.to_string(), "Advertised media size mismatch");
        let mut png_same_size = descriptor.clone();
        png_same_size.expected_bytes = Some(png_raw.len() as u64);
        let png_md5_err = client()
            .download_with_transport(
                &png_same_size,
                |_, _| Ok(()),
                |_, fields| make_reply(fields, &png_same_size, &png_ct, Some(1), Some(1)),
            )
            .err()
            .expect("non-JPEG original with mismatched MD5 must fail");
        assert_eq!(
            png_md5_err.to_string(),
            "Advertised media checksum mismatch"
        );

        // Strict descriptors still reject size divergence even for a transcoded JPEG reply.
        descriptor.strict_size = true;
        let size_err = client()
            .download_with_transport(
                &descriptor,
                |_, _| Ok(()),
                |_, fields| make_reply(fields, &descriptor, &ciphertext, Some(1), Some(1)),
            )
            .err()
            .expect("strict original download must fail");
        assert_eq!(size_err.to_string(), "Advertised media size mismatch");
    }
    #[test]
    fn video_limits_admit_sizes_above_the_former_50_mib_bound() {
        assert_eq!(MAX_VIDEO_DOWNLOAD_BYTES, 536_870_912);
        assert_eq!(wechat_media::MAX_VIDEO_SOURCE_BYTES, 536_870_912);
        assert_eq!(
            upload_plaintext_limit(MediaQuality::Video),
            wechat_media::MAX_VIDEO_SOURCE_BYTES
        );
        // A small advertised video keeps its own bound on an unchecked reply.
        assert_eq!(MAX_SMALL_VIDEO_REPLY_BYTES, 52_428_800);
        let (mut descriptor, _, _) = download_fixture(16, MediaQuality::Video);
        for size in [MAX_SMALL_VIDEO_REPLY_BYTES + 1, MAX_VIDEO_DOWNLOAD_BYTES] {
            descriptor.expected_bytes = Some(size as u64);
            let mut requests = 0;
            let error = client()
                .download_with_transport(
                    &descriptor,
                    |_, _| Ok(()),
                    |path, fields| {
                        requests += 1;
                        assert_eq!(path, "/download");
                        assert_eq!(integer(fields, "filetype")?, 4);
                        assert_eq!(integer(fields, "rangeend")?, 512 * 1024 - 1);
                        bail!("synthetic transport stop")
                    },
                )
                .err()
                .expect("download must stop");
            assert_eq!(error.to_string(), "synthetic transport stop");
            assert_eq!(requests, 1);
        }
    }

    #[test]
    fn observed_video_controls_do_not_bypass_large_response_validation() {
        let (mut descriptor, _, encrypted) =
            download_fixture(MAX_CDN_TRANSFER_BYTES + 17, MediaQuality::Video);
        descriptor.strict_size = false;
        let mut admitted = Vec::new();
        for (key, value) in [("unknown", "1"), ("rawfilesize", "1")] {
            let result = client().download_with_transport(
                &descriptor,
                |_, _| Ok(()),
                |_, fields| {
                    let mut reply = download_reply(fields, &descriptor, &encrypted);
                    put(&mut reply, "istrans", 999);
                    put(&mut reply, "videoformat", 1);
                    put(&mut reply, "substituteftype", 4);
                    reply.insert(
                        "rawfilemd5".into(),
                        descriptor
                            .expected_md5
                            .as_ref()
                            .unwrap()
                            .as_bytes()
                            .to_vec(),
                    );
                    reply.insert(key.into(), value.as_bytes().to_vec());
                    Ok(reply)
                },
            );
            if result.is_ok() {
                admitted.push(key);
            }
        }
        assert!(
            admitted.is_empty(),
            "Accepted invalid large-video fields: {admitted:?}"
        );
    }

    fn selected_video_reply(
        fields: &CdnFields,
        descriptor: &MediaDescriptor,
        encrypted: &[u8],
        raw: &[u8],
        control: i64,
    ) -> CdnFields {
        let mut reply = download_reply(fields, descriptor, encrypted);
        put(&mut reply, "istrans", control);
        put(&mut reply, "videoformat", 1);
        put(
            &mut reply,
            "backsrcnum",
            integer(fields, "seq").unwrap() % 3,
        );
        put(&mut reply, "substituteftype", 9);
        put(&mut reply, "rawfilesize", raw.len() as i64);
        reply.insert("rawfilemd5".into(), hex::encode(md5(raw)).into_bytes());
        reply
    }

    #[test]
    fn selected_large_normal_video_checks_every_range_and_returned_identity() {
        let (mut descriptor, raw, encrypted) =
            download_fixture(MAX_CDN_TRANSFER_BYTES + 17, MediaQuality::Video);
        descriptor.expected_bytes = Some(raw.len() as u64 + 32);
        descriptor.expected_md5 = Some("0".repeat(32));
        descriptor.strict_size = false;
        for control in [13, 999] {
            let mut calls = 0;
            let received = client()
                .download_with_transport(
                    &descriptor,
                    |_, _| Ok(()),
                    |path, fields| {
                        calls += 1;
                        assert_eq!(path, "/download");
                        assert_eq!(integer(fields, "filetype")?, 4);
                        assert_eq!(integer(fields, "seq")?, calls);
                        assert_eq!(integer(fields, "rangestart")?, (calls - 1) * 512 * 1024);
                        Ok(selected_video_reply(
                            fields,
                            &descriptor,
                            &encrypted,
                            &raw,
                            control,
                        ))
                    },
                )
                .unwrap();
            assert_eq!(calls, 51);
            assert_eq!(received.bytes, raw);
            assert_eq!(received.md5, hex::encode(md5(&raw)));
            assert_eq!(received.sha256, hex::encode(sha256(&raw)));
            assert_eq!(received.advertised_size_matches, Some(false));
            assert_eq!(received.substituted_filetype, Some(9));
        }
        descriptor.strict_size = true;
        for control in [13, 999] {
            assert!(
                client()
                    .download_with_transport(
                        &descriptor,
                        |_, _| Ok(()),
                        |_, fields| Ok(selected_video_reply(
                            fields,
                            &descriptor,
                            &encrypted,
                            &raw,
                            control
                        )),
                    )
                    .is_err(),
                "strict source accepted response-selected bytes"
            );
        }
    }

    #[test]
    fn selected_video_rejects_mid_transfer_metadata_or_range_changes_without_retry() {
        let (mut descriptor, raw, encrypted) =
            download_fixture(MAX_CDN_TRANSFER_BYTES + 17, MediaQuality::Video);
        descriptor.strict_size = false;
        for fault in [
            "digest",
            "size",
            "range",
            "control",
            "missing_digest",
            "selection",
            "service",
        ] {
            let mut calls = 0;
            let result = client().download_with_transport(
                &descriptor,
                |_, _| Ok(()),
                |_, fields| {
                    calls += 1;
                    let mut reply =
                        selected_video_reply(fields, &descriptor, &encrypted, &raw, 999);
                    if calls == 2 {
                        match fault {
                            "digest" => {
                                reply.insert("rawfilemd5".into(), "0".repeat(32).into_bytes());
                            }
                            "size" => put(&mut reply, "rawfilesize", raw.len() as i64 + 1),
                            "range" => put(&mut reply, "rangestart", 0),
                            "control" => put(&mut reply, "backsrcnum", 3),
                            "missing_digest" => {
                                reply.remove("rawfilemd5");
                            }
                            "selection" => put(&mut reply, "istrans", 0),
                            "service" => {
                                reply.clear();
                                put(&mut reply, "retcode", -1);
                            }
                            _ => unreachable!(),
                        }
                    }
                    Ok(reply)
                },
            );
            assert!(result.is_err(), "accepted changed {fault}");
            if fault == "service" {
                assert!(result
                    .err()
                    .unwrap()
                    .downcast_ref::<ServiceRejected>()
                    .is_some());
            }
            assert_eq!(calls, 2, "retried changed {fault}");
        }
    }

    #[test]
    fn server_selected_video_representation_is_accepted_with_validated_response_digest() {
        for (istrans, filetype) in [(13, 4), (13, 9), (999, 4), (999, 9)] {
            let (mut d, raw, encrypted) = download_fixture(103, MediaQuality::Video);
            // The advertised representation differs from the delivered bytes.
            d.expected_bytes = Some(90);
            d.expected_md5 = Some("0".repeat(32));
            d.strict_size = false;
            let received = client()
                .download_with_transport(
                    &d,
                    |_, _| Ok(()),
                    |_, fields| {
                        let mut r = download_reply(fields, &d, &encrypted);
                        put(&mut r, "istrans", istrans);
                        put(&mut r, "videoformat", 1);
                        put(&mut r, "ver", 0);
                        put(&mut r, "backsrcnum", 2);
                        put(&mut r, "substituteftype", filetype);
                        r.insert("rawfilemd5".into(), hex::encode(md5(&raw)).into_bytes());
                        Ok(r)
                    },
                )
                .unwrap();
            assert_eq!(received.bytes, raw);
            assert_eq!(received.md5, hex::encode(md5(&raw)));
            assert_eq!(received.advertised_size_matches, Some(false));
        }
    }

    #[test]
    fn nonselected_video_without_advertised_digest_still_requires_advertised_size() {
        let (mut d, _raw, encrypted) = download_fixture(103, MediaQuality::Video);
        d.expected_bytes = Some(90);
        d.expected_md5 = None;
        d.strict_size = false;
        assert!(client()
            .download_with_transport(
                &d,
                |_, _| Ok(()),
                |_, fields| Ok(download_reply(fields, &d, &encrypted)),
            )
            .is_err());
    }

    #[test]
    fn server_selected_video_matching_advertised_size_still_requires_response_digest() {
        for response_md5 in [None, Some("not-a-digest".to_string()), Some("0".repeat(32))] {
            let (mut d, raw, encrypted) = download_fixture(103, MediaQuality::Video);
            d.expected_bytes = Some(raw.len() as u64);
            d.expected_md5 = None;
            d.strict_size = false;
            assert!(client()
                .download_with_transport(
                    &d,
                    |_, _| Ok(()),
                    |_, fields| {
                        let mut r = download_reply(fields, &d, &encrypted);
                        put(&mut r, "istrans", 13);
                        put(&mut r, "videoformat", 1);
                        put(&mut r, "ver", 0);
                        put(&mut r, "substituteftype", 9);
                        if let Some(md5) = &response_md5 {
                            r.insert("rawfilemd5".into(), md5.as_bytes().to_vec());
                        }
                        Ok(r)
                    },
                )
                .is_err());
        }
    }

    #[test]
    fn server_selected_video_without_matching_response_digest_is_rejected() {
        for advertised_md5 in [None, Some("0".repeat(32))] {
            for response_md5 in [None, Some("not-a-digest".to_string()), Some("0".repeat(32))] {
                let (mut d, _raw, encrypted) = download_fixture(103, MediaQuality::Video);
                d.expected_bytes = Some(90);
                d.strict_size = false;
                d.expected_md5 = advertised_md5.clone();
                assert!(client()
                    .download_with_transport(
                        &d,
                        |_, _| Ok(()),
                        |_, fields| {
                            let mut r = download_reply(fields, &d, &encrypted);
                            put(&mut r, "istrans", 13);
                            put(&mut r, "videoformat", 1);
                            put(&mut r, "ver", 0);
                            put(&mut r, "substituteftype", 9);
                            if let Some(md5) = &response_md5 {
                                r.insert("rawfilemd5".into(), md5.as_bytes().to_vec());
                            }
                            Ok(r)
                        },
                    )
                    .is_err());
            }
        }
    }

    #[test]
    fn voice_cdn_download_uses_filetype_15_and_enforces_16_mib_limit() {
        let (media_desc, raw, encrypted) = download_fixture(120, MediaQuality::File);
        let voice_desc = VoiceCdnDescriptor {
            file_id: media_desc.file_id.clone(),
            aes_key: media_desc.aes_key.clone(),
            // Deliberately differ from actual length to confirm non-strict tolerance.
            expected_bytes: Some((raw.len() + 32) as u64),
        };
        let mut saw_filetype = None;
        let mut saw_path = None;
        let received = client()
            .download_voice_with_transport(
                &voice_desc,
                |_, _| Ok(()),
                |path, fields| {
                    saw_path = Some(path.to_string());
                    saw_filetype = Some(integer(fields, "filetype")?);
                    Ok(download_reply(fields, &media_desc, &encrypted))
                },
            )
            .unwrap();
        assert_eq!(saw_path.as_deref(), Some("/download"));
        assert_eq!(saw_filetype, Some(15));
        assert_eq!(received, raw);

        let oversized = VoiceCdnDescriptor {
            file_id: media_desc.file_id.clone(),
            aes_key: media_desc.aes_key.clone(),
            expected_bytes: Some(MAX_VOICE_CDN_BYTES as u64 + 1),
        };
        assert!(client()
            .download_voice_with_transport(
                &oversized,
                |_, _| Ok(()),
                |_, fields| Ok(download_reply(fields, &media_desc, &encrypted)),
            )
            .is_err());
    }

    pub(super) const ZERO_BACKOFFS: [Duration; 4] = [Duration::ZERO; 4];
    pub(super) const FAST_RETRY_POLICY: RetryPolicy = RetryPolicy {
        backoffs: &ZERO_BACKOFFS,
        sleep_slice: Duration::from_millis(5),
    };

    pub(super) enum MockCdnAction {
        Ok {
            reply: CdnFields,
            close: bool,
        },
        Status(u16),
        DropBeforeResponse,
        TruncateMidBody,
        /// HTTP 200 with this exact body, keeping the connection open.
        Raw(Vec<u8>),
    }

    pub(super) struct MockCdnServer {
        pub(super) addr: SocketAddr,
        connections: std::sync::Arc<AtomicUsize>,
        requests: std::sync::Arc<AtomicUsize>,
        saw_connection_close: std::sync::Arc<std::sync::atomic::AtomicBool>,
        stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
        handle: Option<std::thread::JoinHandle<()>>,
    }

    impl MockCdnServer {
        pub(super) fn start<F>(handler: F) -> Self
        where
            F: Fn(usize, &str, &CdnFields) -> MockCdnAction + Send + Sync + 'static,
        {
            use std::io::{BufRead, BufReader, Write};
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            listener.set_nonblocking(true).unwrap();
            let connections = std::sync::Arc::new(AtomicUsize::new(0));
            let requests = std::sync::Arc::new(AtomicUsize::new(0));
            let saw_connection_close =
                std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let handler = std::sync::Arc::new(handler);

            let c_conn = connections.clone();
            let c_req = requests.clone();
            let c_close = saw_connection_close.clone();
            let c_stop = stop.clone();

            let handle = std::thread::spawn(move || {
                while !c_stop.load(Ordering::Relaxed) {
                    let stream = match listener.accept() {
                        Ok((stream, _)) => stream,
                        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(2));
                            continue;
                        }
                        Err(_) => break,
                    };
                    // macOS and Windows inherit non-blocking mode from the listening socket.
                    stream.set_nonblocking(false).unwrap();
                    c_conn.fetch_add(1, Ordering::SeqCst);
                    let req_counter = c_req.clone();
                    let close_flag = c_close.clone();
                    let stop_flag = c_stop.clone();
                    let handler = handler.clone();
                    std::thread::spawn(move || {
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                        let mut writer = stream.try_clone().unwrap();
                        let mut reader = BufReader::new(stream);
                        while !stop_flag.load(Ordering::Relaxed) {
                            let mut request_line = String::new();
                            match reader.read_line(&mut request_line) {
                                Ok(0) | Err(_) => break,
                                Ok(_) => {}
                            }
                            let path = request_line
                                .split_whitespace()
                                .nth(1)
                                .unwrap_or("")
                                .to_string();
                            let mut content_length = 0usize;
                            loop {
                                let mut line = String::new();
                                match reader.read_line(&mut line) {
                                    Ok(0) | Err(_) => return,
                                    Ok(_) => {}
                                }
                                let trimmed = line.trim();
                                if trimmed.is_empty() {
                                    break;
                                }
                                if let Some((k, v)) = trimmed.split_once(':') {
                                    if k.eq_ignore_ascii_case("content-length") {
                                        content_length = v.trim().parse().unwrap_or(0);
                                    } else if k.eq_ignore_ascii_case("connection")
                                        && v.trim().eq_ignore_ascii_case("close")
                                    {
                                        close_flag.store(true, Ordering::SeqCst);
                                    }
                                }
                            }
                            let mut body = vec![0u8; content_length];
                            if reader.read_exact(&mut body).is_err() {
                                break;
                            }
                            let fields = unpack_cdn(&body).unwrap();
                            let req_num = req_counter.fetch_add(1, Ordering::SeqCst) + 1;
                            match handler(req_num, &path, &fields) {
                                MockCdnAction::Ok { reply, close } => {
                                    let payload = pack_cdn(&reply).unwrap();
                                    let conn = if close { "close" } else { "keep-alive" };
                                    let header = format!(
                                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: {conn}\r\n\r\n",
                                        payload.len()
                                    );
                                    if writer.write_all(header.as_bytes()).is_err()
                                        || writer.write_all(&payload).is_err()
                                        || writer.flush().is_err()
                                    {
                                        break;
                                    }
                                    if close {
                                        break;
                                    }
                                }
                                MockCdnAction::Status(code) => {
                                    let header = format!(
                                        "HTTP/1.1 {code} Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                                    );
                                    let _ = writer.write_all(header.as_bytes());
                                    let _ = writer.flush();
                                    break;
                                }
                                MockCdnAction::DropBeforeResponse => {
                                    let _ = writer.shutdown(std::net::Shutdown::Both);
                                    break;
                                }
                                MockCdnAction::Raw(payload) => {
                                    let header = format!(
                                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n",
                                        payload.len()
                                    );
                                    if writer.write_all(header.as_bytes()).is_err()
                                        || writer.write_all(&payload).is_err()
                                        || writer.flush().is_err()
                                    {
                                        break;
                                    }
                                }
                                MockCdnAction::TruncateMidBody => {
                                    let header =
                                        "HTTP/1.1 200 OK\r\nContent-Length: 500\r\nConnection: close\r\n\r\npartial";
                                    let _ = writer.write_all(header.as_bytes());
                                    let _ = writer.flush();
                                    let _ = writer.shutdown(std::net::Shutdown::Both);
                                    break;
                                }
                            }
                        }
                    });
                }
            });

            Self {
                addr,
                connections,
                requests,
                saw_connection_close,
                stop,
                handle: Some(handle),
            }
        }

        pub(super) fn connections(&self) -> usize {
            self.connections.load(Ordering::SeqCst)
        }

        pub(super) fn requests(&self) -> usize {
            self.requests.load(Ordering::SeqCst)
        }
    }

    impl Drop for MockCdnServer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    fn upload_ok_reply(fields: &CdnFields, file_id: &str) -> CdnFields {
        let mut reply = CdnFields::new();
        put(&mut reply, "retcode", 0);
        for key in ["seq", "rangestart", "rangeend"] {
            reply.insert(key.into(), fields[key].clone());
        }
        reply.insert("fileid".into(), file_id.as_bytes().to_vec());
        reply
    }

    fn record_chunk(store: &std::sync::Mutex<Vec<u8>>, total: usize, fields: &CdnFields) {
        let start = integer(fields, "rangestart").unwrap() as usize;
        let end = integer(fields, "rangeend").unwrap() as usize;
        let data = &fields["filedata"];
        assert_eq!(end - start + 1, data.len());
        let mut buf = store.lock().unwrap();
        if buf.len() < total {
            buf.resize(total, 0);
        }
        buf[start..=end].copy_from_slice(data);
    }

    fn multi_chunk_file_fixture(chunks: usize) -> (PreparedUpload, Vec<u8>) {
        let size = chunks * UPLOAD_CHUNK + 123;
        let raw: Vec<u8> = (0..size).map(|i| ((i * 31 + 7) & 0xff) as u8).collect();
        let prepared = PreparedUpload::with_material(
            &raw,
            MediaQuality::File,
            "resilient.bin",
            "filehelper",
            &[0x42; 16],
            "00112233445566778899aabbccddeeff",
        )
        .unwrap();
        (prepared, raw)
    }

    #[test]
    fn cdn_upload_reuses_single_keepalive_connection_across_chunks() {
        let (prepared, raw) = multi_chunk_file_fixture(4);
        let total = prepared.encrypted.len();
        let received = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let store = received.clone();
        let server = MockCdnServer::start(move |_req, path, fields| {
            assert_eq!(path, "/uploadv3");
            record_chunk(&store, total, fields);
            MockCdnAction::Ok {
                reply: upload_ok_reply(fields, "keepalive-file-id"),
                close: false,
            }
        });
        let cdn = client();
        let mut session = CdnSession::new(&cdn, vec![server.addr], FAST_RETRY_POLICY);
        let uploaded = cdn
            .upload_with_transport(
                UploadRef::Memory(&prepared),
                |_, _| Ok(()),
                |path, fields, fence| session.post(path, fields, fence),
            )
            .unwrap();
        assert_eq!(uploaded.descriptor.file_id, "keepalive-file-id");
        assert_eq!(server.requests(), total.div_ceil(UPLOAD_CHUNK));
        assert_eq!(
            server.connections(),
            1,
            "expected one keep-alive TCP connection"
        );
        assert!(!server.saw_connection_close.load(Ordering::SeqCst));
        let decrypted = decrypt_cdn(&received.lock().unwrap(), &prepared.aes_key).unwrap();
        assert_eq!(decrypted, raw);
    }

    #[test]
    fn cdn_upload_handles_server_connection_close_cleanly() {
        let (prepared, raw) = multi_chunk_file_fixture(3);
        let total = prepared.encrypted.len();
        let received = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let store = received.clone();
        let server = MockCdnServer::start(move |_req, _path, fields| {
            record_chunk(&store, total, fields);
            MockCdnAction::Ok {
                reply: upload_ok_reply(fields, "close-header-file-id"),
                close: true,
            }
        });
        let cdn = client();
        let mut session = CdnSession::new(&cdn, vec![server.addr], FAST_RETRY_POLICY);
        let uploaded = cdn
            .upload_with_transport(
                UploadRef::Memory(&prepared),
                |_, _| Ok(()),
                |path, fields, fence| session.post(path, fields, fence),
            )
            .unwrap();
        assert_eq!(uploaded.descriptor.file_id, "close-header-file-id");
        assert_eq!(server.requests(), total.div_ceil(UPLOAD_CHUNK));
        let decrypted = decrypt_cdn(&received.lock().unwrap(), &prepared.aes_key).unwrap();
        assert_eq!(decrypted, raw);
    }

    #[test]
    fn cdn_upload_retries_tcp_drop_mid_body_eof_and_transient_http_errors() {
        let (prepared, raw) = multi_chunk_file_fixture(4);
        let total = prepared.encrypted.len();
        let received = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let store = received.clone();
        let seq_attempts =
            std::sync::Arc::new(std::sync::Mutex::new(std::collections::BTreeMap::<
                i64,
                usize,
            >::new()));
        let attempts_map = seq_attempts.clone();
        let server = MockCdnServer::start(move |_req, _path, fields| {
            let seq = integer(fields, "seq").unwrap();
            let attempt = {
                let mut map = attempts_map.lock().unwrap();
                let entry = map.entry(seq).or_insert(0);
                *entry += 1;
                *entry
            };
            match (seq, attempt) {
                (2, 1) => MockCdnAction::DropBeforeResponse,
                (3, 1) => MockCdnAction::TruncateMidBody,
                (4, 1) => MockCdnAction::Status(503),
                (4, 2) => MockCdnAction::Status(429),
                (5, 1) => MockCdnAction::Status(408),
                _ => {
                    record_chunk(&store, total, fields);
                    MockCdnAction::Ok {
                        reply: upload_ok_reply(fields, "retried-file-id"),
                        close: false,
                    }
                }
            }
        });
        let cdn = client();
        let mut session = CdnSession::new(&cdn, vec![server.addr], FAST_RETRY_POLICY);
        let uploaded = cdn
            .upload_with_transport(
                UploadRef::Memory(&prepared),
                |_, _| Ok(()),
                |path, fields, fence| session.post(path, fields, fence),
            )
            .unwrap();
        assert_eq!(uploaded.descriptor.file_id, "retried-file-id");
        assert_eq!(server.requests(), total.div_ceil(UPLOAD_CHUNK) + 5);
        assert!(
            server.connections() >= 5,
            "expected fresh connections after failures"
        );
        let decrypted = decrypt_cdn(&received.lock().unwrap(), &prepared.aes_key).unwrap();
        assert_eq!(decrypted, raw);
    }

    #[test]
    fn cdn_fails_over_across_ips_and_remembers_healthy_endpoint() {
        let (prepared, raw) = multi_chunk_file_fixture(3);
        let total = prepared.encrypted.len();
        let received = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let store = received.clone();

        // Endpoint 0 always fails with 503; endpoint 1 serves uploads and downloads cleanly.
        let dead = MockCdnServer::start(|_, _, _| MockCdnAction::Status(503));
        let ciphertext = prepared.encrypted.clone();
        let raw_len = raw.len() as u64;
        let healthy = MockCdnServer::start(move |_req, path, fields| {
            if path == "/uploadv3" {
                record_chunk(&store, total, fields);
                MockCdnAction::Ok {
                    reply: upload_ok_reply(fields, "failover-file-id"),
                    close: false,
                }
            } else {
                let descriptor = MediaDescriptor {
                    file_id: "failover-file-id".into(),
                    aes_key: vec![0x42; 16],
                    quality: MediaQuality::File,
                    expected_bytes: Some(raw_len),
                    expected_md5: None,
                    strict_size: true,
                    expires_at: None,
                };
                MockCdnAction::Ok {
                    reply: download_reply(fields, &descriptor, &ciphertext),
                    close: false,
                }
            }
        });

        let cdn = client();
        let endpoints = vec![dead.addr, healthy.addr];
        let mut upload_session = CdnSession::new(&cdn, endpoints.clone(), FAST_RETRY_POLICY);
        let uploaded = cdn
            .upload_with_transport(
                UploadRef::Memory(&prepared),
                |_, _| Ok(()),
                |path, fields, fence| upload_session.post(path, fields, fence),
            )
            .unwrap();
        assert_eq!(uploaded.descriptor.file_id, "failover-file-id");
        assert_eq!(dead.requests(), 1, "dead IP should only be tried once");
        assert_eq!(healthy.requests(), total.div_ceil(UPLOAD_CHUNK));
        assert_eq!(healthy.connections(), 1);

        // Next session on the same CdnClient starts directly on endpoint 1 (readback).
        let mut readback_session = CdnSession::new(&cdn, endpoints, FAST_RETRY_POLICY);
        let mut sink = Vec::new();
        let receipt = cdn
            .download_on_route(
                &uploaded.descriptor,
                DownloadRoute::Standard,
                |_, _| Ok(()),
                |path, fields, fence| readback_session.post(path, fields, fence),
                &mut sink,
            )
            .unwrap();
        assert_eq!(
            dead.requests(),
            1,
            "readback should stay on preferred healthy IP"
        );
        assert_eq!(receipt.sha256, prepared.sha256);
        assert_eq!(sink, raw);
    }

    #[test]
    fn cdn_mid_upload_drop_retries_same_ip_once_then_fails_over() {
        let (prepared, raw) = multi_chunk_file_fixture(3);
        let total = prepared.encrypted.len();
        let received = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let store0 = received.clone();
        let store1 = received.clone();

        // Endpoint 0 succeeds on chunks 1..2, then always drops on chunk 3+.
        let ep0 = MockCdnServer::start(move |_req, _path, fields| {
            let seq = integer(fields, "seq").unwrap();
            if seq <= 2 {
                record_chunk(&store0, total, fields);
                MockCdnAction::Ok {
                    reply: upload_ok_reply(fields, "affinity-file-id"),
                    close: false,
                }
            } else {
                MockCdnAction::DropBeforeResponse
            }
        });
        let ep1 = MockCdnServer::start(move |_req, _path, fields| {
            record_chunk(&store1, total, fields);
            MockCdnAction::Ok {
                reply: upload_ok_reply(fields, "affinity-file-id"),
                close: false,
            }
        });

        let cdn = client();
        let mut session = CdnSession::new(&cdn, vec![ep0.addr, ep1.addr], FAST_RETRY_POLICY);
        let uploaded = cdn
            .upload_with_transport(
                UploadRef::Memory(&prepared),
                |_, _| Ok(()),
                |path, fields, fence| session.post(path, fields, fence),
            )
            .unwrap();
        assert_eq!(uploaded.descriptor.file_id, "affinity-file-id");
        // Chunks 1 & 2 succeeded on ep0 (2), chunk 3 attempted twice on ep0 (initial + 1 fresh retry = 4).
        assert_eq!(ep0.requests(), 4);
        // Chunks 3 & 4 succeeded on ep1 without going back to ep0.
        assert_eq!(ep1.requests(), total.div_ceil(UPLOAD_CHUNK) - 2);
        let decrypted = decrypt_cdn(&received.lock().unwrap(), &prepared.aes_key).unwrap();
        assert_eq!(decrypted, raw);
    }

    #[test]
    fn cdn_does_not_retry_non_retryable_http_4xx_or_service_rejection() {
        let (prepared, _) = multi_chunk_file_fixture(1);
        for status in [400u16, 401, 403, 404] {
            let server = MockCdnServer::start(move |_, _, _| MockCdnAction::Status(status));
            let cdn = client();
            let mut session = CdnSession::new(&cdn, vec![server.addr], FAST_RETRY_POLICY);
            let error = cdn
                .upload_with_transport(
                    UploadRef::Memory(&prepared),
                    |_, _| Ok(()),
                    |path, fields, fence| session.post(path, fields, fence),
                )
                .err()
                .unwrap();
            assert_eq!(error.to_string(), format!("CDN HTTP status {status}"));
            assert_eq!(server.requests(), 1, "HTTP {status} must not retry");
        }
        let rejected_server = MockCdnServer::start(|_, _, fields| {
            let mut reply = CdnFields::new();
            put(&mut reply, "retcode", -1);
            reply.insert("seq".into(), fields["seq"].clone());
            MockCdnAction::Ok {
                reply,
                close: false,
            }
        });
        let cdn = client();
        let mut session = CdnSession::new(&cdn, vec![rejected_server.addr], FAST_RETRY_POLICY);
        let error = cdn
            .upload_with_transport(
                UploadRef::Memory(&prepared),
                |_, _| Ok(()),
                |path, fields, fence| session.post(path, fields, fence),
            )
            .err()
            .unwrap();
        assert_eq!(
            ServiceRejected::find(&error),
            Some(&ServiceRejected::new(Service::CdnUpload, -1))
        );
        assert_eq!(
            rejected_server.requests(),
            1,
            "ServiceRejected must not retry"
        );
    }

    #[test]
    fn cdn_retry_aborts_immediately_when_fence_cancels() {
        const LONG_BACKOFFS: [Duration; 2] = [Duration::from_secs(5), Duration::from_secs(5)];
        const LONG_POLICY: RetryPolicy = RetryPolicy {
            backoffs: &LONG_BACKOFFS,
            sleep_slice: Duration::from_millis(10),
        };
        let (prepared, _) = multi_chunk_file_fixture(2);
        let cancelled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let trigger = cancelled.clone();
        let server = MockCdnServer::start(move |_req, _path, fields| {
            let seq = integer(fields, "seq").unwrap();
            if seq == 1 {
                MockCdnAction::Ok {
                    reply: upload_ok_reply(fields, "cancel-file-id"),
                    close: false,
                }
            } else {
                // Cancel arrives while chunk 2 drops; retry must stop without resending.
                trigger.store(true, Ordering::SeqCst);
                MockCdnAction::DropBeforeResponse
            }
        });
        let cdn = client();
        let mut session = CdnSession::new(&cdn, vec![server.addr], LONG_POLICY);
        let started = Instant::now();
        let error = cdn
            .upload_with_transport(
                UploadRef::Memory(&prepared),
                |_, _| {
                    ensure!(!cancelled.load(Ordering::SeqCst), "media_cancelled");
                    Ok(())
                },
                |path, fields, fence| session.post(path, fields, fence),
            )
            .err()
            .unwrap();
        assert_eq!(error.to_string(), "media_cancelled");
        assert_eq!(
            server.requests(),
            2,
            "must not retry chunk 2 after fence triggers"
        );
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "cancellation must not wait for retry backoff"
        );
    }

    #[test]
    fn cdn_exhausted_retries_preserve_transport_error_code() {
        let (prepared, _) = multi_chunk_file_fixture(1);
        let server = MockCdnServer::start(|_, _, _| MockCdnAction::Status(503));
        let cdn = client();
        let mut session = CdnSession::new(&cdn, vec![server.addr], FAST_RETRY_POLICY);
        let error = cdn
            .upload_with_transport(
                UploadRef::Memory(&prepared),
                |_, _| Ok(()),
                |path, fields, fence| session.post(path, fields, fence),
            )
            .err()
            .unwrap();
        assert_eq!(error.to_string(), "CDN HTTP status 503");
        assert_eq!(server.requests(), ZERO_BACKOFFS.len() + 1);
    }

    #[test]
    fn cdn_file_backed_streaming_upload_recovers_from_mid_stream_drop() {
        let (memory, raw) = multi_chunk_file_fixture(4);
        let total = memory.encrypted.len();
        let dir = wechat_platform::private_tempdir("wechat-cdn-file-retry-").unwrap();
        let file_path = dir.path().join("source.bin");
        std::fs::write(&file_path, &raw).unwrap();
        let prepared = PreparedFileUpload::new(
            std::fs::File::open(&file_path).unwrap(),
            raw.len() as u64,
            &memory.md5,
            &memory.sha256,
            MediaQuality::File,
            &memory.file_name,
            &memory.destination,
            &memory.aes_key,
            &memory.file_key,
        )
        .unwrap();
        let received = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let store = received.clone();
        let dropped = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let drop_once = dropped.clone();
        let server = MockCdnServer::start(move |_req, path, fields| {
            assert_eq!(path, "/uploadv3");
            let seq = integer(fields, "seq").unwrap();
            if seq == 3 && !drop_once.swap(true, Ordering::SeqCst) {
                return MockCdnAction::DropBeforeResponse;
            }
            record_chunk(&store, total, fields);
            MockCdnAction::Ok {
                reply: upload_ok_reply(fields, "streamed-file-id"),
                close: false,
            }
        });
        let cdn = client();
        let mut session = CdnSession::new(&cdn, vec![server.addr], FAST_RETRY_POLICY);
        let uploaded = cdn
            .upload_with_transport(
                UploadRef::File(&prepared),
                |_, _| Ok(()),
                |path, fields, fence| session.post(path, fields, fence),
            )
            .unwrap();
        assert_eq!(uploaded.descriptor.file_id, "streamed-file-id");
        assert_eq!(uploaded.sha256, memory.sha256);
        assert_eq!(server.requests(), total.div_ceil(UPLOAD_CHUNK) + 1);
        assert_eq!(
            server.connections(),
            2,
            "initial keep-alive + 1 fresh socket after drop"
        );
        let decrypted = decrypt_cdn(&received.lock().unwrap(), &memory.aes_key).unwrap();
        assert_eq!(decrypted, raw);
    }

    #[test]
    fn cdn_retry_sleep_interrupts_promptly_when_fence_triggers_mid_backoff() {
        const SLOW_BACKOFFS: [Duration; 1] = [Duration::from_secs(5)];
        const SLOW_POLICY: RetryPolicy = RetryPolicy {
            backoffs: &SLOW_BACKOFFS,
            sleep_slice: Duration::from_millis(15),
        };
        let (prepared, _) = multi_chunk_file_fixture(1);
        let (dropped_tx, dropped_rx) = std::sync::mpsc::sync_channel(1);
        let server = MockCdnServer::start(move |_, _, _| {
            let _ = dropped_tx.try_send(());
            MockCdnAction::DropBeforeResponse
        });
        let cancelled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let signal = cancelled.clone();
        let cancel_thread = std::thread::spawn(move || {
            dropped_rx.recv().unwrap();
            std::thread::sleep(Duration::from_millis(60));
            signal.store(true, Ordering::SeqCst);
        });
        let cdn = client();
        let mut session = CdnSession::new(&cdn, vec![server.addr], SLOW_POLICY);
        let started = Instant::now();
        let error = cdn
            .upload_with_transport(
                UploadRef::Memory(&prepared),
                |_, _| {
                    ensure!(!cancelled.load(Ordering::SeqCst), "auth_required");
                    Ok(())
                },
                |path, fields, fence| session.post(path, fields, fence),
            )
            .err()
            .unwrap();
        cancel_thread.join().unwrap();
        assert_eq!(error.to_string(), "auth_required");
        assert_eq!(server.requests(), 1);
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "mid-backoff cancellation took {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn cdn_session_deduplicates_server_ips_preserving_order() {
        let ip_a = Ipv4Addr::new(1, 1, 1, 1);
        let ip_b = Ipv4Addr::new(8, 8, 8, 8);
        let ip_c = Ipv4Addr::new(9, 9, 9, 9);
        let cdn = CdnClient::new(
            CdnConfig {
                version: 1,
                uin: 12345,
                client_version: 456,
                client_os_type: "synthetic-client".into(),
                auth_key: b"synthetic-auth".to_vec(),
                server_ips: vec![ip_a, ip_a, ip_b, ip_a, ip_c, ip_b],
                front_id: 0,
                location: None,
            },
            Duration::from_secs(25),
        )
        .unwrap();
        let session = cdn.session();
        assert_eq!(
            session.endpoints,
            vec![
                SocketAddr::from((ip_a, 443)),
                SocketAddr::from((ip_b, 443)),
                SocketAddr::from((ip_c, 443)),
            ]
        );
    }

    struct RecordingClock {
        unix_ms: std::sync::atomic::AtomicU64,
        sleeps: std::sync::Mutex<Vec<Duration>>,
    }
    impl RecordingClock {
        fn new(unix_secs: u64) -> Self {
            Self {
                unix_ms: std::sync::atomic::AtomicU64::new(unix_secs * 1000),
                sleeps: std::sync::Mutex::new(Vec::new()),
            }
        }
    }
    impl Clock for RecordingClock {
        fn monotonic_ms(&self) -> u64 {
            1000
        }
        fn unix_time_ms(&self) -> Result<u64> {
            Ok(self.unix_ms.load(Ordering::Acquire))
        }
        fn sleep<'a>(&'a self, duration: Duration) -> crate::transport::TransportFuture<'a, ()> {
            self.sleeps.lock().unwrap().push(duration);
            Box::pin(std::future::ready(()))
        }
    }

    struct FnHttp<F>(F);
    impl<F> HttpTransport for FnHttp<F>
    where
        F: Fn(HttpRequest) -> Result<crate::transport::HttpResponse> + Send + Sync,
    {
        fn send<'a>(
            &'a self,
            request: HttpRequest,
        ) -> crate::transport::TransportFuture<'a, Result<crate::transport::HttpResponse>> {
            let outcome = (self.0)(request);
            Box::pin(async move { outcome })
        }
    }

    struct MemoryAsyncSource(std::sync::Mutex<Vec<u8>>);
    impl AsyncUploadSource for MemoryAsyncSource {
        fn read_at<'a>(
            &'a self,
            offset: u64,
            buf: &'a mut [u8],
        ) -> crate::transport::TransportFuture<'a, Result<()>> {
            let result = (|| {
                let data = self.0.lock().unwrap();
                let start = usize::try_from(offset)?;
                let end = start
                    .checked_add(buf.len())
                    .ok_or_else(|| anyhow::anyhow!("Upload source range overflow"))?;
                ensure!(end <= data.len(), "Upload source changed");
                buf.copy_from_slice(&data[start..end]);
                Ok(())
            })();
            Box::pin(async move { result })
        }
    }

    fn tiny_jpeg() -> Vec<u8> {
        let mut out = Vec::new();
        let img = image::RgbImage::from_pixel(4, 4, image::Rgb([0x22, 0x44, 0x66]));
        img.write_to(
            &mut std::io::Cursor::new(&mut out),
            image::ImageFormat::Jpeg,
        )
        .unwrap();
        out
    }

    #[tokio::test]
    #[expect(clippy::too_many_lines)]
    async fn async_cdn_download_failover_storage_sink_and_expiry() {
        let ip_a = Ipv4Addr::new(1, 1, 1, 1);
        let ip_b = Ipv4Addr::new(8, 8, 8, 8);
        let cdn = CdnClient::new(
            CdnConfig {
                version: 1,
                uin: 12345,
                client_version: 456,
                client_os_type: "synthetic-client".into(),
                auth_key: b"synthetic-auth".to_vec(),
                server_ips: vec![ip_a, ip_b],
                front_id: 0,
                location: None,
            },
            Duration::from_secs(25),
        )
        .unwrap();
        let (mut descriptor, raw, ciphertext) =
            download_fixture(UPLOAD_CHUNK + 200, MediaQuality::File);
        descriptor.expires_at = Some(2_000_000_000);

        let clock = RecordingClock::new(1_700_000_000);
        let attempts = std::sync::atomic::AtomicUsize::new(0);
        let seen_hosts = std::sync::Mutex::new(Vec::new());
        let desc_for_http = descriptor.clone();
        let ct_for_http = ciphertext.clone();
        let http = FnHttp(|req: HttpRequest| {
            assert_eq!(req.method, HttpMethod::Post);
            assert_eq!(req.url.scheme(), "http");
            assert_eq!(req.url.port(), Some(443));
            seen_hosts
                .lock()
                .unwrap()
                .push(req.url.host_str().unwrap().to_owned());
            let n = attempts.fetch_add(1, Ordering::AcqRel);
            if n == 0 {
                return Err(TransportError::Disconnected.into());
            }
            if n == 2 {
                return Ok(crate::transport::HttpResponse {
                    status: 503,
                    headers: vec![],
                    body: vec![],
                });
            }
            let fields = unpack_cdn(&req.body)?;
            let reply = download_reply(&fields, &desc_for_http, &ct_for_http);
            Ok(crate::transport::HttpResponse {
                status: 200,
                headers: vec![],
                body: pack_cdn(&reply)?,
            })
        });

        // 1. Download into memory with failover across both IPs + 503 retry + backoff sleep.
        let downloaded = cdn
            .download_async(&descriptor, &http, &clock)
            .await
            .unwrap();
        assert_eq!(downloaded.bytes, raw);
        assert_eq!(downloaded.md5, descriptor.expected_md5.as_deref().unwrap());
        assert_eq!(downloaded.sha256, hex::encode(sha256(&raw)));
        assert_eq!(
            *seen_hosts.lock().unwrap(),
            vec!["1.1.1.1", "8.8.8.8", "8.8.8.8", "1.1.1.1"]
        );
        assert!(
            !clock.sleeps.lock().unwrap().is_empty(),
            "retry backoff must invoke Clock::sleep"
        );

        // 2. Download directly to a sink + storage download route.
        let desc_for_sink = descriptor.clone();
        let ct_for_sink = ciphertext.clone();
        let storage_http = FnHttp(|req: HttpRequest| {
            let fields = unpack_cdn(&req.body)?;
            let reply = download_reply(&fields, &desc_for_sink, &ct_for_sink);
            Ok(crate::transport::HttpResponse {
                status: 200,
                headers: vec![],
                body: pack_cdn(&reply)?,
            })
        });
        let mut sink = Vec::new();
        let receipt = cdn
            .download_to_with_progress_async(
                &descriptor,
                &storage_http,
                &clock,
                |_, _| Ok(()),
                &mut sink,
            )
            .await
            .unwrap();
        assert_eq!(sink, raw);
        assert_eq!(receipt.byte_length, raw.len() as u64);

        let storage_dl = cdn
            .download_storage_with_progress_async(
                &descriptor,
                "pack-task-1",
                &storage_http,
                &clock,
                |_, _| Ok(()),
            )
            .await
            .unwrap();
        assert_eq!(storage_dl.bytes, raw);

        // 2b. Voice CDN download over async transport uses filetype=15 and tolerates length drift.
        let voice_desc = VoiceCdnDescriptor {
            file_id: descriptor.file_id.clone(),
            aes_key: descriptor.aes_key.clone(),
            expected_bytes: Some((raw.len() + 32) as u64),
        };
        let saw_voice_filetype = std::sync::Mutex::new(None);
        let desc_for_voice = descriptor.clone();
        let ct_for_voice = ciphertext.clone();
        let voice_http = FnHttp(|req: HttpRequest| {
            assert_eq!(req.url.path(), "/download");
            let fields = unpack_cdn(&req.body)?;
            *saw_voice_filetype.lock().unwrap() = Some(integer(&fields, "filetype")?);
            let reply = download_reply(&fields, &desc_for_voice, &ct_for_voice);
            Ok(crate::transport::HttpResponse {
                status: 200,
                headers: vec![],
                body: pack_cdn(&reply)?,
            })
        });
        let voice_bytes = cdn
            .download_voice_with_progress_async(&voice_desc, &voice_http, &clock, |_, _| Ok(()))
            .await
            .unwrap();
        assert_eq!(voice_bytes, raw);
        assert_eq!(*saw_voice_filetype.lock().unwrap(), Some(15));

        // 3. Expiry enforced via Clock without reaching HttpTransport.
        let expired_clock = RecordingClock::new(2_000_000_000);
        let never_called = FnHttp(|_| bail!("must not call transport on expired media"));
        let err = cdn
            .download_async(&descriptor, &never_called, &expired_clock)
            .await
            .err()
            .unwrap();
        assert_eq!(err.to_string(), "media_expired");

        // 4. Non-retryable 403 fails immediately without sleeping or retrying.
        let status_clock = RecordingClock::new(1_700_000_000);
        let calls_403 = std::sync::atomic::AtomicUsize::new(0);
        let http_403 = FnHttp(|_| {
            calls_403.fetch_add(1, Ordering::AcqRel);
            Ok(crate::transport::HttpResponse {
                status: 403,
                headers: vec![],
                body: vec![],
            })
        });
        let err = cdn
            .download_async(&descriptor, &http_403, &status_clock)
            .await
            .err()
            .unwrap();
        assert_eq!(err.to_string(), "CDN HTTP status 403");
        assert_eq!(calls_403.load(Ordering::Acquire), 1);
        assert!(status_clock.sleeps.lock().unwrap().is_empty());

        // 5. Fence abort stops retry during backoff sleep without another request.
        let fence_calls = std::sync::atomic::AtomicUsize::new(0);
        let cancelled = std::sync::atomic::AtomicBool::new(false);
        let fence_http = FnHttp(|_| {
            fence_calls.fetch_add(1, Ordering::AcqRel);
            cancelled.store(true, Ordering::Release);
            Err(TransportError::Timeout.into())
        });
        let err = cdn
            .download_with_progress_async(&descriptor, &fence_http, &status_clock, |_, _| {
                ensure!(!cancelled.load(Ordering::Acquire), "media_cancelled");
                Ok(())
            })
            .await
            .err()
            .unwrap();
        assert_eq!(err.to_string(), "media_cancelled");
        assert_eq!(fence_calls.load(Ordering::Acquire), 1);
    }

    #[tokio::test]
    async fn async_cdn_retries_the_same_address_after_an_interrupted_reply() {
        let cdn = CdnClient::new(
            CdnConfig {
                version: 1,
                uin: 12345,
                client_version: 456,
                client_os_type: "synthetic-client".into(),
                auth_key: b"synthetic-auth".to_vec(),
                server_ips: vec![Ipv4Addr::new(1, 1, 1, 1), Ipv4Addr::new(8, 8, 8, 8)],
                front_id: 0,
                location: None,
            },
            Duration::from_secs(25),
        )
        .unwrap();
        let (descriptor, raw, ciphertext) =
            download_fixture(UPLOAD_CHUNK + 200, MediaQuality::File);
        let clock = RecordingClock::new(1_700_000_000);
        for (failure, expected) in [
            // A connection dropped after an earlier success: retry this address once.
            (
                TransportError::Interrupted,
                ["1.1.1.1", "1.1.1.1", "1.1.1.1"],
            ),
            // No connection at all: move to the next address.
            (
                TransportError::Disconnected,
                ["1.1.1.1", "1.1.1.1", "8.8.8.8"],
            ),
        ] {
            let attempts = std::sync::atomic::AtomicUsize::new(0);
            let seen_hosts = std::sync::Mutex::new(Vec::new());
            let http = FnHttp(|req: HttpRequest| {
                seen_hosts
                    .lock()
                    .unwrap()
                    .push(req.url.host_str().unwrap().to_owned());
                if attempts.fetch_add(1, Ordering::AcqRel) == 1 {
                    return Err(failure.into());
                }
                let fields = unpack_cdn(&req.body)?;
                let reply = download_reply(&fields, &descriptor, &ciphertext);
                Ok(crate::transport::HttpResponse {
                    status: 200,
                    headers: vec![],
                    body: pack_cdn(&reply)?,
                })
            });
            let fresh = CdnClient::new(cdn.config.clone(), Duration::from_secs(25)).unwrap();
            let downloaded = fresh
                .download_async(&descriptor, &http, &clock)
                .await
                .unwrap();
            assert_eq!(downloaded.bytes, raw);
            assert_eq!(*seen_hosts.lock().unwrap(), expected, "{failure:?}");
        }
    }

    #[tokio::test]
    async fn async_cdn_upload_memory_source_image_and_video() {
        let cdn = client();
        let clock = RecordingClock::new(1_700_000_000);
        let (prepared, raw) = multi_chunk_file_fixture(2);
        let total = prepared.encrypted.len();

        // 1. In-memory upload_async.
        let received = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let store = received.clone();
        let http = FnHttp(move |req: HttpRequest| {
            assert_eq!(req.url.path(), "/uploadv3");
            let fields = unpack_cdn(&req.body)?;
            record_chunk(&store, total, &fields);
            Ok(crate::transport::HttpResponse {
                status: 200,
                headers: vec![],
                body: pack_cdn(&upload_ok_reply(&fields, "async-file-id"))?,
            })
        });
        let uploaded = cdn.upload_async(&prepared, &http, &clock).await.unwrap();
        assert_eq!(uploaded.descriptor.file_id, "async-file-id");
        assert_eq!(
            decrypt_cdn(&received.lock().unwrap(), &prepared.aes_key).unwrap(),
            raw
        );

        // 2. Streaming PreparedAsyncUpload produces byte-identical ciphertext and detects tampering.
        let source = std::sync::Arc::new(MemoryAsyncSource(std::sync::Mutex::new(raw.clone())));
        let async_prepared = PreparedAsyncUpload::new(
            source.clone(),
            raw.len() as u64,
            &prepared.md5,
            &prepared.sha256,
            MediaQuality::File,
            &prepared.file_name,
            &prepared.destination,
            &prepared.aes_key,
            &prepared.file_key,
        )
        .unwrap();
        assert_eq!(
            async_prepared.to_memory().await.unwrap().encrypted,
            prepared.encrypted
        );
        let received_stream = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let store2 = received_stream.clone();
        let http_stream = FnHttp(move |req: HttpRequest| {
            let fields = unpack_cdn(&req.body)?;
            record_chunk(&store2, total, &fields);
            Ok(crate::transport::HttpResponse {
                status: 200,
                headers: vec![],
                body: pack_cdn(&upload_ok_reply(&fields, "async-source-id"))?,
            })
        });
        let uploaded_stream = cdn
            .upload_source_with_progress_async(&async_prepared, &http_stream, &clock, |_, _| Ok(()))
            .await
            .unwrap();
        assert_eq!(uploaded_stream.descriptor.file_id, "async-source-id");
        assert_eq!(*received_stream.lock().unwrap(), prepared.encrypted);

        // Tampering with source bytes rejects before sending final block.
        source.0.lock().unwrap()[0] ^= 0xff;
        let sent_last = std::sync::atomic::AtomicBool::new(false);
        let http_tamper = FnHttp(|req: HttpRequest| {
            let fields = unpack_cdn(&req.body)?;
            if integer(&fields, "rangeend")? as usize + 1 == total {
                sent_last.store(true, Ordering::Release);
            }
            Ok(crate::transport::HttpResponse {
                status: 200,
                headers: vec![],
                body: pack_cdn(&upload_ok_reply(&fields, "must-not-finish"))?,
            })
        });
        assert!(cdn
            .upload_source_with_progress_async(&async_prepared, &http_tamper, &clock, |_, _| {
                Ok(())
            })
            .await
            .is_err());
        assert!(!sent_last.load(Ordering::Acquire));

        // 3. upload_image_async + upload_video_async.
        let jpeg = tiny_jpeg();
        let prepared_img =
            PreparedImageUpload::prepare(&jpeg, &jpeg, &jpeg, "photo.jpg", "filehelper").unwrap();
        let http_img = FnHttp(|req: HttpRequest| {
            let fields = unpack_cdn(&req.body)?;
            assert!(fields.contains_key("midimgdata"));
            assert!(fields.contains_key("thumbdata"));
            Ok(crate::transport::HttpResponse {
                status: 200,
                headers: vec![],
                body: pack_cdn(&upload_ok_reply(&fields, "async-img-id"))?,
            })
        });
        let uploaded_img = cdn
            .upload_image_async(&prepared_img, &http_img, &clock)
            .await
            .unwrap();
        assert_eq!(uploaded_img.standard.descriptor.file_id, "async-img-id");
        assert_eq!(
            uploaded_img.original.as_ref().unwrap().descriptor.file_id,
            "async-img-id"
        );

        let mut mp4 = b"\x00\x00\x00\x18ftypisom\x00\x00\x02\x00isommp41".to_vec();
        mp4.resize(128, 0xaa);
        let prepared_vid =
            PreparedVideoUpload::prepare(&mp4, &jpeg, "clip.mp4", "filehelper").unwrap();
        let http_vid = FnHttp(|req: HttpRequest| {
            let fields = unpack_cdn(&req.body)?;
            assert_eq!(integer(&fields, "smallvideoflag")?, 0);
            assert!(fields.contains_key("thumbdata"));
            Ok(crate::transport::HttpResponse {
                status: 200,
                headers: vec![],
                body: pack_cdn(&upload_ok_reply(&fields, "async-vid-id"))?,
            })
        });
        let uploaded_vid = cdn
            .upload_video_async(&prepared_vid, &http_vid, &clock)
            .await
            .unwrap();
        assert_eq!(uploaded_vid.video.descriptor.file_id, "async-vid-id");
        assert_eq!(uploaded_vid.thumbnail.descriptor.file_id, "async-vid-id");
    }

    #[tokio::test]
    async fn async_backoff_respects_monotonic_elapsed_time_under_throttled_timers() {
        struct ThrottledClock {
            now_ms: std::sync::atomic::AtomicU64,
            calls: std::sync::atomic::AtomicUsize,
        }
        impl Clock for ThrottledClock {
            fn monotonic_ms(&self) -> u64 {
                self.now_ms.load(Ordering::Acquire)
            }
            fn unix_time_ms(&self) -> Result<u64> {
                Ok(1_700_000_000_000)
            }
            fn sleep<'a>(
                &'a self,
                _duration: Duration,
            ) -> crate::transport::TransportFuture<'a, ()> {
                self.calls.fetch_add(1, Ordering::AcqRel);
                // Simulate a background browser tab clamping setTimeout to 1000ms.
                self.now_ms.fetch_add(1000, Ordering::AcqRel);
                Box::pin(std::future::ready(()))
            }
        }
        let clock = ThrottledClock {
            now_ms: std::sync::atomic::AtomicU64::new(0),
            calls: std::sync::atomic::AtomicUsize::new(0),
        };
        sleep_with_fence_async(
            &clock,
            Duration::from_millis(2000),
            Duration::from_millis(100),
            &mut || Ok(()),
        )
        .await
        .unwrap();
        assert_eq!(
            clock.calls.load(Ordering::Acquire),
            2,
            "2000ms backoff under 1000ms clamped timers must finish in 2 sleeps, not 20"
        );
    }

    #[tokio::test]
    async fn async_cdn_download_pipelines_up_to_four_ranges_and_commits_in_order() {
        use std::sync::{Arc, Mutex};
        use tokio::sync::Notify;

        struct PipelinedDownloadHttp {
            descriptor: MediaDescriptor,
            ciphertext: Vec<u8>,
            chunk_bytes: usize,
            in_flight: AtomicUsize,
            peak_in_flight: AtomicUsize,
            expected_path: &'static str,
            gate_released: std::sync::atomic::AtomicBool,
            gate: Notify,
            release_order: Mutex<Vec<usize>>,
        }

        impl HttpTransport for PipelinedDownloadHttp {
            fn send<'a>(
                &'a self,
                request: HttpRequest,
            ) -> crate::transport::TransportFuture<'a, Result<crate::transport::HttpResponse>>
            {
                Box::pin(async move {
                    assert_eq!(request.url.path(), self.expected_path);
                    let fields = unpack_cdn(&request.body)?;
                    let start = usize::try_from(integer(&fields, "rangestart")?)?;
                    let active = self.in_flight.fetch_add(1, Ordering::AcqRel) + 1;
                    self.peak_in_flight.fetch_max(active, Ordering::AcqRel);
                    // Hold the first batch of pipelined ranges (after range 0)
                    // until all 4 slots are concurrently active, then release
                    // later ranges first to verify out-of-order completion.
                    if start > 0 && !self.gate_released.load(Ordering::Acquire) {
                        if active >= CDN_DOWNLOAD_CONCURRENCY {
                            self.gate_released.store(true, Ordering::Release);
                            self.gate.notify_waiters();
                        } else {
                            while !self.gate_released.load(Ordering::Acquire) {
                                self.gate.notified().await;
                            }
                        }
                        // Yield slightly more for earlier ranges so higher
                        // offsets finish first.
                        let yields =
                            CDN_DOWNLOAD_CONCURRENCY.saturating_sub(start / self.chunk_bytes);
                        for _ in 0..yields {
                            tokio::task::yield_now().await;
                        }
                    }
                    self.release_order.lock().unwrap().push(start);
                    let reply = download_reply(&fields, &self.descriptor, &self.ciphertext);
                    self.in_flight.fetch_sub(1, Ordering::AcqRel);
                    Ok(crate::transport::HttpResponse {
                        status: 200,
                        headers: vec![],
                        body: pack_cdn(&reply)?,
                    })
                })
            }
        }

        let cdn = client();
        let clock = RecordingClock::new(1_700_000_000);

        // 1. Standard /download route (6 ranges) with distinct bytes per chunk.
        let mut raw = Vec::with_capacity(UPLOAD_CHUNK * 5 + 200);
        for i in 0..(UPLOAD_CHUNK * 5 + 200) {
            raw.push(((i * 31) ^ (i >> 8)) as u8);
        }
        let key = vec![0x31; 16];
        let ciphertext = ecb_encrypt(&raw, &key).unwrap();
        let descriptor = MediaDescriptor {
            file_id: "synthetic-pipelined-file".into(),
            aes_key: key,
            quality: MediaQuality::File,
            expected_bytes: Some(raw.len() as u64),
            expected_md5: Some(hex::encode(md5(&raw))),
            strict_size: true,
            expires_at: None,
        };
        let http = Arc::new(PipelinedDownloadHttp {
            descriptor: descriptor.clone(),
            ciphertext,
            chunk_bytes: UPLOAD_CHUNK,
            in_flight: AtomicUsize::new(0),
            peak_in_flight: AtomicUsize::new(0),
            expected_path: "/download",
            gate_released: std::sync::atomic::AtomicBool::new(false),
            gate: Notify::new(),
            release_order: Mutex::new(Vec::new()),
        });
        let mut progress_positions = Vec::new();
        let downloaded = cdn
            .download_with_progress_async(&descriptor, http.as_ref(), &clock, |pos, _| {
                progress_positions.push(pos);
                Ok(())
            })
            .await
            .unwrap();
        assert_eq!(downloaded.bytes, raw);
        assert_eq!(downloaded.md5, descriptor.expected_md5.as_deref().unwrap());
        assert_eq!(
            http.peak_in_flight.load(Ordering::Acquire),
            CDN_DOWNLOAD_CONCURRENCY
        );
        assert!(progress_positions.windows(2).all(|w| w[0] <= w[1]));
        {
            let order = http.release_order.lock().unwrap();
            assert!(
                !order.windows(2).all(|w| w[0] < w[1]),
                "expected out-of-order range completion on /download: {order:?}"
            );
        }

        // 2. Large-file /downloadbig route (6 ranges of 512 KiB).
        let big_len = 512 * 1024 * 5 + 200;
        let mut big_raw = Vec::with_capacity(big_len);
        for i in 0..big_len {
            big_raw.push(((i * 17) ^ (i >> 11)) as u8);
        }
        let big_key = vec![0x42; 16];
        let big_ct = ecb_encrypt(&big_raw, &big_key).unwrap();
        let big_descriptor = MediaDescriptor {
            file_id: "synthetic-pipelined-large".into(),
            aes_key: big_key,
            quality: MediaQuality::LargeFile,
            expected_bytes: Some(big_raw.len() as u64),
            expected_md5: Some(hex::encode(md5(&big_raw))),
            strict_size: true,
            expires_at: None,
        };
        let big_http = Arc::new(PipelinedDownloadHttp {
            descriptor: big_descriptor.clone(),
            ciphertext: big_ct,
            chunk_bytes: 512 * 1024,
            in_flight: AtomicUsize::new(0),
            peak_in_flight: AtomicUsize::new(0),
            expected_path: "/downloadbig",
            gate_released: std::sync::atomic::AtomicBool::new(false),
            gate: Notify::new(),
            release_order: Mutex::new(Vec::new()),
        });
        let big_downloaded = cdn
            .download_async(&big_descriptor, big_http.as_ref(), &clock)
            .await
            .unwrap();
        assert_eq!(big_downloaded.bytes, big_raw);
        assert_eq!(
            big_http.peak_in_flight.load(Ordering::Acquire),
            CDN_DOWNLOAD_CONCURRENCY
        );
        {
            let order = big_http.release_order.lock().unwrap();
            assert!(
                !order.windows(2).all(|w| w[0] < w[1]),
                "expected out-of-order range completion on /downloadbig: {order:?}"
            );
        }
    }

    #[tokio::test]
    async fn async_cdn_download_short_range_falls_back_to_sequential_without_corruption() {
        let mut raw = Vec::with_capacity(UPLOAD_CHUNK * 4 + 123);
        for i in 0..(UPLOAD_CHUNK * 4 + 123) {
            raw.push((i % 251) as u8);
        }
        let key = vec![0x24; 16];
        let ciphertext = ecb_encrypt(&raw, &key).unwrap();
        let descriptor = MediaDescriptor {
            file_id: "synthetic-short-range".into(),
            aes_key: key,
            quality: MediaQuality::File,
            expected_bytes: Some(raw.len() as u64),
            expected_md5: Some(hex::encode(md5(&raw))),
            strict_size: false,
            expires_at: None,
        };
        let cdn = client();
        let clock = RecordingClock::new(1_700_000_000);
        let desc_for_http = descriptor.clone();
        let ct_for_http = ciphertext.clone();
        let http = FnHttp(|req: HttpRequest| {
            let fields = unpack_cdn(&req.body)?;
            let start = usize::try_from(integer(&fields, "rangestart")?)?;
            let end = usize::try_from(integer(&fields, "rangeend")?)?;
            // Return half of range 1 (still a multiple of 16 for AES blocks) to
            // force discarding prefetched ranges and falling back sequentially.
            let actual_end = if start == UPLOAD_CHUNK {
                (start + UPLOAD_CHUNK / 2 - 1).min(end)
            } else {
                end
            };
            let mut reply = CdnFields::new();
            put(&mut reply, "retcode", 0);
            reply.insert("seq".into(), fields["seq"].clone());
            reply.insert("fileid".into(), desc_for_http.file_id.as_bytes().to_vec());
            put(&mut reply, "totalsize", ct_for_http.len());
            put(&mut reply, "rangestart", start);
            put(&mut reply, "rangeend", actual_end);
            reply.insert("filedata".into(), ct_for_http[start..=actual_end].to_vec());
            Ok(crate::transport::HttpResponse {
                status: 200,
                headers: vec![],
                body: pack_cdn(&reply)?,
            })
        });
        let downloaded = cdn
            .download_async(&descriptor, &http, &clock)
            .await
            .unwrap();
        assert_eq!(downloaded.bytes, raw);
    }

    #[tokio::test]
    async fn async_cdn_retry_sends_connection_close_and_deprioritizes_bad_ip() {
        let ip_a = Ipv4Addr::new(1, 1, 1, 1);
        let ip_b = Ipv4Addr::new(8, 8, 8, 8);
        let ip_c = Ipv4Addr::new(9, 9, 9, 9);
        let cdn = CdnClient::new(
            CdnConfig {
                version: 1,
                uin: 12345,
                client_version: 456,
                client_os_type: "synthetic-client".into(),
                auth_key: b"synthetic-auth".to_vec(),
                server_ips: vec![ip_a, ip_b, ip_c],
                front_id: 0,
                location: None,
            },
            Duration::from_secs(25),
        )
        .unwrap();
        let (descriptor, raw, ciphertext) = download_fixture(UPLOAD_CHUNK + 64, MediaQuality::File);
        let clock = RecordingClock::new(1_700_000_000);
        let seen = std::sync::Mutex::new(Vec::<(String, bool)>::new());
        let attempts = AtomicUsize::new(0);
        let desc_for_http = descriptor.clone();
        let ct_for_http = ciphertext.clone();
        let http = FnHttp(|req: HttpRequest| {
            let host = req.url.host_str().unwrap().to_owned();
            let has_close = req.headers.iter().any(|(k, v)| {
                k.eq_ignore_ascii_case("connection") && v.eq_ignore_ascii_case("close")
            });
            seen.lock().unwrap().push((host, has_close));
            let n = attempts.fetch_add(1, Ordering::AcqRel);
            // Attempt 0 (ip_a) disconnects -> cooldown ip_a, retry on ip_b with Connection: close.
            // Attempt 1 (ip_b) succeeds on range 0.
            // Attempt 2 (ip_b) fails with 503 on range 1 -> cooldown ip_b, MUST pick ip_c
            // (not cooled ip_a!) with Connection: close.
            if n == 0 {
                return Err(TransportError::Disconnected.into());
            }
            if n == 2 {
                return Ok(crate::transport::HttpResponse {
                    status: 503,
                    headers: vec![],
                    body: vec![],
                });
            }
            let fields = unpack_cdn(&req.body)?;
            let reply = download_reply(&fields, &desc_for_http, &ct_for_http);
            Ok(crate::transport::HttpResponse {
                status: 200,
                headers: vec![],
                body: pack_cdn(&reply)?,
            })
        });
        let downloaded = cdn
            .download_async(&descriptor, &http, &clock)
            .await
            .unwrap();
        assert_eq!(downloaded.bytes, raw);
        assert_eq!(
            *seen.lock().unwrap(),
            vec![
                ("1.1.1.1".into(), false),
                ("8.8.8.8".into(), true),
                ("8.8.8.8".into(), false),
                ("9.9.9.9".into(), true),
            ]
        );
    }

    #[tokio::test]
    async fn async_cdn_parallel_download_cancels_promptly_during_retry_backoff() {
        let (descriptor, _, ciphertext) =
            download_fixture(UPLOAD_CHUNK * 3 + 64, MediaQuality::File);
        let cdn = client();
        let cancelled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let trigger = cancelled.clone();
        let calls = AtomicUsize::new(0);
        let desc_for_http = descriptor.clone();
        let ct_for_http = ciphertext.clone();
        let http = FnHttp(|req: HttpRequest| {
            let fields = unpack_cdn(&req.body)?;
            let start = usize::try_from(integer(&fields, "rangestart")?)?;
            calls.fetch_add(1, Ordering::AcqRel);
            if start == UPLOAD_CHUNK {
                trigger.store(true, Ordering::Release);
                return Err(TransportError::Disconnected.into());
            }
            let reply = download_reply(&fields, &desc_for_http, &ct_for_http);
            Ok(crate::transport::HttpResponse {
                status: 200,
                headers: vec![],
                body: pack_cdn(&reply)?,
            })
        });
        let clock = RecordingClock::new(1_700_000_000);
        let error = cdn
            .download_with_progress_async(&descriptor, &http, &clock, |_, _| {
                ensure!(!cancelled.load(Ordering::Acquire), "media_cancelled");
                Ok(())
            })
            .await
            .err()
            .unwrap();
        assert_eq!(error.to_string(), "media_cancelled");
        // Range 0 + initial batch of 3 pipelined ranges (1, 2, 3); range 1 must NOT be retried.
        assert_eq!(calls.load(Ordering::Acquire), 4);
    }

    #[test]
    fn async_cdn_ip_cooldown_expires_all_cooled_picks_earliest_and_sibling_preserves_failover() {
        struct SteppingClock(std::sync::atomic::AtomicU64);
        impl Clock for SteppingClock {
            fn monotonic_ms(&self) -> u64 {
                self.0.load(Ordering::Acquire)
            }
            fn unix_time_ms(&self) -> Result<u64> {
                Ok(1_700_000_000_000)
            }
        }

        let ip_a = Ipv4Addr::new(1, 1, 1, 1);
        let ip_b = Ipv4Addr::new(8, 8, 8, 8);
        let ip_c = Ipv4Addr::new(9, 9, 9, 9);
        let cdn = CdnClient::new(
            CdnConfig {
                version: 1,
                uin: 12345,
                client_version: 456,
                client_os_type: "synthetic-client".into(),
                auth_key: b"synthetic-auth".to_vec(),
                server_ips: vec![ip_a, ip_b, ip_c],
                front_id: 0,
                location: None,
            },
            Duration::from_secs(25),
        )
        .unwrap();
        let clock = SteppingClock(std::sync::atomic::AtomicU64::new(1000));
        let http = FnHttp(|_| Err(TransportError::Disconnected.into()));
        let mut session = cdn.async_session(&http, &clock);

        // Fail IP 0 at t=1_000ms -> cooled until 121_000ms; switches to IP 1.
        let mut retried_same = false;
        assert_eq!(session.choose_retry_ip(0, true, &mut retried_same), 1);
        assert_eq!(session.current_ip(), 1);

        // A sibling request already in flight on IP 0 succeeding must NOT revert
        // current_ip or clear IP 0's cooldown.
        session.mark_ip_success(0);
        assert_eq!(session.current_ip(), 1);

        // Fail IP 1 at t=11_000ms -> cooled until 131_000ms; picks IP 2 (not cooled IP 0).
        clock.0.store(11_000, Ordering::Release);
        assert_eq!(session.choose_retry_ip(1, true, &mut retried_same), 2);
        assert_eq!(session.current_ip(), 2);

        // Fail IP 2 at t=21_000ms -> all 3 cooled (121s, 131s, 141s); picks earliest (IP 0).
        clock.0.store(21_000, Ordering::Release);
        assert_eq!(session.choose_retry_ip(2, true, &mut retried_same), 0);
        assert_eq!(session.current_ip(), 0);

        // Advance past IP 0's cooldown (t=125_000ms), while IP 1 (131s) and IP 2 (141s)
        // are still cooled: switching away from IP 2 must pick expired IP 0.
        clock.0.store(125_000, Ordering::Release);
        assert_eq!(session.switch_endpoint_from(2), 0);
    }

    #[tokio::test]
    async fn async_cdn_retry_exhaustion_runs_all_six_attempts() {
        let (descriptor, _, _) = download_fixture(128, MediaQuality::File);
        let cdn = client();
        let clock = RecordingClock::new(1_700_000_000);
        let calls = AtomicUsize::new(0);
        let http = FnHttp(|_| {
            calls.fetch_add(1, Ordering::AcqRel);
            Ok(crate::transport::HttpResponse {
                status: 503,
                headers: vec![],
                body: vec![],
            })
        });
        let err = cdn
            .download_async(&descriptor, &http, &clock)
            .await
            .err()
            .unwrap();
        assert_eq!(err.to_string(), "CDN HTTP status 503");
        assert_eq!(calls.load(Ordering::Acquire), CDN_RETRY_BACKOFFS.len() + 1);
    }

    #[tokio::test]
    async fn async_cdn_pipelined_download_respects_throttled_clock_during_retry_backoff() {
        struct ThrottledClock {
            now_ms: std::sync::atomic::AtomicU64,
            calls: AtomicUsize,
        }
        impl Clock for ThrottledClock {
            fn monotonic_ms(&self) -> u64 {
                self.now_ms.load(Ordering::Acquire)
            }
            fn unix_time_ms(&self) -> Result<u64> {
                Ok(1_700_000_000_000)
            }
            fn sleep<'a>(&'a self, _duration: Duration) -> TransportFuture<'a, ()> {
                self.calls.fetch_add(1, Ordering::AcqRel);
                // Advance synchronously on call by 1000ms (background-tab clamping).
                self.now_ms.fetch_add(1000, Ordering::AcqRel);
                Box::pin(std::future::ready(()))
            }
        }

        let (descriptor, raw, ciphertext) =
            download_fixture(UPLOAD_CHUNK * 2 + 64, MediaQuality::File);
        let cdn = client();
        let clock = ThrottledClock {
            now_ms: std::sync::atomic::AtomicU64::new(0),
            calls: AtomicUsize::new(0),
        };
        let range1_fails = AtomicUsize::new(0);
        let desc_for_http = descriptor.clone();
        let ct_for_http = ciphertext.clone();
        let http = FnHttp(|req: HttpRequest| {
            let fields = unpack_cdn(&req.body)?;
            let start = usize::try_from(integer(&fields, "rangestart")?)?;
            // Fail range 1 three times -> backoffs 150ms, 400ms, 1000ms.
            // Under 1000ms clamped timers, each backoff must complete in 1 sleep (3 total),
            // never oversleeping into 10x slice iterations.
            if start == UPLOAD_CHUNK && range1_fails.fetch_add(1, Ordering::AcqRel) < 3 {
                return Err(TransportError::Disconnected.into());
            }
            let reply = download_reply(&fields, &desc_for_http, &ct_for_http);
            Ok(crate::transport::HttpResponse {
                status: 200,
                headers: vec![],
                body: pack_cdn(&reply)?,
            })
        });
        let downloaded = cdn
            .download_async(&descriptor, &http, &clock)
            .await
            .unwrap();
        assert_eq!(downloaded.bytes, raw);
        assert_eq!(
            clock.calls.load(Ordering::Acquire),
            3,
            "150ms + 400ms + 1000ms backoffs under 1000ms clamped timers must take 3 sleeps"
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn async_media_futures_are_send_on_native() {
        fn assert_send<F: std::future::Future + Send>(_: &F) {}
        #[allow(dead_code, clippy::too_many_arguments)]
        fn check_all(
            cdn: &CdnClient,
            desc: &MediaDescriptor,
            voice: &VoiceCdnDescriptor,
            upload: &PreparedUpload,
            async_upload: &PreparedAsyncUpload,
            img: &PreparedImageUpload,
            vid: &PreparedVideoUpload,
            sticker: &StickerDescriptor,
            tp: &TpMediaDescriptor,
            channels: &crate::ChannelsMedia,
            http: &dyn HttpTransport,
            clock: &dyn Clock,
            sink: &mut Vec<u8>,
        ) {
            assert_send(&cdn.download_async(desc, http, clock));
            assert_send(&cdn.download_with_progress_async(desc, http, clock, |_, _| Ok(())));
            assert_send(&cdn.download_to_with_progress_async(
                desc,
                http,
                clock,
                |_, _| Ok(()),
                sink,
            ));
            assert_send(&cdn.download_storage_with_progress_async(
                desc,
                "k",
                http,
                clock,
                |_, _| Ok(()),
            ));
            assert_send(&cdn.download_voice_with_progress_async(voice, http, clock, |_, _| Ok(())));
            assert_send(&cdn.upload_async(upload, http, clock));
            assert_send(&cdn.upload_with_progress_async(upload, http, clock, |_, _| Ok(())));
            assert_send(&cdn.upload_source_with_progress_async(
                async_upload,
                http,
                clock,
                |_, _| Ok(()),
            ));
            assert_send(&cdn.upload_image_async(img, http, clock));
            assert_send(&cdn.upload_image_with_progress_async(img, http, clock, |_, _| Ok(())));
            assert_send(&cdn.upload_video_async(vid, http, clock));
            assert_send(&cdn.upload_video_with_progress_async(vid, http, clock, |_, _| Ok(())));
            assert_send(&cdn.upload_large_file_with_progress_async(
                upload,
                1,
                http,
                clock,
                |_, _| Ok(()),
            ));
            assert_send(&cdn.upload_large_file_from_source_with_progress_async(
                async_upload,
                1,
                http,
                clock,
                |_, _| Ok(()),
            ));
            assert_send(&cdn.upload_video_original_with_progress_async(
                upload,
                1,
                http,
                clock,
                |_, _| Ok(()),
            ));
            assert_send(&cdn.upload_video_original_from_source_with_progress_async(
                async_upload,
                1,
                http,
                clock,
                |_, _| Ok(()),
            ));
            assert_send(&async_upload.to_memory());
            assert_send(&download_advertised_avatar_async(
                "https://wx.qlogo.cn/a",
                http,
            ));
            assert_send(&fetch_sticker_async(sticker, http, clock, |_, _| Ok(())));
            assert_send(&fetch_sticker_original_async(
                "http://vweixinf.tc.qq.com/x",
                "0123456789abcdef0123456789abcdef",
                http,
                |_, _| Ok(()),
            ));
            assert_send(&fetch_link_thumbnail_async(
                "https://example.invalid/a.png",
                http,
                |_, _| Ok(()),
            ));
            assert_send(&fetch_tp_media_async(tp, http, clock, |_, _| Ok(())));
            assert_send(&fetch_tp_media_to_async(
                tp,
                http,
                clock,
                |_, _| Ok(()),
                sink,
            ));
            assert_send(&fetch_channels_video_async(channels, 1024, http, |_, _| {
                Ok(())
            }));
        }
        let _ = check_all;
    }
}
