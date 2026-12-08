//! Bounded SNS normal-domain CDN media upload framing, RSA key wrapping,
//! chunked plaintext/ECB payload encoding, response verification, and async
//! `StreamTransport` upload driver.
//!
//! All wire shapes follow the confirmed 25-byte `0xAB` header + u32BE-prefixed
//! KV layout and `k - 12` RSA PKCS#1 v1.5 key wrapping. No proprietary public
//! keys, credentials, or fallback-to-plaintext behaviors are bundled here.
use crate::{
    crypto,
    media::CdnConfig,
    transport::{AsyncByteStream, Clock, ReadOutcome, StreamTransport, TransportError},
};
use anyhow::{ensure, Result};
use std::{
    fmt,
    sync::atomic::{AtomicU32, Ordering},
    time::Duration,
};
use zeroize::Zeroize;

/// Fixed SNS CDN frame header size in bytes (including leading `0xAB` magic).
pub const SNS_CDN_HEADER_BYTES: usize = 25;
/// Maximum raw file bytes read per upload chunk (256 KiB).
pub const SNS_CDN_CHUNK_BYTES: usize = 256 * 1024;
/// AES-128 block size for the conditional ECB upload branch.
pub const SNS_CDN_AES_BLOCK_BYTES: usize = 16;
const MAX_SNS_UPLOAD_BYTES: usize = 64 * 1024 * 1024;
const MAX_SNS_KV_HEADER_BYTES: usize = 4 * 1024 * 1024;
const MAX_SNS_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
const MAX_SNS_FRAME_BYTES: usize = MAX_SNS_UPLOAD_BYTES + MAX_SNS_KV_HEADER_BYTES;
const MAX_SNS_KV_FIELDS: usize = 256;
const MAX_SNS_THUMB_BYTES: usize = 2 * 1024 * 1024;
const MAX_SNS_URL_BYTES: usize = 2048;
const MAX_SNS_RESPONSE_FRAMES: usize = 8192;

/// Compute the SNS CDN frame header selector (`cmdid`) for an `app_protocol = 3` upload.
pub const fn sns_upload_header_selector(app_type: u32, file_type: u32) -> u16 {
    let sns_scene = app_type == 262 || (app_type >= 100 && app_type < 200);
    let primary_sns_type = matches!(
        file_type,
        20201 | 20202 | 20203 | 20204 | 20205 | 20210 | 20401..=20405
    );
    if sns_scene && primary_sns_type {
        10002
    } else {
        10003
    }
}

/// Structured non-sensitive diagnostic category returned by [`upload_sns_media_async`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnsUploadError {
    /// Unable to open a TCP connection to any configured endpoint.
    ConnectFailed,
    /// Upload write or response read timed out.
    Timeout,
    /// Remote peer closed the stream before completion.
    StreamClosed,
    /// Server returned a non-zero `retcode` in an upload response frame.
    ServerRejected(i32),
    /// Server requested retry, overload backoff, or CDN route refresh.
    ControlSignal,
    /// Response header or KV body failed structural validation.
    InvalidResponse,
    /// Server did not confirm upload completion within bounded response frames.
    Incomplete,
}

impl SnsUploadError {
    /// Non-sensitive numeric code suitable for user diagnostic messages.
    pub const fn diagnostic_code(self) -> i32 {
        match self {
            Self::ServerRejected(code) => code,
            Self::ConnectFailed => -10001,
            Self::Timeout => -10002,
            Self::StreamClosed => -10003,
            Self::ControlSignal => -10004,
            Self::InvalidResponse => -10005,
            Self::Incomplete => -10006,
        }
    }
}

impl fmt::Display for SnsUploadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ConnectFailed => f.write_str("SNS CDN connection failed"),
            Self::Timeout => f.write_str("SNS CDN upload timed out"),
            Self::StreamClosed => f.write_str("SNS CDN stream closed"),
            Self::ServerRejected(code) => write!(f, "SNS CDN upload rejected with retcode {code}"),
            Self::ControlSignal => {
                f.write_str("SNS CDN upload interrupted by server control signal")
            }
            Self::InvalidResponse => f.write_str("Invalid SNS CDN upload response"),
            Self::Incomplete => f.write_str("SNS CDN upload did not complete"),
        }
    }
}

impl std::error::Error for SnsUploadError {}

/// Validated 25-byte SNS CDN framing header (`0xAB` magic, mixed endianness).
/// Deliberately omits `Debug` so account `weixinnum` is not logged implicitly.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct SnsCdnHeader {
    selector: u16,
    weixinnum: u32,
    reserved: [u8; 10],
    body_len: u32,
}

impl SnsCdnHeader {
    /// Construct a zero-reserved SNS CDN header with bounded body length.
    pub fn new(selector: u16, weixinnum: u32, body_len: usize) -> Result<Self> {
        ensure!(
            body_len <= MAX_SNS_FRAME_BYTES - SNS_CDN_HEADER_BYTES
                && u32::try_from(SNS_CDN_HEADER_BYTES + body_len).is_ok(),
            "SNS CDN frame exceeds local budget"
        );
        Ok(Self {
            selector,
            weixinnum,
            reserved: [0; 10],
            body_len: body_len as u32,
        })
    }

    /// Decode one exact 25-byte header without assuming its body has arrived.
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        ensure!(
            bytes.len() == SNS_CDN_HEADER_BYTES,
            "Invalid SNS CDN header length"
        );
        ensure!(bytes[0] == 0xab, "Invalid SNS CDN header magic");
        let total = u32::from_be_bytes(bytes[1..5].try_into().unwrap()) as usize;
        let selector = u16::from_be_bytes(bytes[5..7].try_into().unwrap());
        let weixinnum = u32::from_le_bytes(bytes[7..11].try_into().unwrap());
        let body_len = u32::from_be_bytes(bytes[21..25].try_into().unwrap()) as usize;
        let mut header = Self::new(selector, weixinnum, body_len)?;
        ensure!(total == header.frame_len(), "SNS CDN frame length mismatch");
        header.reserved.copy_from_slice(&bytes[11..21]);
        Ok(header)
    }

    /// Encode this 25-byte header.
    pub fn encode(self) -> [u8; SNS_CDN_HEADER_BYTES] {
        let mut out = [0u8; SNS_CDN_HEADER_BYTES];
        out[0] = 0xab;
        out[1..5].copy_from_slice(&(self.frame_len() as u32).to_be_bytes());
        out[5..7].copy_from_slice(&self.selector.to_be_bytes());
        out[7..11].copy_from_slice(&self.weixinnum.to_le_bytes());
        out[11..21].copy_from_slice(&self.reserved);
        out[21..25].copy_from_slice(&self.body_len.to_be_bytes());
        out
    }

    /// Encode a complete bounded frame (`header || body`).
    pub fn encode_frame(self, body: &[u8]) -> Result<Vec<u8>> {
        ensure!(body.len() == self.body_len(), "SNS CDN body size mismatch");
        let mut out = Vec::with_capacity(self.frame_len());
        out.extend_from_slice(&self.encode());
        out.extend_from_slice(body);
        Ok(out)
    }

    /// Header selector (`u16` big-endian at offset 5).
    pub const fn selector(self) -> u16 {
        self.selector
    }

    /// Little-endian account `weixinnum` at offset 7.
    pub const fn weixinnum(self) -> u32 {
        self.weixinnum
    }

    /// Reserved 10 bytes at offset 11.
    pub const fn reserved(&self) -> &[u8; 10] {
        &self.reserved
    }

    /// Declared body length in bytes.
    pub const fn body_len(self) -> usize {
        self.body_len as usize
    }

    /// Total frame length including the 25-byte header.
    pub const fn frame_len(self) -> usize {
        SNS_CDN_HEADER_BYTES + self.body_len()
    }
}

/// One ordered key/value entry inside an SNS CDN body.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct SnsCdnKvEntry<'a> {
    /// Raw key bytes.
    pub key: &'a [u8],
    /// Raw value bytes.
    pub value: &'a [u8],
}

/// Decoded ordered SNS CDN key/value body.
pub struct SnsCdnKvBody<'a> {
    entries: Vec<SnsCdnKvEntry<'a>>,
}

impl<'a> SnsCdnKvBody<'a> {
    /// Decode repeated `u32BE(klen) || key || u32BE(vlen) || val` entries.
    pub fn decode(mut bytes: &'a [u8]) -> Result<Self> {
        ensure!(
            bytes.len() <= MAX_SNS_KV_HEADER_BYTES,
            "SNS CDN KV body exceeds local budget"
        );
        let mut entries = Vec::new();
        while !bytes.is_empty() {
            ensure!(entries.len() < MAX_SNS_KV_FIELDS, "Too many SNS CDN KVs");
            let key_len = take_u32_be(&mut bytes)?;
            let key = take_slice(&mut bytes, key_len)?;
            let val_len = take_u32_be(&mut bytes)?;
            let value = take_slice(&mut bytes, val_len)?;
            entries.push(SnsCdnKvEntry { key, value });
        }
        Ok(Self { entries })
    }

    /// Access all decoded entries in wire order.
    pub fn entries(&self) -> &[SnsCdnKvEntry<'a>] {
        &self.entries
    }

    /// Return the unique value for `key`, rejecting duplicate semantic keys.
    pub fn unique_value(&self, key: &[u8]) -> Result<Option<&'a [u8]>> {
        let mut found = None;
        for entry in &self.entries {
            if entry.key == key {
                ensure!(found.is_none(), "Duplicate SNS CDN KV key");
                found = Some(entry.value);
            }
        }
        Ok(found)
    }

    /// Parse a canonical signed 32-bit decimal field.
    pub fn unique_i32(&self, key: &[u8]) -> Result<Option<i32>> {
        self.unique_value(key)?.map(parse_canonical_i32).transpose()
    }

    /// Parse a canonical unsigned 64-bit decimal field.
    pub fn unique_u64(&self, key: &[u8]) -> Result<Option<u64>> {
        self.unique_value(key)?.map(parse_canonical_u64).transpose()
    }
}

/// Encode ordered SNS CDN key/value entries (`u32BE` lengths).
pub fn encode_sns_kv(entries: &[SnsCdnKvEntry<'_>]) -> Result<Vec<u8>> {
    ensure!(entries.len() <= MAX_SNS_KV_FIELDS, "Too many SNS CDN KVs");
    let mut total = 0usize;
    for entry in entries {
        for part in [4, entry.key.len(), 4, entry.value.len()] {
            total = total
                .checked_add(part)
                .filter(|&v| v <= MAX_SNS_KV_HEADER_BYTES)
                .ok_or_else(|| anyhow::anyhow!("SNS CDN KV body exceeds local budget"))?;
        }
    }
    let mut out = Vec::with_capacity(total);
    for entry in entries {
        out.extend_from_slice(&(entry.key.len() as u32).to_be_bytes());
        out.extend_from_slice(entry.key);
        out.extend_from_slice(&(entry.value.len() as u32).to_be_bytes());
        out.extend_from_slice(entry.value);
    }
    Ok(out)
}

fn take_slice<'a>(bytes: &mut &'a [u8], len: usize) -> Result<&'a [u8]> {
    ensure!(len <= bytes.len(), "Truncated SNS CDN KV entry");
    let (head, tail) = bytes.split_at(len);
    *bytes = tail;
    Ok(head)
}

fn take_u32_be(bytes: &mut &[u8]) -> Result<usize> {
    Ok(u32::from_be_bytes(take_slice(bytes, 4)?.try_into().unwrap()) as usize)
}

fn parse_canonical_i32(bytes: &[u8]) -> Result<i32> {
    ensure!(
        !bytes.is_empty() && bytes.len() <= 11,
        "Invalid SNS CDN i32"
    );
    let text = std::str::from_utf8(bytes)?;
    let value: i32 = text.parse()?;
    ensure!(value.to_string() == text, "Non-canonical SNS CDN i32");
    Ok(value)
}

fn parse_canonical_u64(bytes: &[u8]) -> Result<u64> {
    ensure!(
        !bytes.is_empty() && bytes.len() <= 20,
        "Invalid SNS CDN u64"
    );
    let text = std::str::from_utf8(bytes)?;
    let value: u64 = text.parse()?;
    ensure!(value.to_string() == text, "Non-canonical SNS CDN u64");
    Ok(value)
}

/// Caller-supplied RSA public key parameters used to wrap the per-upload 16-byte key.
#[derive(Clone)]
pub struct SnsCdnRsaPublicKey {
    /// Server key version string sent in `rsaver` (for example `"1"`).
    pub version: String,
    /// Big-endian RSA modulus bytes without leading zero padding (128..=512 bytes).
    pub modulus_be: Vec<u8>,
    /// Big-endian RSA public exponent bytes (for example `[0x01, 0x00, 0x01]`).
    pub exponent_be: Vec<u8>,
}

impl fmt::Debug for SnsCdnRsaPublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SnsCdnRsaPublicKey")
            .field("version", &self.version)
            .field("modulus_bytes", &self.modulus_be.len())
            .finish()
    }
}

impl SnsCdnRsaPublicKey {
    /// Load the bundled `rsaver = "1"` SNS CDN RSA public key profile.
    pub fn default_sns_v1() -> Result<Self> {
        let doc: serde_json::Value =
            serde_json::from_str(include_str!("../fixtures/sns-cdn-public-keys.json"))?;
        let profile = doc["profiles"]
            .as_array()
            .and_then(|arr| arr.iter().find(|p| p["version"].as_str() == Some("1")))
            .ok_or_else(|| anyhow::anyhow!("Missing default SNS CDN RSA v1 profile"))?;
        let modulus_hex = profile["modulusHex"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("Missing SNS CDN RSA modulus"))?;
        let exponent_hex = profile["exponentHex"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("Missing SNS CDN RSA exponent"))?;
        let key = Self {
            version: "1".to_string(),
            modulus_be: hex::decode(modulus_hex)?,
            exponent_be: hex::decode(exponent_hex)?,
        };
        key.validate()?;
        Ok(key)
    }

    /// Validate key version and modulus/exponent geometry.
    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.version.is_empty()
                && self.version.len() <= 32
                && self
                    .version
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-'),
            "Invalid SNS CDN RSA version"
        );
        ensure!(
            (128..=512).contains(&self.modulus_be.len()) && self.modulus_be[0] != 0,
            "Invalid SNS CDN RSA modulus"
        );
        ensure!(
            !self.exponent_be.is_empty() && self.exponent_be.len() <= 8 && self.exponent_be[0] != 0,
            "Invalid SNS CDN RSA exponent"
        );
        Ok(())
    }
}

/// Per-intent 16-byte binary upload key and its PKCS#1 v1.5 RSA wrapping.
/// Zeroizes key bytes on drop and omits `Debug`/`Clone`.
pub struct SnsCdnUploadKey {
    key: [u8; 16],
    rsa_value: Vec<u8>,
}

impl Drop for SnsCdnUploadKey {
    fn drop(&mut self) {
        self.key.zeroize();
        self.rsa_value.zeroize();
    }
}

impl SnsCdnUploadKey {
    /// Generate 16 fresh random bytes and wrap them with `rsa` using `k - 12` chunking.
    pub fn generate(rsa: &SnsCdnRsaPublicKey) -> Result<Self> {
        rsa.validate()?;
        let key = crypto::random::<16>()?;
        let rsa_value = sns_rsa_wrap(&key, rsa)?;
        Ok(Self { key, rsa_value })
    }

    /// Binary 16-byte upload key (used only when `SnsCdnFileMode::Aes128Ecb` is selected).
    pub const fn key_bytes(&self) -> &[u8; 16] {
        &self.key
    }

    /// RSA-wrapped key bytes sent in the `rsavalue` KV field.
    pub fn rsa_value(&self) -> &[u8] {
        &self.rsa_value
    }
}

/// Partition `plaintext` into `modulus_bytes - 12` chunks and encrypt each block
/// with RSA PKCS#1 v1.5 encryption (type 2).
pub fn sns_rsa_wrap(plaintext: &[u8], rsa: &SnsCdnRsaPublicKey) -> Result<Vec<u8>> {
    rsa.validate()?;
    ensure!(
        !plaintext.is_empty() && plaintext.len() <= 4096,
        "SNS RSA input exceeds budget"
    );
    let modulus_bytes = rsa.modulus_be.len();
    let chunk_size = modulus_bytes - 12;
    let blocks = plaintext.len().div_ceil(chunk_size);
    let mut out = Vec::with_capacity(blocks * modulus_bytes);
    for chunk in plaintext.chunks(chunk_size) {
        let encrypted =
            super::upload_crypto::rsa_pkcs1_v15_encrypt(&rsa.modulus_be, &rsa.exponent_be, chunk)?;
        ensure!(
            encrypted.len() == modulus_bytes,
            "SNS RSA ciphertext width mismatch"
        );
        out.extend_from_slice(&encrypted);
    }
    Ok(out)
}

/// Explicit file payload encoding mode selected by the host for one upload task.
/// Never falls back from `Aes128Ecb` to `Plaintext` on error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnsCdnFileMode {
    /// Send raw file bytes in 256 KiB chunks without per-file AES-ECB wrapping.
    Plaintext,
    /// Encrypt 256 KiB aligned chunks with AES-128-ECB and one final PKCS#7 block.
    Aes128Ecb,
}

/// Compute the declared `totalsize` for `raw_bytes` under the selected file mode.
pub fn sns_declared_upload_bytes(raw_bytes: u64, mode: SnsCdnFileMode) -> Result<u64> {
    ensure!(raw_bytes != 0, "Empty SNS upload payload");
    match mode {
        SnsCdnFileMode::Plaintext => Ok(raw_bytes),
        SnsCdnFileMode::Aes128Ecb => (raw_bytes & !15)
            .checked_add(SNS_CDN_AES_BLOCK_BYTES as u64)
            .ok_or_else(|| anyhow::anyhow!("SNS declared upload length overflow")),
    }
}

/// Decoded SNS CDN upload response KV view.
pub struct SnsCdnUploadResponse<'a> {
    fields: SnsCdnKvBody<'a>,
    retcode: i32,
    received: Option<u64>,
    file_url: Option<&'a [u8]>,
    thumb_url: Option<&'a [u8]>,
    ext_md5: Option<&'a [u8]>,
    biz_rsp_payload: Option<&'a [u8]>,
    control_pending: bool,
}

impl<'a> SnsCdnUploadResponse<'a> {
    /// Decode one complete SNS CDN response KV body, requiring explicit `retcode`.
    pub fn decode(body: &'a [u8]) -> Result<Self> {
        let fields = SnsCdnKvBody::decode(body)?;
        let retcode = fields
            .unique_i32(b"retcode")?
            .ok_or_else(|| anyhow::anyhow!("Missing SNS upload retcode"))?;
        let received = fields.unique_u64(b"recvlen")?;
        let file_url = fields.unique_value(b"fileurl")?;
        let thumb_url = fields.unique_value(b"thumburl")?;
        let ext_md5 = fields.unique_value(b"extmd5")?;
        let biz_rsp_payload = fields.unique_value(b"biz_rsp_payload")?;
        let mut control_pending = false;
        for key in [b"isretry".as_slice(), b"isoverload", b"isgetcdn"] {
            control_pending |= fields.unique_i32(key)?.is_some_and(|v| v != 0);
        }
        Ok(Self {
            fields,
            retcode,
            received,
            file_url,
            thumb_url,
            ext_md5,
            biz_rsp_payload,
            control_pending,
        })
    }

    /// Explicit server status code (`retcode`).
    pub const fn return_code(&self) -> i32 {
        self.retcode
    }

    /// Server acknowledged byte offset (`recvlen`).
    pub const fn received_bytes(&self) -> Option<u64> {
        self.received
    }

    /// Returned primary media URL bytes, if present.
    pub const fn file_url(&self) -> Option<&'a [u8]> {
        self.file_url
    }

    /// Returned thumbnail/poster URL bytes, if present.
    pub const fn thumbnail_url(&self) -> Option<&'a [u8]> {
        self.thumb_url
    }

    /// Whether the server signaled retry, overload, or CDN reroute control.
    pub const fn control_pending(&self) -> bool {
        self.control_pending
    }

    /// All decoded KV entries in wire order.
    pub const fn fields(&self) -> &SnsCdnKvBody<'a> {
        &self.fields
    }

    /// Check the structural upload completion criteria against `declared_total`.
    pub fn completion_hint(&self, declared_total: u64, thumbnail_required: bool) -> Result<bool> {
        ensure!(declared_total != 0, "Empty SNS declared upload total");
        Ok(self.retcode == 0
            && !self.control_pending
            && self.received == Some(declared_total)
            && self.file_url.is_some_and(|v| !v.is_empty())
            && (!thumbnail_required || self.thumb_url.is_some_and(|v| !v.is_empty())))
    }
}

/// Complete host-prepared SNS CDN upload request for one image or video asset.
#[derive(Clone)]
pub struct SnsUploadRequest {
    /// Unique task identifier for this upload intent.
    pub task_id: String,
    /// Routing/upload file type (e.g. `20201` for ordinary Moments image).
    pub file_type: u32,
    /// Upload scene/app type (e.g. `116` or `101`).
    pub app_type: u32,
    /// 16-bit SNS CDN frame header selector.
    pub header_selector: u16,
    /// Explicit file transfer mode (`Plaintext` or `Aes128Ecb`).
    pub file_mode: SnsCdnFileMode,
    /// Current RSA public key used to wrap the per-upload 16-byte binary key.
    pub rsa_key: SnsCdnRsaPublicKey,
    /// Primary prepared file bytes (JPEG or MP4).
    pub data: Vec<u8>,
    /// Optional thumbnail or video poster JPEG bytes.
    pub thumb_data: Option<Vec<u8>>,
    /// Optional thumbnail file type when `thumb_data` is provided.
    pub thumb_file_type: Option<u32>,
    /// Optional advertised `(width, height)` in pixels.
    pub image_dimensions: Option<(u32, u32)>,
    /// Optional `wxmsgsignature` string; omitted on wire when `None` or empty.
    pub wx_msg_signature: Option<String>,
    /// End-to-end per-request timeout.
    pub timeout: Duration,
}

/// Verified upload receipt returned by [`upload_sns_media_async`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnsUploadReceipt {
    /// Validated primary uploaded URL.
    pub file_url: String,
    /// Validated thumbnail/poster URL, when returned.
    pub thumb_url: Option<String>,
    /// Highest server-acknowledged `recvlen` (up to `declared_total`).
    pub received_bytes: u64,
    /// Optional `extmd5` reported by the CDN.
    pub ext_md5: Option<String>,
    /// Optional opaque `biz_rsp_payload` reported by the CDN.
    pub biz_rsp_payload: Option<Vec<u8>>,
}

fn validate_request(req: &SnsUploadRequest) -> Result<()> {
    ensure!(
        !req.task_id.is_empty()
            && req.task_id.len() <= 128
            && req
                .task_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-.:".contains(&b)),
        "Invalid SNS upload task ID"
    );
    ensure!(req.file_type != 0, "Missing SNS upload file type");
    ensure!(
        !req.data.is_empty() && req.data.len() <= MAX_SNS_UPLOAD_BYTES,
        "Invalid SNS upload payload size"
    );
    if let Some(thumb) = &req.thumb_data {
        ensure!(
            !thumb.is_empty() && thumb.len() <= MAX_SNS_THUMB_BYTES,
            "Invalid SNS upload thumbnail size"
        );
    }
    if let Some((w, h)) = req.image_dimensions {
        ensure!(
            (1..=32768).contains(&w) && (1..=32768).contains(&h),
            "Invalid SNS upload image dimensions"
        );
    }
    if let Some(sig) = &req.wx_msg_signature {
        ensure!(
            sig.len() <= 4096 && !sig.bytes().any(|b| b.is_ascii_control()),
            "Invalid SNS upload signature"
        );
    }
    ensure!(
        !req.timeout.is_zero() && req.timeout <= Duration::from_secs(600),
        "Invalid SNS upload timeout"
    );
    req.rsa_key.validate()
}

fn validate_returned_locator(raw: &[u8]) -> Result<String> {
    let text = std::str::from_utf8(raw)?;
    ensure!(
        !text.is_empty()
            && text.len() <= MAX_SNS_URL_BYTES
            && text.is_ascii()
            && (text.starts_with("http://") || text.starts_with("https://"))
            && !text
                .bytes()
                .any(|b| b.is_ascii_control() || b == b' ' || b == b'\\' || b == b'#'),
        "Invalid SNS uploaded media locator"
    );
    let rest = text
        .strip_prefix("https://")
        .or_else(|| text.strip_prefix("http://"))
        .unwrap_or("");
    let authority = rest.split('/').next().unwrap_or("");
    ensure!(
        !authority.is_empty() && !authority.contains('@'),
        "Invalid SNS uploaded media locator authority"
    );
    Ok(text.to_owned())
}

fn encode_chunk_payload(
    data: &[u8],
    offset: usize,
    mode: SnsCdnFileMode,
    key: &SnsCdnUploadKey,
) -> Result<(Vec<u8>, bool)> {
    let remaining = data
        .len()
        .checked_sub(offset)
        .filter(|&r| r > 0)
        .ok_or_else(|| anyhow::anyhow!("SNS upload chunk offset out of bounds"))?;
    match mode {
        SnsCdnFileMode::Plaintext => {
            let take = remaining.min(SNS_CDN_CHUNK_BYTES);
            let is_final = take == remaining;
            Ok((data[offset..offset + take].to_vec(), is_final))
        }
        SnsCdnFileMode::Aes128Ecb => {
            ensure!(
                offset.is_multiple_of(SNS_CDN_AES_BLOCK_BYTES),
                "Unaligned SNS ECB chunk offset"
            );
            let mut take = remaining.min(SNS_CDN_CHUNK_BYTES);
            let is_final = take == remaining;
            if !is_final {
                take -= take % SNS_CDN_AES_BLOCK_BYTES;
                ensure!(take > 0, "SNS ECB chunk makes no progress");
                let encrypted = super::upload_crypto::aes_128_ecb_encrypt_no_pad(
                    key.key_bytes(),
                    &data[offset..offset + take],
                )?;
                Ok((encrypted.to_vec(), false))
            } else {
                let encrypted = super::upload_crypto::aes_128_ecb_encrypt(
                    key.key_bytes(),
                    &data[offset..offset + take],
                )?;
                Ok((encrypted, true))
            }
        }
    }
}

fn adler32_zero(bytes: &[u8]) -> u32 {
    const MOD: u32 = 65521;
    let mut s1: u32 = 0;
    let mut s2: u32 = 0;
    for chunk in bytes.chunks(5552) {
        for &b in chunk {
            s1 += u32::from(b);
            s2 += s1;
        }
        s1 %= MOD;
        s2 %= MOD;
    }
    (s2 << 16) | s1
}

fn next_sns_seq() -> u32 {
    static SNS_CDN_SEQ: AtomicU32 = AtomicU32::new(0);
    loop {
        let next = SNS_CDN_SEQ.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
        if next != 0 {
            return next;
        }
    }
}

fn map_stream_error(err: anyhow::Error) -> anyhow::Error {
    if err.is::<SnsUploadError>() {
        return err;
    }
    match err.downcast_ref::<TransportError>().copied() {
        Some(TransportError::Timeout) => SnsUploadError::Timeout.into(),
        Some(TransportError::Interrupted) => SnsUploadError::StreamClosed.into(),
        _ => err,
    }
}

fn remaining_deadline(clock: &dyn Clock, deadline_ms: u64) -> Result<Duration> {
    let now = clock.monotonic_ms();
    if now >= deadline_ms {
        return Err(SnsUploadError::Timeout.into());
    }
    Ok(Duration::from_millis(deadline_ms - now))
}

async fn read_exact_bounded(
    stream: &mut dyn AsyncByteStream,
    buf: &mut [u8],
    clock: &dyn Clock,
    deadline_ms: u64,
) -> Result<()> {
    let mut filled = 0usize;
    while filled < buf.len() {
        let timeout = remaining_deadline(clock, deadline_ms)?;
        match stream
            .read(&mut buf[filled..], timeout)
            .await
            .map_err(map_stream_error)?
        {
            ReadOutcome::Bytes(0) | ReadOutcome::Eof => {
                return Err(SnsUploadError::StreamClosed.into());
            }
            ReadOutcome::Bytes(n) => {
                ensure!(filled + n <= buf.len(), SnsUploadError::InvalidResponse);
                filled += n;
            }
            ReadOutcome::TimedOut => return Err(SnsUploadError::Timeout.into()),
        }
    }
    Ok(())
}

fn kv<'a>(key: &'static [u8], value: &'a [u8]) -> SnsCdnKvEntry<'a> {
    SnsCdnKvEntry { key, value }
}

fn upload_header(
    config: &CdnConfig,
    request: &SnsUploadRequest,
    upload_key: &SnsCdnUploadKey,
    uin32: u32,
    declared_u32: u32,
) -> Result<Vec<u8>> {
    let mut task_id_bytes = crypto::random::<8>()?;
    let numeric_task_id = u64::from_le_bytes(task_id_bytes).max(1);
    task_id_bytes.zeroize();

    let seq = next_sns_seq();
    let raw_file_md5 = hex::encode(crypto::md5(&request.data));
    let file_crc = adler32_zero(&request.data);

    let ver_s = config.version.to_string();
    let uin_s = config.uin.to_string();
    let seq_s = seq.to_string();
    let client_ver_s = config.client_version.to_string();
    let filetype_s = request.file_type.to_string();
    let taskid_s = numeric_task_id.to_string();
    let total_s = declared_u32.to_string();
    let raw_total_s = request.data.len().to_string();
    let apptype_s = request.app_type.to_string();
    let file_crc_s = file_crc.to_string();
    let (prov_s, city_s, isp_s) = match config.location {
        Some(loc) => (
            loc.province.to_string(),
            loc.city.to_string(),
            loc.isp.to_string(),
        ),
        None => ("0".into(), "0".into(), "0".into()),
    };

    let mut thumb_wire: Vec<u8> = Vec::new();
    let mut thumb_total_s = String::new();
    let mut thumb_raw_s = String::new();
    let mut thumb_md5_s = String::new();
    let mut thumb_crc_s = String::new();
    let mut thumb_ft_s = String::new();
    if let Some(thumb) = &request.thumb_data {
        thumb_raw_s = thumb.len().to_string();
        thumb_md5_s = hex::encode(crypto::md5(thumb));
        thumb_wire = match request.file_mode {
            SnsCdnFileMode::Plaintext => thumb.clone(),
            SnsCdnFileMode::Aes128Ecb => {
                super::upload_crypto::aes_128_ecb_encrypt(upload_key.key_bytes(), thumb)?
            }
        };
        thumb_total_s = thumb_wire.len().to_string();
        thumb_crc_s = adler32_zero(&thumb_wire).to_string();
        if let Some(ft) = request.thumb_file_type {
            thumb_ft_s = ft.to_string();
        }
    }

    let mut width_s = String::new();
    let mut height_s = String::new();
    if let Some((w, h)) = request.image_dimensions {
        width_s = w.to_string();
        height_s = h.to_string();
    }

    let has_thumb_val: &[u8] = if request.thumb_data.is_some() {
        b"1"
    } else {
        b"0"
    };

    let mut entries: Vec<SnsCdnKvEntry<'_>> = Vec::with_capacity(48);
    // PacketCtor (0x04f81554)
    entries.extend([
        kv(b"ver", ver_s.as_bytes()),
        kv(b"weixinnum", uin_s.as_bytes()),
        kv(b"province", prov_s.as_bytes()),
        kv(b"city", city_s.as_bytes()),
        kv(b"isp", isp_s.as_bytes()),
        kv(b"seq", seq_s.as_bytes()),
        kv(b"clientversion", client_ver_s.as_bytes()),
        kv(b"clientostype", config.client_os_type.as_bytes()),
        kv(b"authkey", &config.auth_key),
        kv(b"nettype", b"1"),
        kv(b"acceptdupack", b"1"),
    ]);
    // PackCommonHeader (0x05021a14)
    entries.extend([
        kv(b"rsaver", request.rsa_key.version.as_bytes()),
        kv(b"rsavalue", upload_key.rsa_value()),
    ]);
    if let Some(sig) = request
        .wx_msg_signature
        .as_deref()
        .filter(|s| !s.is_empty())
    {
        entries.push(kv(b"wxmsgsignature", sig.as_bytes()));
    }
    entries.extend([
        kv(b"filetype", filetype_s.as_bytes()),
        kv(b"wxchattype", b"0"),
        kv(b"taskid", taskid_s.as_bytes()),
        kv(b"totalsize", total_s.as_bytes()),
        kv(b"rawtotalsize", raw_total_s.as_bytes()),
        kv(b"lastretcode", b"0"),
        kv(b"cli-quic-flag", b"0"),
        kv(b"hasthumb", has_thumb_val),
        kv(b"touser", b""),
        kv(b"compresstype", b"0"),
        kv(b"enablehit", b"1"),
        kv(b"existancecheck", b"0"),
        kv(b"apptype", apptype_s.as_bytes()),
        kv(b"filekey", request.task_id.as_bytes()),
        kv(b"offset", b"0"),
    ]);
    // PackThumbHeader (0x05022f90)
    if request.thumb_data.is_some() {
        entries.push(kv(b"thumbtotalsize", thumb_total_s.as_bytes()));
        entries.push(kv(b"rawthumbsize", thumb_raw_s.as_bytes()));
        entries.push(kv(b"rawthumbmd5", thumb_md5_s.as_bytes()));
        if request.thumb_file_type.is_some() {
            entries.push(kv(b"thumbfiletype", thumb_ft_s.as_bytes()));
        }
        let crc_key: &[u8] = match request.file_mode {
            SnsCdnFileMode::Plaintext => b"thumbcrc",
            SnsCdnFileMode::Aes128Ecb => b"encthumbcrc",
        };
        entries.push(kv(crc_key, thumb_crc_s.as_bytes()));
        entries.push(kv(b"thumbdata", &thumb_wire));
    }
    // PackImageHeader (0x050236a8)
    if request.image_dimensions.is_some() {
        entries.push(kv(b"imgheight", height_s.as_bytes()));
        entries.push(kv(b"imgwidth", width_s.as_bytes()));
    }
    // PackVideoHeader (0x05023d9c)
    entries.extend([
        kv(b"largesvideo", b"0"),
        kv(b"sourceflag", b"0"),
        kv(b"advideoflag", b"0"),
    ]);
    // PackDataHeader (0x05024350) metadata
    entries.extend([
        kv(b"filemd5", raw_file_md5.as_bytes()),
        kv(b"rawfilemd5", raw_file_md5.as_bytes()),
        kv(b"filecrc", file_crc_s.as_bytes()),
    ]);
    // PackFormatHeader (0x05024634)
    entries.extend([
        kv(b"file_format", b"0"),
        kv(b"mid_format", b"0"),
        kv(b"setofpicformat", b""),
    ]);

    frame_upload_header(&entries, request.header_selector, uin32, declared_u32)
}

fn frame_upload_header(
    entries: &[SnsCdnKvEntry<'_>],
    selector: u16,
    uin32: u32,
    declared_u32: u32,
) -> Result<Vec<u8>> {
    let mut kv_prefix = encode_sns_kv(entries)?;
    // Streamed "filedata" KV entry MUST be last so raw/encrypted file chunks immediately follow.
    kv_prefix.extend_from_slice(&(8u32).to_be_bytes());
    kv_prefix.extend_from_slice(b"filedata");
    kv_prefix.extend_from_slice(&declared_u32.to_be_bytes());
    ensure!(
        kv_prefix.len() <= MAX_SNS_KV_HEADER_BYTES,
        "SNS CDN KV header exceeds local budget"
    );

    let total_body_len = kv_prefix
        .len()
        .checked_add(declared_u32 as usize)
        .ok_or_else(|| anyhow::anyhow!("SNS CDN body size overflow"))?;
    let header = SnsCdnHeader::new(selector, uin32, total_body_len)?;
    let mut header_and_kv = Vec::with_capacity(SNS_CDN_HEADER_BYTES + kv_prefix.len());
    header_and_kv.extend_from_slice(&header.encode());
    header_and_kv.extend_from_slice(&kv_prefix);

    Ok(header_and_kv)
}

async fn read_upload_receipt(
    stream: &mut dyn AsyncByteStream,
    clock: &dyn Clock,
    deadline_ms: u64,
    declared_total: u64,
    thumb_required: bool,
) -> Result<SnsUploadReceipt> {
    let mut max_received: u64 = 0;
    let mut file_url: Option<String> = None;
    let mut thumb_url: Option<String> = None;
    let mut ext_md5: Option<String> = None;
    let mut biz_rsp_payload: Option<Vec<u8>> = None;

    for _ in 0..MAX_SNS_RESPONSE_FRAMES {
        let mut reply_hdr_bytes = [0u8; SNS_CDN_HEADER_BYTES];
        read_exact_bounded(stream, &mut reply_hdr_bytes, clock, deadline_ms).await?;
        let reply_hdr = SnsCdnHeader::decode(&reply_hdr_bytes)
            .map_err(|e| e.context(SnsUploadError::InvalidResponse))?;
        ensure!(
            reply_hdr.body_len() <= MAX_SNS_RESPONSE_BYTES,
            SnsUploadError::InvalidResponse
        );
        let mut reply_body = vec![0u8; reply_hdr.body_len()];
        if !reply_body.is_empty() {
            read_exact_bounded(stream, &mut reply_body, clock, deadline_ms).await?;
        }

        let response = SnsCdnUploadResponse::decode(&reply_body)
            .map_err(|e| e.context(SnsUploadError::InvalidResponse))?;
        if response.return_code() != 0 {
            let code = response.return_code();
            return Err(anyhow::Error::from(crate::ServiceRejected::new(
                crate::Service::CdnUpload,
                code,
            ))
            .context(SnsUploadError::ServerRejected(code)));
        }
        if response.control_pending() {
            return Err(SnsUploadError::ControlSignal.into());
        }
        if let Some(received) = response.received_bytes() {
            ensure!(received <= declared_total, SnsUploadError::InvalidResponse);
            max_received = max_received.max(received);
        }
        if let Some(raw_url) = response.file_url().filter(|v| !v.is_empty()) {
            file_url = Some(
                validate_returned_locator(raw_url)
                    .map_err(|e| e.context(SnsUploadError::InvalidResponse))?,
            );
        }
        if let Some(raw_thumb) = response.thumbnail_url().filter(|v| !v.is_empty()) {
            thumb_url = Some(
                validate_returned_locator(raw_thumb)
                    .map_err(|e| e.context(SnsUploadError::InvalidResponse))?,
            );
        }
        if let Some(raw_md5) = response.ext_md5.filter(|v| !v.is_empty()) {
            ext_md5 = Some(
                std::str::from_utf8(raw_md5)
                    .map(str::to_owned)
                    .map_err(|e| anyhow::Error::from(e).context(SnsUploadError::InvalidResponse))?,
            );
        }
        if let Some(payload) = response.biz_rsp_payload.filter(|v| !v.is_empty()) {
            biz_rsp_payload = Some(payload.to_vec());
        }

        if let Some(resolved_file_url) = file_url
            .as_ref()
            .filter(|_| !thumb_required || thumb_url.is_some())
        {
            return Ok(SnsUploadReceipt {
                file_url: resolved_file_url.clone(),
                thumb_url,
                received_bytes: if max_received > 0 {
                    max_received
                } else {
                    declared_total
                },
                ext_md5,
                biz_rsp_payload,
            });
        }
    }

    Err(SnsUploadError::Incomplete.into())
}

/// Upload one prepared image or video asset to a validated normal-domain SNS
/// CDN route using the confirmed streaming 25-byte `0xAB` frame + KV protocol.
///
/// Calls `before_chunk(offset, declared_total)` immediately before writing each
/// chunk so callers can enforce foreground, cancellation, and account leases.
/// Never falls back to plaintext on encryption errors and never retries after
/// bytes have been written.
pub async fn upload_sns_media_async(
    config: &CdnConfig,
    request: &SnsUploadRequest,
    streams: &dyn StreamTransport,
    clock: &dyn Clock,
    mut before_chunk: impl FnMut(u64, u64) -> Result<()>,
) -> Result<SnsUploadReceipt> {
    config.validate()?;
    validate_request(request)?;
    let uin32 = u32::try_from(config.uin)
        .map_err(|_| anyhow::anyhow!("SNS CDN UIN exceeds 32-bit header width"))?;
    let upload_key = SnsCdnUploadKey::generate(&request.rsa_key)?;
    let raw_total = request.data.len() as u64;
    let declared_total = sns_declared_upload_bytes(raw_total, request.file_mode)?;
    let declared_u32 = u32::try_from(declared_total)
        .map_err(|_| anyhow::anyhow!("SNS upload exceeds 32-bit field length"))?;
    let thumb_required = request.thumb_data.is_some();

    let mut stream: Option<Box<dyn AsyncByteStream>> = None;
    let mut last_connect_err = None;
    for ip in &config.server_ips {
        before_chunk(0, declared_total)?;
        match streams.connect(&ip.to_string(), 443, request.timeout).await {
            Ok(connected) => {
                stream = Some(connected);
                break;
            }
            Err(error) => {
                last_connect_err = Some(error);
            }
        }
    }
    let mut stream = match stream {
        Some(s) => s,
        None => {
            if let Some(error) = last_connect_err {
                return Err(error.context(SnsUploadError::ConnectFailed));
            }
            return Err(SnsUploadError::ConnectFailed.into());
        }
    };

    let result = async {
        let header_and_kv = upload_header(config, request, &upload_key, uin32, declared_u32)?;
        let deadline_ms = clock
            .monotonic_ms()
            .saturating_add(request.timeout.as_millis().min(u128::from(u64::MAX)) as u64);

        let mut raw_offset = 0usize;
        let mut wire_offset = 0u64;
        let mut header_written = false;

        while raw_offset < request.data.len() {
            before_chunk(wire_offset, declared_total)?;
            if !header_written {
                let write_timeout = remaining_deadline(clock, deadline_ms)?;
                stream
                    .write_all(&header_and_kv, write_timeout)
                    .await
                    .map_err(map_stream_error)?;
                header_written = true;
            }

            let (chunk_wire, is_final) =
                encode_chunk_payload(&request.data, raw_offset, request.file_mode, &upload_key)?;
            let raw_consumed = match request.file_mode {
                SnsCdnFileMode::Plaintext => chunk_wire.len(),
                SnsCdnFileMode::Aes128Ecb if is_final => request.data.len() - raw_offset,
                SnsCdnFileMode::Aes128Ecb => chunk_wire.len(),
            };

            let write_timeout = remaining_deadline(clock, deadline_ms)?;
            stream
                .write_all(&chunk_wire, write_timeout)
                .await
                .map_err(map_stream_error)?;

            raw_offset += raw_consumed;
            wire_offset += chunk_wire.len() as u64;
        }
        ensure!(wire_offset == declared_total, SnsUploadError::Incomplete);

        read_upload_receipt(
            stream.as_mut(),
            clock,
            deadline_ms,
            declared_total,
            thumb_required,
        )
        .await
    }
    .await;

    let _ = stream.close().await;
    result
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "moments_upload_tests.rs"]
mod tests;
