//! Block-aligned AES-128-ECB byte-range readers for regular WeChat CDN media
//! (`/download`, `/downloadbig`, `/downloadstorage`, `/downloadstoragev4`) and
//! Enterprise WeChat (WeCom) encrypted HTTPS media (`tp_media`).
//!
//! Each carrier encrypts the whole object with AES-128-ECB + PKCS#7 padding on
//! 16-byte blocks. Because ECB blocks decrypt independently, any plaintext byte
//! range `[start, end]` maps to the 16-byte-aligned ciphertext span
//! `(start & !15)..=(end | 15)`, with PKCS#7 unpadding applied only when the
//! span includes the final ciphertext block.
//!
//! Probing reads `[0, 64 KiB)` to capture object size, transcoding metadata
//! (`server_selected`, `rawfilemd5`, `rawfilesize`) and leading bytes, then
//! issues a single 16-byte final-block probe when `rawfilesize` is absent so
//! `HEAD` and `GET` share the exact plaintext byte length and a stable variant
//! tag. If a remote CDN rejects out-of-order ranges, [`RangeUnsupported`] lets
//! callers fall back cleanly to a complete verified download.
use super::*;
use crate::crypto::{aes_128_ecb_decrypt, aes_128_ecb_decrypt_no_pad};
use crate::favorites::is_favorite_media_expired_code;
use std::sync::atomic::{AtomicU32, Ordering};

/// Ciphertext probe prefix size (64 KiB, multiple of 16).
pub(super) const RANGE_HEAD_PROBE_BYTES: u64 = 64 * 1024;
/// Standard `/download` range slice size (64 KiB, multiple of 16).
const SMALL_RANGE_CHUNK_BYTES: u64 = 64 * 1024;
/// Large-transfer (`/downloadbig`, `> 25 MiB` video, `tp_media`) range slice size.
pub(super) const LARGE_RANGE_CHUNK_BYTES: u64 = 512 * 1024;

static RANGE_SEQUENCE: AtomicU32 = AtomicU32::new(1);

pub(super) fn next_range_sequence() -> u32 {
    loop {
        let current = RANGE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        if current != 0 {
            return current;
        }
    }
}

/// The remote CDN rejected an out-of-order byte range request, so callers
/// should fall back to downloading the complete object.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RangeUnsupported {
    reason: String,
}

impl RangeUnsupported {
    /// Create a range-unsupported marker with a short diagnostic reason.
    pub fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
        }
    }

    /// Short diagnostic explanation of why range reads could not continue.
    pub fn reason(&self) -> &str {
        &self.reason
    }

    /// Find a [`RangeUnsupported`] anywhere in an `anyhow::Error` chain.
    pub fn find(error: &anyhow::Error) -> Option<&Self> {
        error.chain().find_map(|c| c.downcast_ref::<Self>())
    }
}

impl fmt::Display for RangeUnsupported {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "media_range_unsupported: {}", self.reason)
    }
}

impl std::error::Error for RangeUnsupported {}

/// Verified plaintext geometry, variant fingerprint and leading bytes from
/// probing an AES-128-ECB CDN object before streaming byte ranges.
#[non_exhaustive]
#[derive(Clone, PartialEq, Eq)]
pub struct CdnRangeProbe {
    /// Exact plaintext byte length after PKCS#7 unpadding of the final block.
    pub total_plaintext_bytes: u64,
    /// Total ciphertext byte length reported by the CDN (positive multiple of 16).
    pub total_ciphertext_bytes: u64,
    /// Stable variant fingerprint across `HEAD` and `GET` range requests.
    pub variant_tag: String,
    /// Whether the CDN returned a server-selected transcoded video reply.
    pub server_selected: bool,
    /// Substituted CDN file type reported by the server, when present.
    pub substituted_filetype: Option<u32>,
    /// Plaintext MD5 hex digest reported by the server (`rawfilemd5`), when present.
    pub server_md5: Option<String>,
    /// Leading decrypted plaintext bytes obtained during probing (up to 64 KiB,
    /// or the whole file when smaller).
    pub head_bytes: Vec<u8>,
}

impl fmt::Debug for CdnRangeProbe {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CdnRangeProbe")
            .field("total_plaintext_bytes", &self.total_plaintext_bytes)
            .field("total_ciphertext_bytes", &self.total_ciphertext_bytes)
            .field("variant_tag", &self.variant_tag)
            .field("server_selected", &self.server_selected)
            .field("substituted_filetype", &self.substituted_filetype)
            .field("server_md5", &self.server_md5)
            .field("head_bytes_len", &self.head_bytes.len())
            .finish()
    }
}

struct MediaRangeSpec {
    path: &'static str,
    filetype: u32,
    large: bool,
    large_video: bool,
    strict_transfer: bool,
    plaintext_limit: u64,
    ciphertext_limit: u64,
    expected_ciphertext: Option<u64>,
    chunk_bytes: u64,
}

impl MediaRangeSpec {
    fn from_descriptor(descriptor: &MediaDescriptor, clock: &dyn Clock) -> Result<Self> {
        ensure!(
            !descriptor.file_id.is_empty()
                && descriptor.file_id.len() <= 8192
                && !descriptor.file_id.chars().any(char::is_control)
                && descriptor.aes_key.len() == 16,
            "Invalid download descriptor"
        );
        if let Some(expiry) = descriptor.expires_at {
            ensure!(expiry > u64::from(clock.unix_time_secs()?), "media_expired");
        }
        let large = descriptor.quality == MediaQuality::LargeFile;
        let large_video = descriptor.quality == MediaQuality::Video
            && descriptor.expected_bytes.unwrap_or(0) > MAX_CDN_TRANSFER_BYTES as u64;
        let strict_transfer = large || large_video;
        let plaintext_limit = if large {
            MAX_LARGE_FILE_BYTES as u64
        } else if large_video {
            MAX_VIDEO_DOWNLOAD_BYTES as u64
        } else if descriptor.quality == MediaQuality::Video && descriptor.expected_bytes.is_some() {
            MAX_SMALL_VIDEO_REPLY_BYTES as u64
        } else {
            MAX_CDN_TRANSFER_BYTES as u64
        };
        let ciphertext_limit = (plaintext_limit / 16 + 1) * 16;
        let expected_ciphertext = if strict_transfer {
            let expected = descriptor
                .expected_bytes
                .ok_or_else(|| anyhow::anyhow!("Large file size is required"))?;
            ensure!(
                expected > 0 && expected <= plaintext_limit,
                "Invalid large file size"
            );
            Some((expected / 16 + 1) * 16)
        } else {
            ensure!(
                descriptor
                    .expected_bytes
                    .is_none_or(|size| size <= plaintext_limit),
                "Advertised media size outside limit"
            );
            None
        };
        Ok(Self {
            path: if large { "/downloadbig" } else { "/download" },
            filetype: descriptor.quality.filetype(),
            large,
            large_video,
            strict_transfer,
            plaintext_limit,
            ciphertext_limit,
            expected_ciphertext,
            chunk_bytes: if strict_transfer {
                LARGE_RANGE_CHUNK_BYTES
            } else {
                SMALL_RANGE_CHUNK_BYTES
            },
        })
    }

    fn build_fields(
        &self,
        config: &CdnConfig,
        descriptor: &MediaDescriptor,
        sequence: u32,
        start: u64,
        end: u64,
    ) -> CdnFields {
        let mut fields = shared(config, sequence, self.filetype);
        for (k, v) in [
            ("wxautostart", 0u64),
            ("downpicformat", 1),
            ("rangestart", start),
            ("rangeend", end),
        ] {
            put(&mut fields, k, v);
        }
        fields.insert("wxmsgflag".into(), vec![]);
        fields.insert("fileid".into(), descriptor.file_id.as_bytes().to_vec());
        fields
    }
}

struct ParsedCdnMeta {
    server_selected: bool,
    substituted_filetype: Option<u32>,
    server_md5: Option<String>,
    raw_file_size: Option<u64>,
}

fn parse_media_reply_meta(
    descriptor: &MediaDescriptor,
    spec: &MediaRangeSpec,
    reply: &CdnFields,
) -> Result<ParsedCdnMeta> {
    let response_digest = reply
        .get("rawfilemd5")
        .and_then(|v| std::str::from_utf8(v).ok())
        .filter(|v| v.len() == 32 && v.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(|v| v.to_ascii_lowercase());
    let server_selected = descriptor.quality == MediaQuality::Video
        && !descriptor.strict_size
        && matches!(integer(reply, "istrans").ok(), Some(13 | 999))
        && integer(reply, "videoformat").ok() == Some(1)
        && integer(reply, "ver").ok() == Some(0);
    let mut raw_file_size = None;
    if server_selected {
        ensure!(response_digest.is_some(), "media_integrity_failed");
        validate_large_video_reply_fields(reply)?;
        if reply.contains_key("rawfilesize") {
            let size = u64::try_from(integer(reply, "rawfilesize")?)?;
            ensure!(
                size > 0 && size <= spec.plaintext_limit,
                "Invalid video response size"
            );
            raw_file_size = Some(size);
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
    let mut server_md5 = response_digest;
    if spec.large {
        validate_large_download_reply(reply, descriptor, &mut server_md5)?;
    } else if spec.large_video && !server_selected {
        validate_large_video_download_reply(reply, descriptor, &mut server_md5)?;
    }
    let substituted_filetype = reply
        .get("substituteftype")
        .and_then(|_| integer(reply, "substituteftype").ok())
        .and_then(|v| u32::try_from(v).ok())
        .filter(|&v| v != 0);
    Ok(ParsedCdnMeta {
        server_selected,
        substituted_filetype,
        server_md5,
        raw_file_size,
    })
}

pub(super) fn check_cdn_chunk_bounds(
    reply: &CdnFields,
    sequence: u32,
    expected_start: u64,
    requested_end: u64,
    ciphertext_limit: u64,
    expected_total: Option<u64>,
    strict_seq: bool,
) -> Result<(u64, &[u8])> {
    if strict_seq || reply.contains_key("seq") {
        ensure!(
            integer(reply, "seq")? == i64::from(sequence),
            "CDN download reply sequence mismatch"
        );
    }
    let start = u64::try_from(integer(reply, "rangestart")?)?;
    let end = u64::try_from(integer(reply, "rangeend")?)?;
    let total = u64::try_from(integer(reply, "totalsize")?)?;
    let data = reply
        .get("filedata")
        .ok_or_else(|| anyhow::anyhow!("Missing CDN payload"))?;
    ensure!(
        total > 0 && total.is_multiple_of(16) && total <= ciphertext_limit,
        "Invalid CDN ciphertext"
    );
    if let Some(prev) = expected_total {
        ensure!(total == prev, "CDN representation changed during transfer");
    }
    if start != expected_start {
        return Err(RangeUnsupported::new(format!(
            "CDN returned rangestart {start} for requested {expected_start}"
        ))
        .into());
    }
    ensure!(
        !data.is_empty()
            && data.len().is_multiple_of(16)
            && end <= requested_end
            && end < total
            && end == start + data.len() as u64 - 1,
        "Inconsistent CDN range response"
    );
    Ok((total, data.as_slice()))
}

pub(super) fn build_variant_tag(
    kind: &str,
    total_cipher: u64,
    total_plain: u64,
    server_selected: bool,
    substituted_filetype: Option<u32>,
    server_md5: Option<&str>,
) -> String {
    format!(
        "{kind}-{total_cipher}-{total_plain}-{}-{}-{}",
        u8::from(server_selected),
        substituted_filetype.unwrap_or(0),
        server_md5.unwrap_or("none")
    )
}

pub(super) fn decrypt_aligned_slice(
    aes_key: &[u8],
    ciphertext: &[u8],
    cipher_start: u64,
    total_cipher: u64,
    total_plain: u64,
) -> Result<zeroize::Zeroizing<Vec<u8>>> {
    let chunk_end = cipher_start
        .checked_add(ciphertext.len() as u64)
        .ok_or_else(|| anyhow::anyhow!("Invalid CDN range arithmetic"))?;
    if chunk_end == total_cipher {
        let plain = zeroize::Zeroizing::new(aes_128_ecb_decrypt(aes_key, ciphertext)?);
        ensure!(
            cipher_start + plain.len() as u64 == total_plain,
            "media_integrity_failed"
        );
        Ok(plain)
    } else {
        aes_128_ecb_decrypt_no_pad(aes_key, ciphertext)
    }
}

pub(super) fn validate_requested_range(
    start: u64,
    end_inclusive: u64,
    total_plain: u64,
) -> Result<()> {
    ensure!(
        total_plain > 0 && start <= end_inclusive && end_inclusive < total_plain,
        "Invalid media byte range"
    );
    Ok(())
}

fn check_meta_consistency(probe: &CdnRangeProbe, meta: &ParsedCdnMeta) -> Result<()> {
    ensure!(
        probe.server_selected == meta.server_selected
            && meta
                .substituted_filetype
                .is_none_or(|v| probe.substituted_filetype.is_none_or(|p| p == v))
            && meta
                .server_md5
                .as_deref()
                .is_none_or(|v| probe.server_md5.as_deref().is_none_or(|p| p == v)),
        "CDN representation changed during transfer"
    );
    Ok(())
}

impl CdnClient {
    async fn post_media_range_once(
        &self,
        descriptor: &MediaDescriptor,
        spec: &MediaRangeSpec,
        session: &mut AsyncCdnSession<'_>,
        start: u64,
        end: u64,
    ) -> Result<(u32, CdnFields)> {
        let mut attempt = 0usize;
        loop {
            let seq = next_range_sequence();
            let fields = spec.build_fields(&self.config, descriptor, seq, start, end);
            let reply = session.post(spec.path, &fields, || Ok(())).await?;
            let ret = integer(&reply, "retcode")?;
            if ret == 0 {
                return Ok((seq, reply));
            }
            if favorites_download::is_retryable_favorite_reply(&reply, ret) {
                if let Some(delay) = session.backoff(attempt) {
                    attempt += 1;
                    session.switch_endpoint();
                    session.wait(delay, &mut || Ok(())).await?;
                    continue;
                }
            }
            if start > 0 && !is_favorite_media_expired_code(ret) {
                return Err(RangeUnsupported::new(format!(
                    "CDN rejected range {start}..={end} on {} with retcode {ret}",
                    spec.path
                ))
                .into());
            }
            ServiceRejected::check_wide(Service::CdnDownload, ret)?;
        }
    }

    /// Probe a chat CDN object (`/download` or `/downloadbig`) to learn its
    /// exact plaintext byte length, variant metadata, and up to 64 KiB of
    /// decrypted leading bytes without downloading the whole object.
    pub async fn probe_media_range_async(
        &self,
        descriptor: &MediaDescriptor,
        http: &dyn HttpTransport,
        clock: &dyn Clock,
    ) -> Result<CdnRangeProbe> {
        let spec = MediaRangeSpec::from_descriptor(descriptor, clock)?;
        let mut session = self.async_session(http, clock);

        let (seq0, reply0) = self
            .post_media_range_once(
                descriptor,
                &spec,
                &mut session,
                0,
                RANGE_HEAD_PROBE_BYTES - 1,
            )
            .await?;
        let meta = parse_media_reply_meta(descriptor, &spec, &reply0)?;
        let (total_cipher, data0) = check_cdn_chunk_bounds(
            &reply0,
            seq0,
            0,
            RANGE_HEAD_PROBE_BYTES - 1,
            spec.ciphertext_limit,
            None,
            spec.strict_transfer,
        )?;
        if !meta.server_selected {
            if let Some(expected) = spec.expected_ciphertext {
                ensure!(total_cipher == expected, "Advertised media size mismatch");
            }
        }

        let (total_plain, head_bytes) = if data0.len() as u64 == total_cipher {
            let plain = aes_128_ecb_decrypt(&descriptor.aes_key, data0)?;
            (plain.len() as u64, plain)
        } else {
            let head = aes_128_ecb_decrypt_no_pad(&descriptor.aes_key, data0)?.to_vec();
            let total_plain = if let Some(raw) = meta.raw_file_size {
                ensure!(
                    (raw / 16 + 1) * 16 == total_cipher,
                    "Invalid video response size"
                );
                raw
            } else {
                let eof_start = total_cipher - 16;
                let (seq1, reply1) = self
                    .post_media_range_once(
                        descriptor,
                        &spec,
                        &mut session,
                        eof_start,
                        total_cipher - 1,
                    )
                    .await?;
                let meta1 = parse_media_reply_meta(descriptor, &spec, &reply1)?;
                ensure!(
                    meta1.server_selected == meta.server_selected
                        && meta1
                            .substituted_filetype
                            .is_none_or(|v| meta.substituted_filetype.is_none_or(|p| p == v))
                        && meta1
                            .server_md5
                            .as_deref()
                            .is_none_or(|v| meta.server_md5.as_deref().is_none_or(|p| p == v)),
                    "CDN representation changed during transfer"
                );
                let (_, eof_ct) = check_cdn_chunk_bounds(
                    &reply1,
                    seq1,
                    eof_start,
                    total_cipher - 1,
                    spec.ciphertext_limit,
                    Some(total_cipher),
                    spec.strict_transfer,
                )?;
                let unpadded = aes_128_ecb_decrypt(&descriptor.aes_key, eof_ct)?;
                eof_start + unpadded.len() as u64
            };
            (total_plain, head)
        };

        ensure!(
            total_plain > 0 && total_plain <= spec.plaintext_limit,
            "Invalid video response size"
        );
        if !meta.server_selected
            && (spec.strict_transfer
                || descriptor.strict_size
                || descriptor.quality == MediaQuality::Video)
        {
            if let Some(expected) = descriptor.expected_bytes {
                ensure!(total_plain == expected, "Advertised media size mismatch");
            }
        }
        let variant_tag = build_variant_tag(
            "cdn",
            total_cipher,
            total_plain,
            meta.server_selected,
            meta.substituted_filetype,
            meta.server_md5.as_deref(),
        );
        Ok(CdnRangeProbe {
            total_plaintext_bytes: total_plain,
            total_ciphertext_bytes: total_cipher,
            variant_tag,
            server_selected: meta.server_selected,
            substituted_filetype: meta.substituted_filetype,
            server_md5: meta.server_md5,
            head_bytes,
        })
    }

    /// Stream one inclusive plaintext byte range `[start, end_inclusive]` of a
    /// previously probed chat CDN object into `sink`.
    #[allow(clippy::too_many_arguments)]
    pub async fn stream_media_range_async(
        &self,
        descriptor: &MediaDescriptor,
        probe: &CdnRangeProbe,
        start: u64,
        end_inclusive: u64,
        http: &dyn HttpTransport,
        clock: &dyn Clock,
        sink: &mut (impl AsyncDownloadSink + ?Sized),
    ) -> Result<u64> {
        validate_requested_range(start, end_inclusive, probe.total_plaintext_bytes)?;
        let spec = MediaRangeSpec::from_descriptor(descriptor, clock)?;

        let mut cursor = start;
        let mut emitted = 0u64;
        if cursor < probe.head_bytes.len() as u64 {
            let take_end = end_inclusive.min(probe.head_bytes.len() as u64 - 1);
            let slice = &probe.head_bytes[cursor as usize..=take_end as usize];
            sink.write_all(slice).await?;
            emitted += slice.len() as u64;
            cursor = take_end + 1;
        }
        if cursor > end_inclusive {
            sink.flush().await?;
            return Ok(emitted);
        }

        let mut session = self.async_session(http, clock);
        while cursor <= end_inclusive {
            let cipher_start = cursor & !15;
            let wanted_cipher_end =
                ((end_inclusive | 15) + 1).min(probe.total_ciphertext_bytes) - 1;
            let chunk_cipher_end = (cipher_start + spec.chunk_bytes - 1).min(wanted_cipher_end);
            let (seq, reply) = self
                .post_media_range_once(
                    descriptor,
                    &spec,
                    &mut session,
                    cipher_start,
                    chunk_cipher_end,
                )
                .await?;
            let meta = parse_media_reply_meta(descriptor, &spec, &reply)?;
            check_meta_consistency(probe, &meta)?;
            let (_, ct) = check_cdn_chunk_bounds(
                &reply,
                seq,
                cipher_start,
                chunk_cipher_end,
                spec.ciphertext_limit,
                Some(probe.total_ciphertext_bytes),
                spec.strict_transfer,
            )?;
            let plain = decrypt_aligned_slice(
                &descriptor.aes_key,
                ct,
                cipher_start,
                probe.total_ciphertext_bytes,
                probe.total_plaintext_bytes,
            )?;
            let plain_end = cipher_start + plain.len() as u64;
            let slice_from = (cursor - cipher_start) as usize;
            let slice_to = (end_inclusive + 1).min(plain_end) - cipher_start;
            let out = &plain[slice_from..slice_to as usize];
            if !out.is_empty() {
                sink.write_all(out).await?;
                emitted += out.len() as u64;
                cursor += out.len() as u64;
            } else {
                anyhow::bail!("CDN range made no progress");
            }
        }
        sink.flush().await?;
        Ok(emitted)
    }
}
