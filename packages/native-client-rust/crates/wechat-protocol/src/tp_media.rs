//! Enterprise WeChat (WeCom) encrypted HTTP media downloads (`tpurl`, `tphdurl`, `tpthumburl`,
//! `tpvideourl`).
//!
//! WeCom media is hosted over HTTPS on approved Enterprise WeChat file hosts, authenticated via
//! the `authkey` request header (`tpauthkey`), and encrypted with AES-128-ECB + PKCS#7 using the
//! message's 16-byte `aeskey` (or `tpthumbaeskey`). The server caps single responses at 512 KiB
//! and returns `206 Partial Content`, so transfers loop over contiguous byte ranges and decrypt
//! directly into a streaming sink.
use super::{
    AsyncDownloadSink, DownloadReceipt, DownloadedMedia, MediaQuality, MAX_CDN_TRANSFER_BYTES,
    MAX_LARGE_FILE_BYTES, MAX_VIDEO_DOWNLOAD_BYTES,
};
use crate::crypto::{Aes128EcbDecryptor, Md5Hasher, Sha256Hasher};
use crate::transport::{Clock, HttpMethod, HttpRequest, HttpTransport};
use anyhow::{bail, ensure, Result};
use serde::{Deserialize, Serialize};
use std::{fmt, time::Duration};
use zeroize::{Zeroize, Zeroizing};

/// Approved Enterprise WeChat (WeCom) media download hosts.
pub const TP_MEDIA_HOSTS: &[&str] = &["wwfile.work.weixin.qq.com"];

const TP_CHUNK_BYTES: usize = 512 * 1024;
const TP_CHUNK_TIMEOUT: Duration = Duration::from_secs(60);
const TP_READ_STEP: usize = 64 * 1024;
const TP_USER_AGENT: &str = "MicroMessenger Client";
const TP_MIN_CHUNK_BYTES: usize = 64 * 1024;
const TP_MAX_CHUNKS: usize = 16_384;

/// Descriptor for an Enterprise WeChat (WeCom) encrypted HTTP media download.
#[derive(Clone, Serialize, Deserialize)]
pub struct TpMediaDescriptor {
    /// HTTPS download URL from message metadata (`tpurl`, `tphdurl`, `tpthumburl`, or `tpvideourl`).
    pub url: String,
    /// Transfer authorization key (`tpauthkey`) sent in the `authkey` request header.
    pub auth_key: String,
    /// 16-byte AES-128-ECB decryption key (`aeskey` or `tpthumbaeskey`).
    pub aes_key: Vec<u8>,
    /// Requested media quality used to enforce size bounds.
    pub quality: MediaQuality,
    /// Advertised plaintext byte length, when present.
    pub expected_bytes: Option<u64>,
    /// Advertised plaintext MD5 hex digest, when present.
    pub expected_md5: Option<String>,
    /// Whether a mismatch with `expected_bytes` fails the download.
    pub strict_size: bool,
    /// Optional Unix expiry timestamp from message metadata.
    pub expires_at: Option<u64>,
}

impl Drop for TpMediaDescriptor {
    fn drop(&mut self) {
        self.aes_key.zeroize();
        self.auth_key.zeroize();
        self.url.zeroize();
    }
}

impl fmt::Debug for TpMediaDescriptor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TpMediaDescriptor")
            .field("quality", &self.quality)
            .field("metadata", &"[redacted]")
            .finish()
    }
}

/// Validate an Enterprise WeChat media URL: HTTPS on an approved host, default port 443,
/// with no credentials, control characters, or fragment.
pub fn validate_tp_media_url(value: &str) -> Result<url::Url> {
    ensure!(
        !value.is_empty() && value.len() <= 8192 && !value.chars().any(|c| c.is_control()),
        "tp_media_source_not_allowed"
    );
    let url = url::Url::parse(value).map_err(|_| anyhow::anyhow!("tp_media_source_not_allowed"))?;
    ensure!(
        url.scheme() == "https"
            && url.host_str().is_some_and(|h| TP_MEDIA_HOSTS.contains(&h))
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none()
            && url.port().is_none_or(|p| p == 443),
        "tp_media_source_not_allowed"
    );
    Ok(url)
}

/// Validate an Enterprise WeChat transfer auth key (`tpauthkey`) before placing it in an HTTP
/// request header.
pub fn validate_tp_auth_key(value: &str) -> Result<()> {
    ensure!(
        !value.is_empty()
            && value.len() <= 2048
            && value.bytes().all(|b| (0x21..=0x7e).contains(&b)),
        "media_metadata_invalid"
    );
    Ok(())
}

/// Asynchronously download and decrypt an Enterprise WeChat media object into
/// memory using a pluggable [`HttpTransport`] and [`Clock`].
///
/// The caller's [`HttpTransport`] must not follow HTTP redirects and is
/// responsible for network/SSRF boundaries.
/// On native targets, `transport::NativeHttpTransport` built with
/// `DestinationPolicy::PublicOnly` provides that boundary.
pub async fn fetch_tp_media_async(
    descriptor: &TpMediaDescriptor,
    http: &dyn HttpTransport,
    clock: &dyn Clock,
    progress: impl FnMut(u64, Option<u64>) -> Result<()>,
) -> Result<DownloadedMedia> {
    let mut bytes = Vec::new();
    let receipt = fetch_tp_media_to_async(descriptor, http, clock, progress, &mut bytes).await?;
    Ok(DownloadedMedia::from_receipt(receipt, bytes))
}

/// Asynchronously download and decrypt an Enterprise WeChat media object
/// directly into `sink`, verifying range framing, PKCS#7 padding, size limits,
/// and any advertised length or MD5 digest. Until this returns `Ok`, bytes
/// written to `sink` are unverified and must be discarded on error.
///
/// The caller's [`HttpTransport`] must not follow HTTP redirects and is
/// responsible for network/SSRF boundaries (on native targets,
/// `transport::NativeHttpTransport` built with
/// `DestinationPolicy::PublicOnly`). Because [`HttpTransport::send`]
/// buffers each response up to `max_response_bytes` before status and headers
/// are inspected, chunk 0 sets `max_response_bytes` to the larger of 512 KiB
/// and the object's ciphertext limit (so a server that ignores `Range` with a
/// whole-body `200 OK` still works), while later chunks cap at 512 KiB. If a
/// server ignores `Range` with a body exceeding that receive budget—for example
/// a strict-size mismatch above `ciphertext_limit` or a `200 OK` on a later
/// chunk—a budget-enforcing transport fails closed with
/// [`crate::transport::TransportError::ResponseTooLarge`], mapped here to
/// `"tp_media_size_limit"` rather than `"Advertised media size mismatch"` or
/// `"media_integrity_failed"`. Similarly, a misbehaving `206` on chunk 0 can be
/// buffered up to chunk 0's receive budget before the range check rejects it.
#[expect(clippy::too_many_lines)]
pub async fn fetch_tp_media_to_async(
    descriptor: &TpMediaDescriptor,
    http: &dyn HttpTransport,
    clock: &dyn Clock,
    mut progress: impl FnMut(u64, Option<u64>) -> Result<()>,
    sink: &mut (impl AsyncDownloadSink + ?Sized),
) -> Result<DownloadReceipt> {
    let url = validate_tp_media_url(&descriptor.url)?;
    validate_tp_auth_key(&descriptor.auth_key)?;
    ensure!(descriptor.aes_key.len() == 16, "media_metadata_invalid");
    if let Some(expected) = descriptor.expected_md5.as_deref() {
        ensure!(
            expected.len() == 32 && expected.bytes().all(|b| b.is_ascii_hexdigit()),
            "media_metadata_invalid"
        );
    }
    if let Some(expiry) = descriptor.expires_at {
        ensure!(expiry > u64::from(clock.unix_time_secs()?), "media_expired");
    }
    let limit = plaintext_limit(descriptor.quality);
    let max_ciphertext_limit = (limit / 16 + 1) * 16;
    let expected_ciphertext = if let Some(expected) = descriptor.expected_bytes {
        ensure!(expected <= limit as u64, "tp_media_size_limit");
        if descriptor.strict_size {
            ensure!(expected > 0, "media_metadata_invalid");
            let expected_usize =
                usize::try_from(expected).map_err(|_| anyhow::anyhow!("tp_media_size_limit"))?;
            Some((expected_usize / 16 + 1) * 16)
        } else {
            None
        }
    } else {
        None
    };
    let ciphertext_limit = expected_ciphertext.unwrap_or(max_ciphertext_limit);
    let check_total = |size: usize| -> Result<()> {
        ensure!(
            size > 0 && size.is_multiple_of(16),
            "media_integrity_failed"
        );
        ensure!(size <= max_ciphertext_limit, "tp_media_size_limit");
        if let Some(expected) = expected_ciphertext {
            ensure!(size == expected, "Advertised media size mismatch");
        }
        Ok(())
    };

    let mut decryptor = Aes128EcbDecryptor::new(&descriptor.aes_key)?;
    let mut plain = Zeroizing::new(vec![0u8; TP_READ_STEP + 16]);
    let mut plaintext_bytes = 0usize;
    let mut plaintext_md5 = Md5Hasher::new()?;
    let mut plaintext_sha256 = Sha256Hasher::new()?;

    let mut position = 0usize;
    let mut total = 0usize;
    let max_chunks = ciphertext_limit
        .div_ceil(TP_MIN_CHUNK_BYTES)
        .clamp(16, TP_MAX_CHUNKS);

    for _ in 0..max_chunks {
        progress(
            position as u64,
            if total == 0 { None } else { Some(total as u64) },
        )?;
        let requested_end = if total == 0 {
            TP_CHUNK_BYTES - 1
        } else {
            (total - 1).min(position + TP_CHUNK_BYTES - 1)
        };
        let max_response_bytes = if position == 0 {
            ciphertext_limit.max(TP_CHUNK_BYTES)
        } else {
            TP_CHUNK_BYTES
        };
        let response = http
            .send(HttpRequest {
                method: HttpMethod::Get,
                url: url.clone(),
                headers: vec![
                    ("Accept-Encoding".into(), "identity".into()),
                    ("User-Agent".into(), TP_USER_AGENT.into()),
                    ("authkey".into(), descriptor.auth_key.clone()),
                    ("Range".into(), format!("bytes={position}-{requested_end}")),
                ],
                body: Vec::new(),
                timeout: TP_CHUNK_TIMEOUT,
                max_response_bytes,
            })
            .await
            .map_err(|error| {
                super::download_failure(
                    &error,
                    "tp_media_size_limit",
                    "tp_media_dns_not_public",
                    "tp_media_fetch_failed",
                )
            })?;

        let status = response.status;
        if status != 200 && status != 206 {
            bail!("CDN HTTP status {status}");
        }
        for errno in response.header_values("x-errno") {
            ensure!(errno.trim() == "0", "tp_media_fetch_failed");
        }
        for encoding in response.header_values("content-encoding") {
            ensure!(
                encoding.trim().eq_ignore_ascii_case("identity"),
                "tp_media_encoding_refused"
            );
        }

        let mut content_range = None;
        for raw in response.header_values("content-range") {
            ensure!(content_range.is_none(), "media_integrity_failed");
            content_range = Some(parse_content_range(raw)?);
        }
        let content_length = response
            .content_length()
            .map_err(|_| anyhow::anyhow!("media_integrity_failed"))?;

        let (expected_chunk_len, whole_body) = if status == 206 {
            let (start, end, size) =
                content_range.ok_or_else(|| anyhow::anyhow!("media_integrity_failed"))?;
            check_total(size)?;
            ensure!(
                start == position && end <= requested_end && (total == 0 || total == size),
                "media_integrity_failed"
            );
            let chunk_len = end - start + 1;
            if let Some(cl) = content_length {
                ensure!(cl == chunk_len as u64, "media_integrity_failed");
            }
            total = size;
            (Some(chunk_len), false)
        } else {
            ensure!(position == 0, "media_integrity_failed");
            if let Some((start, end, size)) = content_range {
                check_total(size)?;
                ensure!(start == 0 && end + 1 == size, "media_integrity_failed");
                if let Some(cl) = content_length {
                    ensure!(cl == size as u64, "media_integrity_failed");
                }
                total = size;
                (Some(size), true)
            } else if let Some(cl) = content_length {
                let cl_usize =
                    usize::try_from(cl).map_err(|_| anyhow::anyhow!("tp_media_size_limit"))?;
                check_total(cl_usize)?;
                total = cl_usize;
                (Some(cl_usize), true)
            } else {
                (None, true)
            }
        };

        let chunk_received = response.body.len();
        ensure!(chunk_received > 0, "media_integrity_failed");
        if let Some(expected) = expected_chunk_len {
            ensure!(chunk_received == expected, "media_integrity_failed");
        }
        let next_pos = position
            .checked_add(chunk_received)
            .ok_or_else(|| anyhow::anyhow!("tp_media_size_limit"))?;
        ensure!(next_pos <= max_ciphertext_limit, "tp_media_size_limit");
        if let Some(expected) = expected_ciphertext {
            ensure!(next_pos <= expected, "Advertised media size mismatch");
        }
        let mut cursor = position;
        for slice in response.body.chunks(TP_READ_STEP) {
            let count = decryptor
                .update(slice, &mut plain)
                .map_err(|_| anyhow::anyhow!("media_integrity_failed"))?;
            plaintext_bytes += count;
            ensure!(plaintext_bytes <= limit, "tp_media_size_limit");
            plaintext_md5.update(&plain[..count])?;
            plaintext_sha256.update(&plain[..count])?;
            if count > 0 {
                sink.write_all(&plain[..count]).await?;
            }
            cursor += slice.len();
            progress(
                cursor as u64,
                if total == 0 { None } else { Some(total as u64) },
            )?;
        }

        position = next_pos;
        if whole_body {
            total = position;
            break;
        }
        if position == total {
            break;
        }
        ensure!(chunk_received >= 16, "media_integrity_failed");
    }

    ensure!(
        total > 0 && position == total && total.is_multiple_of(16) && total <= ciphertext_limit,
        "media_integrity_failed"
    );
    let count = decryptor
        .finalize(&mut plain)
        .map_err(|_| anyhow::anyhow!("media_integrity_failed"))?;
    plaintext_bytes += count;
    ensure!(plaintext_bytes > 0, "media_integrity_failed");
    ensure!(plaintext_bytes <= limit, "tp_media_size_limit");
    plaintext_md5.update(&plain[..count])?;
    plaintext_sha256.update(&plain[..count])?;
    if count > 0 {
        sink.write_all(&plain[..count]).await?;
    }
    sink.flush().await?;

    let size_matches = descriptor
        .expected_bytes
        .map(|expected| expected == plaintext_bytes as u64);
    ensure!(
        !(descriptor.strict_size && size_matches == Some(false)),
        "Advertised media size mismatch"
    );
    let md5_hex = hex::encode(plaintext_md5.finish()?);
    if let Some(expected) = descriptor.expected_md5.as_deref() {
        ensure!(
            md5_hex.eq_ignore_ascii_case(expected),
            "Advertised media checksum mismatch"
        );
    }
    let sha256_hex = hex::encode(plaintext_sha256.finish()?);
    Ok(DownloadReceipt {
        byte_length: plaintext_bytes as u64,
        requested_quality: descriptor.quality,
        substituted_filetype: None,
        picture_format: None,
        md5: md5_hex,
        sha256: sha256_hex,
        advertised_size_matches: size_matches,
    })
}

pub(super) fn plaintext_limit(quality: MediaQuality) -> usize {
    match quality {
        MediaQuality::LargeFile => MAX_LARGE_FILE_BYTES,
        MediaQuality::Video => MAX_VIDEO_DOWNLOAD_BYTES,
        MediaQuality::Original
        | MediaQuality::Standard
        | MediaQuality::Thumbnail
        | MediaQuality::Voice
        | MediaQuality::File => MAX_CDN_TRANSFER_BYTES,
    }
}

pub(super) fn parse_content_range(value: &str) -> Result<(usize, usize, usize)> {
    let trimmed = value.trim();
    let rest = trimmed
        .as_bytes()
        .get(..6)
        .filter(|prefix| prefix.eq_ignore_ascii_case(b"bytes "))
        .map(|_| &trimmed[6..])
        .ok_or_else(|| anyhow::anyhow!("media_integrity_failed"))?;
    let (span, total_str) = rest
        .split_once('/')
        .ok_or_else(|| anyhow::anyhow!("media_integrity_failed"))?;
    let (start_str, end_str) = span
        .split_once('-')
        .ok_or_else(|| anyhow::anyhow!("media_integrity_failed"))?;
    let parse_dec = |s: &str| -> Result<usize> {
        ensure!(
            !s.is_empty() && s.len() <= 20 && s.bytes().all(|b| b.is_ascii_digit()),
            "media_integrity_failed"
        );
        s.parse::<usize>()
            .map_err(|_| anyhow::anyhow!("media_integrity_failed"))
    };
    let start = parse_dec(start_str)?;
    let end = parse_dec(end_str)?;
    let total = parse_dec(total_str)?;
    ensure!(start <= end && end < total, "media_integrity_failed");
    Ok((start, end, total))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_descriptor(
        url: &str,
        key: &[u8],
        quality: MediaQuality,
        expected_bytes: Option<u64>,
        expected_md5: Option<String>,
        strict_size: bool,
    ) -> TpMediaDescriptor {
        TpMediaDescriptor {
            url: url.into(),
            auth_key: "0123456789abcdef".into(),
            aes_key: key.to_vec(),
            quality,
            expected_bytes,
            expected_md5,
            strict_size,
            expires_at: None,
        }
    }

    fn encrypt_ecb(plain: &[u8], key: &[u8]) -> Vec<u8> {
        crate::crypto::aes_128_ecb_encrypt(key, plain).unwrap()
    }

    #[test]
    fn url_and_auth_key_validation_are_strict() {
        assert!(validate_tp_media_url(
            "https://wwfile.work.weixin.qq.com/cgi-bin/download?f=synthetic&t=token&p=2"
        )
        .is_ok());
        assert!(validate_tp_media_url(
            "https://wwfile.work.weixin.qq.com:443/cgi-bin/download?f=synthetic"
        )
        .is_ok());
        for bad in [
            "",
            "http://wwfile.work.weixin.qq.com/cgi-bin/download?f=synthetic",
            "https://wwfile.work.weixin.qq.com.evil/cgi-bin/download",
            "https://evil.work.weixin.qq.com/cgi-bin/download",
            "https://127.0.0.1/cgi-bin/download",
            "https://user@wwfile.work.weixin.qq.com/cgi-bin/download",
            "https://wwfile.work.weixin.qq.com:8443/cgi-bin/download",
            "https://wwfile.work.weixin.qq.com/cgi-bin/download#frag",
            "https://wwfile.work.weixin.qq.com/cgi-bin/download\r\nX: y",
        ] {
            assert_eq!(
                validate_tp_media_url(bad).unwrap_err().to_string(),
                "tp_media_source_not_allowed",
                "{bad}"
            );
        }

        assert!(validate_tp_auth_key("3044020100043d").is_ok());
        for bad_key in ["", "a b", "abc\r\ndef", "abc\ndef", &"a".repeat(2049)] {
            assert_eq!(
                validate_tp_auth_key(bad_key).unwrap_err().to_string(),
                "media_metadata_invalid"
            );
        }
    }

    #[test]
    fn debug_redacts_secrets() {
        let descriptor = synthetic_descriptor(
            "https://wwfile.work.weixin.qq.com/cgi-bin/download?f=secret-file&t=secret-token",
            &[0xaa; 16],
            MediaQuality::Standard,
            Some(10),
            None,
            false,
        );
        let debug = format!("{descriptor:?}");
        assert!(!debug.contains("secret-file"));
        assert!(!debug.contains("secret-token"));
        assert!(!debug.contains("0123456789abcdef"));
        assert!(debug.contains("redacted"));
    }

    struct Epoch;
    impl Clock for Epoch {
        fn monotonic_ms(&self) -> u64 {
            0
        }
        fn unix_time_ms(&self) -> Result<u64> {
            Ok(1_700_000_000_000)
        }
    }

    type Alter = fn(usize, &mut crate::transport::HttpResponse) -> Result<()>;

    /// Serves `body` in the byte ranges requested with `206 Partial Content`,
    /// after `alter` has changed the response to the request of that index.
    struct AlteredRangedHttp {
        body: Vec<u8>,
        requests: std::sync::atomic::AtomicUsize,
        alter: Alter,
    }
    impl HttpTransport for AlteredRangedHttp {
        fn send<'a>(
            &'a self,
            req: HttpRequest,
        ) -> crate::transport::TransportFuture<'a, Result<crate::transport::HttpResponse>> {
            let outcome = (|| {
                let index = self
                    .requests
                    .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                let range = &req
                    .headers
                    .iter()
                    .find(|(name, _)| name.eq_ignore_ascii_case("range"))
                    .unwrap()
                    .1;
                let (start, end) = range
                    .strip_prefix("bytes=")
                    .unwrap()
                    .split_once('-')
                    .unwrap();
                let start: usize = start.parse()?;
                ensure!(start < self.body.len(), "range outside the object");
                let end = end.parse::<usize>()?.min(self.body.len() - 1);
                let slice = self.body[start..=end].to_vec();
                let mut response = crate::transport::HttpResponse {
                    status: 206,
                    headers: vec![
                        ("X-ErrNo".into(), "0".into()),
                        (
                            "Content-Range".into(),
                            format!("bytes {start}-{end}/{}", self.body.len()),
                        ),
                        ("Content-Length".into(), slice.len().to_string()),
                    ],
                    body: slice,
                };
                (self.alter)(index, &mut response)?;
                Ok(response)
            })();
            Box::pin(async move { outcome })
        }
    }

    fn set_header(response: &mut crate::transport::HttpResponse, name: &str, value: String) {
        response
            .headers
            .retain(|(existing, _)| !existing.eq_ignore_ascii_case(name));
        response.headers.push((name.into(), value));
    }

    async fn fetch_altered(
        descriptor: &TpMediaDescriptor,
        body: &[u8],
        alter: Alter,
    ) -> Result<DownloadedMedia> {
        let http = AlteredRangedHttp {
            body: body.to_vec(),
            requests: std::sync::atomic::AtomicUsize::new(0),
            alter,
        };
        fetch_tp_media_async(descriptor, &http, &Epoch, |_, _| Ok(())).await
    }

    #[tokio::test]
    async fn async_tp_media_rejects_bad_status_headers_ranges_keys_and_metadata() {
        const SOURCE: &str = "https://wwfile.work.weixin.qq.com/cgi-bin/download?f=synthetic";
        let key = [0x44u8; 16];
        let plain: Vec<u8> = (0..(TP_CHUNK_BYTES + 1234))
            .map(|i| (i % 251) as u8)
            .collect();
        let ciphertext = encrypt_ecb(&plain, &key);
        let descriptor = synthetic_descriptor(
            SOURCE,
            &key,
            MediaQuality::File,
            Some(plain.len() as u64),
            Some(hex::encode(crate::crypto::md5(&plain))),
            true,
        );
        let unchanged: Alter = |_, _| Ok(());
        let downloaded = fetch_altered(&descriptor, &ciphertext, unchanged)
            .await
            .unwrap();
        assert_eq!(downloaded.bytes, plain);

        let cases: [(Alter, &str); 8] = [
            // A redirect is not followed.
            (
                |_, response| {
                    response.status = 302;
                    Ok(())
                },
                "CDN HTTP status 302",
            ),
            (
                |_, response| {
                    set_header(response, "X-ErrNo", "5".into());
                    Ok(())
                },
                "tp_media_fetch_failed",
            ),
            (
                |_, response| {
                    set_header(response, "Content-Encoding", "gzip".into());
                    Ok(())
                },
                "tp_media_encoding_refused",
            ),
            // A second Content-Range header.
            (
                |_, response| {
                    response
                        .headers
                        .push(("Content-Range".into(), "bytes 0-0/1".into()));
                    Ok(())
                },
                "media_integrity_failed",
            ),
            // A partial response without its range.
            (
                |_, response| {
                    response
                        .headers
                        .retain(|(name, _)| !name.eq_ignore_ascii_case("content-range"));
                    Ok(())
                },
                "media_integrity_failed",
            ),
            // The second chunk claims to start at the beginning again.
            (
                |index, response| {
                    if index == 1 {
                        let range = response.header_values("content-range")[0].to_owned();
                        let total = range.rsplit('/').next().unwrap();
                        let last = response.body.len() - 1;
                        set_header(response, "Content-Range", format!("bytes 0-{last}/{total}"));
                    }
                    Ok(())
                },
                "media_integrity_failed",
            ),
            // A chunk shorter than its declared range.
            (
                |_, response| {
                    response.body.pop();
                    Ok(())
                },
                "media_integrity_failed",
            ),
            (
                |_, _| bail!("synthetic connection failure"),
                "tp_media_fetch_failed",
            ),
        ];
        for (alter, expected) in cases {
            let error = fetch_altered(&descriptor, &ciphertext, alter)
                .await
                .err()
                .unwrap();
            assert_eq!(error.to_string(), expected);
        }

        // Bytes that do not decrypt to the advertised object are refused.
        let wrong_key = synthetic_descriptor(
            SOURCE,
            &[0x45; 16],
            MediaQuality::File,
            Some(plain.len() as u64),
            Some(hex::encode(crate::crypto::md5(&plain))),
            true,
        );
        assert!(fetch_altered(&wrong_key, &ciphertext, unchanged)
            .await
            .is_err());
        let mut corrupted = ciphertext.clone();
        corrupted[100] ^= 1;
        let error = fetch_altered(&descriptor, &corrupted, unchanged)
            .await
            .err()
            .unwrap();
        assert_eq!(error.to_string(), "Advertised media checksum mismatch");

        // Unusable key or digest metadata fails before any request.
        let never: Alter = |_, _| panic!("metadata must be checked before a request");
        let short_key = synthetic_descriptor(
            SOURCE,
            &key[..15],
            MediaQuality::File,
            Some(plain.len() as u64),
            None,
            true,
        );
        let bad_digest = synthetic_descriptor(
            SOURCE,
            &key,
            MediaQuality::File,
            Some(plain.len() as u64),
            Some("not-a-digest".into()),
            true,
        );
        for invalid in [&short_key, &bad_digest] {
            let error = fetch_altered(invalid, &ciphertext, never)
                .await
                .err()
                .unwrap();
            assert_eq!(error.to_string(), "media_metadata_invalid");
        }

        // A cancellation reported by progress stops the transfer with its error.
        let http = AlteredRangedHttp {
            body: ciphertext.clone(),
            requests: std::sync::atomic::AtomicUsize::new(0),
            alter: unchanged,
        };
        let error = fetch_tp_media_async(&descriptor, &http, &Epoch, |done, _| {
            ensure!(done == 0, "media_cancelled");
            Ok(())
        })
        .await
        .err()
        .unwrap();
        assert_eq!(error.to_string(), "media_cancelled");
        assert!(http.requests.load(std::sync::atomic::Ordering::Acquire) <= 2);
    }

    #[tokio::test]
    #[expect(clippy::too_many_lines)]
    async fn async_tp_media_downloads_ranged_chunks_and_enforces_expiry_and_integrity() {
        let key = [0x44u8; 16];
        let plain: Vec<u8> = (0..(TP_CHUNK_BYTES + 1234))
            .map(|i| (i % 251) as u8)
            .collect();
        let ciphertext = encrypt_ecb(&plain, &key);
        let total = ciphertext.len();

        struct FixedClock(u64);
        impl Clock for FixedClock {
            fn monotonic_ms(&self) -> u64 {
                0
            }
            fn unix_time_ms(&self) -> Result<u64> {
                Ok(self.0 * 1000)
            }
        }
        struct RangedHttp {
            body: Vec<u8>,
            ranges_seen: std::sync::Mutex<Vec<String>>,
        }
        impl HttpTransport for RangedHttp {
            fn send<'a>(
                &'a self,
                req: HttpRequest,
            ) -> crate::transport::TransportFuture<'a, Result<crate::transport::HttpResponse>>
            {
                let range = req
                    .headers
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case("range"))
                    .unwrap()
                    .1
                    .clone();
                let auth = req
                    .headers
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case("authkey"))
                    .unwrap()
                    .1
                    .clone();
                assert_eq!(auth, "0123456789abcdef");
                self.ranges_seen.lock().unwrap().push(range.clone());
                let (start, end) = range
                    .strip_prefix("bytes=")
                    .unwrap()
                    .split_once('-')
                    .unwrap();
                let start: usize = start.parse().unwrap();
                let end: usize = end.parse::<usize>().unwrap().min(self.body.len() - 1);
                let slice = self.body[start..=end].to_vec();
                let resp = crate::transport::HttpResponse {
                    status: 206,
                    headers: vec![
                        ("X-ErrNo".into(), "0".into()),
                        (
                            "Content-Range".into(),
                            format!("bytes {start}-{end}/{}", self.body.len()),
                        ),
                        ("Content-Length".into(), slice.len().to_string()),
                    ],
                    body: slice,
                };
                Box::pin(async move { Ok(resp) })
            }
        }

        let mut desc = synthetic_descriptor(
            "https://wwfile.work.weixin.qq.com/cgi-bin/download?f=synthetic",
            &key,
            MediaQuality::File,
            Some(plain.len() as u64),
            Some(hex::encode(crate::crypto::md5(&plain))),
            true,
        );
        desc.expires_at = Some(2_000_000_000);
        let http = RangedHttp {
            body: ciphertext,
            ranges_seen: std::sync::Mutex::new(Vec::new()),
        };
        let downloaded =
            fetch_tp_media_async(&desc, &http, &FixedClock(1_700_000_000), |_, _| Ok(()))
                .await
                .unwrap();
        assert_eq!(downloaded.bytes, plain);
        assert_eq!(downloaded.md5, hex::encode(crate::crypto::md5(&plain)));
        assert_eq!(
            http.ranges_seen.lock().unwrap().len(),
            total.div_ceil(TP_CHUNK_BYTES)
        );

        let expired = fetch_tp_media_async(&desc, &http, &FixedClock(2_000_000_000), |_, _| Ok(()))
            .await
            .err()
            .unwrap();
        assert_eq!(expired.to_string(), "media_expired");

        // Custom AsyncDownloadSink receives non-empty decrypted chunks and flush().
        struct RecordingSink {
            bytes: Vec<u8>,
            writes: usize,
            flushed: bool,
        }
        impl AsyncDownloadSink for RecordingSink {
            fn write_all<'a>(
                &'a mut self,
                buf: &'a [u8],
            ) -> crate::transport::TransportFuture<'a, Result<()>> {
                assert!(!buf.is_empty(), "sink must not receive empty writes");
                self.bytes.extend_from_slice(buf);
                self.writes += 1;
                Box::pin(std::future::ready(Ok(())))
            }
            fn flush<'a>(&'a mut self) -> crate::transport::TransportFuture<'a, Result<()>> {
                self.flushed = true;
                Box::pin(std::future::ready(Ok(())))
            }
        }
        let mut sink = RecordingSink {
            bytes: Vec::new(),
            writes: 0,
            flushed: false,
        };
        let receipt = fetch_tp_media_to_async(
            &desc,
            &http,
            &FixedClock(1_700_000_000),
            |_, _| Ok(()),
            &mut sink,
        )
        .await
        .unwrap();
        assert_eq!(sink.bytes, plain);
        assert!(sink.writes > 0 && sink.flushed);
        assert_eq!(receipt.byte_length, plain.len() as u64);

        // Small strict-size descriptor still gives chunk 0 >= TP_CHUNK_BYTES budget so
        // 4xx error pages and small strict-size mismatches preserve exact error codes.
        let small_plain = b"hello world".to_vec();
        let small_desc = synthetic_descriptor(
            "https://wwfile.work.weixin.qq.com/cgi-bin/download?f=small",
            &key,
            MediaQuality::File,
            Some(small_plain.len() as u64),
            Some(hex::encode(crate::crypto::md5(&small_plain))),
            true,
        );
        struct EnforcingHttp(crate::transport::HttpResponse);
        impl HttpTransport for EnforcingHttp {
            fn send<'a>(
                &'a self,
                req: HttpRequest,
            ) -> crate::transport::TransportFuture<'a, Result<crate::transport::HttpResponse>>
            {
                assert!(req.max_response_bytes >= TP_CHUNK_BYTES);
                if self.0.body.len() > req.max_response_bytes {
                    return Box::pin(async {
                        Err(crate::transport::TransportError::ResponseTooLarge.into())
                    });
                }
                let resp = self.0.clone();
                Box::pin(async move { Ok(resp) })
            }
        }
        let http_403 = EnforcingHttp(crate::transport::HttpResponse {
            status: 403,
            headers: vec![],
            body: vec![b'x'; 256],
        });
        assert_eq!(
            fetch_tp_media_async(
                &small_desc,
                &http_403,
                &FixedClock(1_700_000_000),
                |_, _| Ok(())
            )
            .await
            .err()
            .unwrap()
            .to_string(),
            "CDN HTTP status 403"
        );
        let mismatch_ct = encrypt_ecb(&[0u8; 64], &key);
        let http_mismatch = EnforcingHttp(crate::transport::HttpResponse {
            status: 200,
            headers: vec![("Content-Length".into(), mismatch_ct.len().to_string())],
            body: mismatch_ct,
        });
        assert_eq!(
            fetch_tp_media_async(
                &small_desc,
                &http_mismatch,
                &FixedClock(1_700_000_000),
                |_, _| Ok(())
            )
            .await
            .err()
            .unwrap()
            .to_string(),
            "Advertised media size mismatch"
        );

        struct TooLargeHttp;
        impl HttpTransport for TooLargeHttp {
            fn send<'a>(
                &'a self,
                _req: HttpRequest,
            ) -> crate::transport::TransportFuture<'a, Result<crate::transport::HttpResponse>>
            {
                Box::pin(async { Err(crate::transport::TransportError::ResponseTooLarge.into()) })
            }
        }
        assert_eq!(
            fetch_tp_media_async(
                &small_desc,
                &TooLargeHttp,
                &FixedClock(1_700_000_000),
                |_, _| Ok(())
            )
            .await
            .err()
            .unwrap()
            .to_string(),
            "tp_media_size_limit"
        );
    }

    /// The `(start, total)` of the response's `Content-Range`.
    fn range_of(response: &crate::transport::HttpResponse) -> (usize, usize) {
        let range = response.header_values("content-range")[0];
        let (span, total) = range
            .strip_prefix("bytes ")
            .unwrap()
            .split_once('/')
            .unwrap();
        let start = span.split_once('-').unwrap().0;
        (start.parse().unwrap(), total.parse().unwrap())
    }

    /// Keep only the first `length` bytes of a partial response, as a server
    /// that answers with a shorter range than requested does.
    fn shorten(response: &mut crate::transport::HttpResponse, length: usize) {
        let (start, total) = range_of(response);
        response.body.truncate(length);
        let end = start + length - 1;
        set_header(
            response,
            "Content-Range",
            format!("bytes {start}-{end}/{total}"),
        );
        set_header(response, "Content-Length", length.to_string());
    }

    #[tokio::test]
    async fn async_tp_media_rejects_misframed_responses_and_accepts_unaligned_ranges() {
        const SOURCE: &str = "https://wwfile.work.weixin.qq.com/cgi-bin/download?f=synthetic";
        let key = [0x44u8; 16];
        let plain: Vec<u8> = (0..(TP_CHUNK_BYTES + 1234))
            .map(|i| (i % 251) as u8)
            .collect();
        let ciphertext = encrypt_ecb(&plain, &key);
        let descriptor = synthetic_descriptor(
            SOURCE,
            &key,
            MediaQuality::File,
            Some(plain.len() as u64),
            Some(hex::encode(crate::crypto::md5(&plain))),
            true,
        );

        let cases: [(Alter, &str); 4] = [
            // A whole-body status on a continuation chunk. A whole body needs neither range
            // nor length, so the rest of the object arriving this way is wrong only in when.
            (
                |index, response| {
                    if index == 1 {
                        response.status = 200;
                        response.headers.retain(|(name, _)| {
                            !name.eq_ignore_ascii_case("content-range")
                                && !name.eq_ignore_ascii_case("content-length")
                        });
                    }
                    Ok(())
                },
                "media_integrity_failed",
            ),
            // A partial response whose length differs from its range.
            (
                |_, response| {
                    let length = response.body.len() + 16;
                    set_header(response, "Content-Length", length.to_string());
                    Ok(())
                },
                "media_integrity_failed",
            ),
            // A second error header that is not zero.
            (
                |_, response| {
                    response.headers.push(("X-ErrNo".into(), "5".into()));
                    Ok(())
                },
                "tp_media_fetch_failed",
            ),
            // A whole body of unknown length that is not a number of blocks.
            (
                |_, response| {
                    response.status = 200;
                    response.headers.retain(|(name, _)| {
                        !name.eq_ignore_ascii_case("content-range")
                            && !name.eq_ignore_ascii_case("content-length")
                    });
                    response.body.truncate(17);
                    Ok(())
                },
                "media_integrity_failed",
            ),
        ];
        for (index, (alter, expected)) in cases.into_iter().enumerate() {
            let error = fetch_altered(&descriptor, &ciphertext, alter)
                .await
                .err()
                .unwrap();
            assert_eq!(error.to_string(), expected, "case {index}");
        }

        // An object that decrypts to no bytes: one padding block.
        let unsized_descriptor =
            synthetic_descriptor(SOURCE, &key, MediaQuality::File, None, None, false);
        let unchanged: Alter = |_, _| Ok(());
        let error = fetch_altered(&unsized_descriptor, &encrypt_ecb(&[], &key), unchanged)
            .await
            .err()
            .unwrap();
        assert_eq!(error.to_string(), "media_integrity_failed");

        // Ranges that end off a block boundary are decrypted across requests.
        let unaligned: Alter = |index, response| {
            match index {
                0 => shorten(response, 37),
                1 => shorten(response, 19),
                _ => {}
            }
            Ok(())
        };
        let http = AlteredRangedHttp {
            body: ciphertext.clone(),
            requests: std::sync::atomic::AtomicUsize::new(0),
            alter: unaligned,
        };
        let downloaded = fetch_tp_media_async(&descriptor, &http, &Epoch, |_, _| Ok(()))
            .await
            .unwrap();
        assert_eq!(downloaded.bytes, plain);
        // 37 bytes, 19 bytes, then the rest in two chunks.
        assert_eq!(http.requests.load(std::sync::atomic::Ordering::Acquire), 4);
    }

    #[tokio::test]
    async fn async_tp_media_checks_whole_body_framing_a_changed_total_and_the_advertised_size() {
        const SOURCE: &str = "https://wwfile.work.weixin.qq.com/cgi-bin/download?f=synthetic";
        let key = [0x44u8; 16];
        // One chunk holds this object, so a whole-body answer carries the full range and
        // every byte: each case below is wrong only in the field it changes.
        let plain = vec![0x5a; 1000];
        let ciphertext = encrypt_ecb(&plain, &key);
        let descriptor = synthetic_descriptor(
            SOURCE,
            &key,
            MediaQuality::File,
            Some(plain.len() as u64),
            Some(hex::encode(crate::crypto::md5(&plain))),
            true,
        );
        let whole_body: Alter = |_, response| {
            response.status = 200;
            Ok(())
        };
        let downloaded = fetch_altered(&descriptor, &ciphertext, whole_body)
            .await
            .unwrap();
        assert_eq!(downloaded.bytes, plain);

        let cases: [Alter; 3] = [
            // A whole-body status whose range starts after the first byte.
            |_, response| {
                let (_, total) = range_of(response);
                response.status = 200;
                let range = format!("bytes 16-{}/{total}", total - 1);
                set_header(response, "Content-Range", range);
                Ok(())
            },
            // A whole-body status whose range ends before the last byte.
            |_, response| {
                let (_, total) = range_of(response);
                response.status = 200;
                let range = format!("bytes 0-{}/{total}", total - 17);
                set_header(response, "Content-Range", range);
                Ok(())
            },
            // A whole-body response whose length differs from its range.
            |_, response| {
                response.status = 200;
                let length = response.body.len() + 16;
                set_header(response, "Content-Length", length.to_string());
                Ok(())
            },
        ];
        for (index, alter) in cases.into_iter().enumerate() {
            let error = fetch_altered(&descriptor, &ciphertext, alter)
                .await
                .err()
                .unwrap();
            assert_eq!(error.to_string(), "media_integrity_failed", "case {index}");
        }

        // The second chunk reports a different total from the first. No size is advertised,
        // so only the comparison between the two chunks can refuse it.
        let two_chunks = encrypt_ecb(&vec![0x5a; TP_CHUNK_BYTES + 1234], &key);
        let unsized_descriptor =
            synthetic_descriptor(SOURCE, &key, MediaQuality::File, None, None, false);
        let unchanged: Alter = |_, _| Ok(());
        assert!(fetch_altered(&unsized_descriptor, &two_chunks, unchanged)
            .await
            .is_ok());
        let changed_total: Alter = |index, response| {
            if index == 1 {
                let (start, total) = range_of(response);
                let end = start + response.body.len() - 1;
                let range = format!("bytes {start}-{end}/{}", total + 16);
                set_header(response, "Content-Range", range);
            }
            Ok(())
        };
        let error = fetch_altered(&unsized_descriptor, &two_chunks, changed_total)
            .await
            .err()
            .unwrap();
        assert_eq!(error.to_string(), "media_integrity_failed");

        // An advertised size over the quality's limit is refused before any request.
        for (quality, limit) in [
            (MediaQuality::File, MAX_CDN_TRANSFER_BYTES),
            (MediaQuality::Video, MAX_VIDEO_DOWNLOAD_BYTES),
            (MediaQuality::LargeFile, MAX_LARGE_FILE_BYTES),
        ] {
            let oversized =
                synthetic_descriptor(SOURCE, &key, quality, Some(limit as u64 + 1), None, false);
            let http = AlteredRangedHttp {
                body: ciphertext.clone(),
                requests: std::sync::atomic::AtomicUsize::new(0),
                alter: unchanged,
            };
            let error = fetch_tp_media_async(&oversized, &http, &Epoch, |_, _| Ok(()))
                .await
                .err()
                .unwrap();
            assert_eq!(error.to_string(), "tp_media_size_limit", "{quality:?}");
            assert_eq!(http.requests.load(std::sync::atomic::Ordering::Acquire), 0);
        }
    }
}
