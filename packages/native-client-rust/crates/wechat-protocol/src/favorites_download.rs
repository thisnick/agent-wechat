//! Favorites CDN downloads over `/downloadstorage` and `/downloadstoragev4`.
//!
//! Each range is requested with 16-byte aligned ciphertext offsets, decrypted
//! chunk-by-chunk with AES-128-ECB + PKCS#7 using the item's XML key (never
//! sent on the wire), streamed to the caller's sink, and checked strictly
//! against advertised size and MD5 whenever present. Expired CDN codes stop
//! immediately without retry; transient network, HTTP and server errors reuse
//! [`AsyncCdnSession`]'s retry, backoff and endpoint failover policy.
use super::*;
use crate::favorites::{
    is_favorite_media_expired_code, is_favorite_media_retryable_code, FavoriteDownloadDescriptor,
    FavoriteDownloadKind,
};

/// Build the TLV request fields for one Favorites storage download range.
/// Never includes `aeskey` on the wire.
pub(crate) fn favorite_download_fields(
    config: &CdnConfig,
    descriptor: &FavoriteDownloadDescriptor,
    sequence: u32,
    start: usize,
    requested_end: usize,
) -> CdnFields {
    let mut fields = shared(config, sequence, descriptor.filetype());
    for (key, value) in [
        ("apptype", 10u64),
        ("wxautostart", 0),
        ("isstorevideo", 0),
        ("nocheckaeskey", 1),
        ("enablehit", 1),
        ("existancecheck", 0),
        ("rangestart", start as u64),
        ("rangeend", requested_end as u64),
    ] {
        put(&mut fields, key, value);
    }
    fields.insert("wxmsgflag".into(), vec![]);
    fields.insert("fileid".into(), descriptor.file_id.as_bytes().to_vec());
    fields.insert("filekey".into(), descriptor.file_key.as_bytes().to_vec());
    fields
}

/// True when a non-zero Favorites download reply should be retried with the
/// session's backoff and endpoint failover policy.
fn is_retryable_favorite_reply(reply: &CdnFields, retcode: i64) -> bool {
    if is_favorite_media_expired_code(retcode) {
        return false;
    }
    is_favorite_media_retryable_code(retcode)
        || integer(reply, "isretry").ok().is_some_and(|v| v != 0)
        || integer(reply, "isoverload").ok().is_some_and(|v| v != 0)
}

/// Sans-I/O range, decryption and integrity state for one Favorites download.
struct FavoriteDownloadState<'a> {
    descriptor: &'a FavoriteDownloadDescriptor,
    path: &'static str,
    chunk_bytes: usize,
    plaintext_limit: usize,
    ciphertext_limit: usize,
    expected_ciphertext: Option<usize>,
    max_ranges: u32,
    position: usize,
    total: usize,
    decryptor: Aes128EcbDecryptor,
    plain: zeroize::Zeroizing<Vec<u8>>,
    plaintext_bytes: usize,
    plaintext_md5: Md5Hasher,
    plaintext_sha256: Sha256Hasher,
}

impl<'a> FavoriteDownloadState<'a> {
    fn new(descriptor: &'a FavoriteDownloadDescriptor, max_plaintext_bytes: usize) -> Result<Self> {
        descriptor.validate()?;
        let kind_limit = if descriptor.thumbnail || descriptor.kind == FavoriteDownloadKind::Image {
            MAX_NATIVE_UPLOAD_BYTES
        } else {
            MAX_LARGE_FILE_BYTES
        };
        let plaintext_limit = kind_limit.min(max_plaintext_bytes);
        if let Some(expected) = descriptor.expected_bytes {
            ensure!(
                expected <= plaintext_limit as u64,
                if descriptor.thumbnail || descriptor.kind == FavoriteDownloadKind::Image {
                    "image_size_limit"
                } else {
                    "Advertised media size outside limit"
                }
            );
        }
        let chunk_bytes = descriptor.chunk_bytes();
        let ciphertext_limit = (plaintext_limit / 16 + 1) * 16;
        let expected_ciphertext = descriptor
            .expected_bytes
            .map(|n| -> Result<usize> {
                let n = usize::try_from(n)?;
                Ok((n / 16 + 1) * 16)
            })
            .transpose()?;
        let max_ranges = u32::try_from(ciphertext_limit.div_ceil(chunk_bytes))?;
        Ok(Self {
            descriptor,
            path: descriptor.route_path(),
            chunk_bytes,
            plaintext_limit,
            ciphertext_limit,
            expected_ciphertext,
            max_ranges,
            position: 0,
            total: 0,
            decryptor: Aes128EcbDecryptor::new(&descriptor.aes_key)?,
            plain: zeroize::Zeroizing::new(vec![]),
            plaintext_bytes: 0,
            plaintext_md5: Md5Hasher::new()?,
            plaintext_sha256: Sha256Hasher::new()?,
        })
    }

    fn progress_snapshot(&self) -> (u64, Option<u64>) {
        (
            self.position as u64,
            (self.total > 0).then_some(self.total as u64),
        )
    }

    fn requested_end(&self) -> usize {
        if self.total == 0 {
            self.chunk_bytes - 1
        } else {
            (self.total - 1).min(self.position + self.chunk_bytes - 1)
        }
    }

    fn accept_chunk(&mut self, sequence: u32, reply: &CdnFields) -> Result<(usize, bool)> {
        let requested_end = self.requested_end();
        if reply.contains_key("seq") {
            ensure!(
                integer(reply, "seq")? == i64::from(sequence),
                "CDN download reply sequence mismatch"
            );
        }
        let start = usize::try_from(integer(reply, "rangestart")?)?;
        let end = usize::try_from(integer(reply, "rangeend")?)?;
        let size = usize::try_from(integer(reply, "totalsize")?)?;
        let data = reply
            .get("filedata")
            .ok_or_else(|| anyhow::anyhow!("Missing CDN payload"))?;
        let is_image =
            self.descriptor.thumbnail || self.descriptor.kind == FavoriteDownloadKind::Image;
        ensure!(
            size > 0 && size.is_multiple_of(16),
            "Invalid CDN ciphertext"
        );
        ensure!(
            size <= self.ciphertext_limit,
            if is_image {
                "image_size_limit"
            } else {
                "Invalid CDN ciphertext"
            }
        );
        if let Some(expected) = self.expected_ciphertext {
            ensure!(size == expected, "Advertised media size mismatch");
        }
        let done = self.position.checked_add(data.len()) == Some(size);
        // Non-final chunks must be a multiple of 16 bytes so the next
        // `rangestart` stays block-aligned for AES-128-ECB decryption.
        ensure!(
            start == self.position
                && !data.is_empty()
                && size >= self.position
                && data.len() <= size - self.position
                && end <= requested_end
                && (self.total == 0 || self.total == size)
                && end == start + data.len() - 1
                && (done || data.len().is_multiple_of(16)),
            "Inconsistent CDN range response"
        );
        self.total = size;
        self.position += data.len();
        self.plain.resize(data.len() + 16, 0);
        let count = self.decryptor.update(data, &mut self.plain)?;
        self.plaintext_bytes += count;
        ensure!(
            self.plaintext_bytes <= self.plaintext_limit,
            if is_image {
                "image_size_limit"
            } else {
                "Decoded CDN body too large"
            }
        );
        self.plaintext_md5.update(&self.plain[..count])?;
        self.plaintext_sha256.update(&self.plain[..count])?;
        Ok((count, done))
    }

    fn finalize_plaintext(&mut self) -> Result<usize> {
        ensure!(
            self.total > 0 && self.position == self.total && self.total.is_multiple_of(16),
            "CDN transfer did not finish within bound"
        );
        self.plain.resize(32, 0);
        let count = self.decryptor.finalize(&mut self.plain)?;
        self.plaintext_bytes += count;
        ensure!(self.plaintext_bytes > 0, "media_integrity_failed");
        ensure!(
            self.plaintext_bytes <= self.plaintext_limit,
            if self.descriptor.thumbnail || self.descriptor.kind == FavoriteDownloadKind::Image {
                "image_size_limit"
            } else {
                "media_integrity_failed"
            }
        );
        self.plaintext_md5.update(&self.plain[..count])?;
        self.plaintext_sha256.update(&self.plain[..count])?;
        Ok(count)
    }

    fn into_receipt(mut self) -> Result<DownloadReceipt> {
        // Check exact plaintext size whenever advertised; when MD5 is absent
        // in the XML, size is the only available server-side integrity check.
        let size_matches = self
            .descriptor
            .expected_bytes
            .map(|n| n == self.plaintext_bytes as u64);
        ensure!(
            size_matches != Some(false),
            "Advertised media size mismatch"
        );
        let digest = hex::encode(self.plaintext_md5.finish()?);
        if let Some(expected) = &self.descriptor.expected_md5 {
            ensure!(
                digest.eq_ignore_ascii_case(expected),
                "Advertised media checksum mismatch"
            );
        }
        Ok(DownloadReceipt {
            byte_length: self.plaintext_bytes as u64,
            sha256: hex::encode(self.plaintext_sha256.finish()?),
            requested_quality: self.descriptor.receipt_quality(),
            substituted_filetype: None,
            picture_format: None,
            md5: digest,
            advertised_size_matches: size_matches,
        })
    }
}

impl CdnClient {
    /// Asynchronously download a Favorites attachment into memory using
    /// `/downloadstorage` or `/downloadstoragev4`, decrypting with the item's
    /// AES-128-ECB key and checking advertised size and MD5 when present.
    ///
    /// Bounded to [`MAX_NATIVE_UPLOAD_BYTES`] (25 MiB minus 17 bytes) so
    /// in-memory downloads never buffer large files; use
    /// [`Self::download_favorite_to_with_progress_async`] to stream larger
    /// attachments.
    pub async fn download_favorite_with_progress_async(
        &self,
        descriptor: &FavoriteDownloadDescriptor,
        http: &dyn HttpTransport,
        clock: &dyn Clock,
        progress: impl FnMut(u64, Option<u64>) -> Result<()>,
    ) -> Result<DownloadedMedia> {
        let mut bytes = vec![];
        let receipt = self
            .download_favorite_bounded(
                descriptor,
                MAX_NATIVE_UPLOAD_BYTES,
                http,
                clock,
                progress,
                &mut bytes,
            )
            .await?;
        Ok(DownloadedMedia::from_receipt(receipt, bytes))
    }

    /// Asynchronously download a Favorites attachment into `sink` without
    /// buffering the whole object in memory. Bytes written to `sink` are
    /// unverified until this returns `Ok`.
    pub async fn download_favorite_to_with_progress_async(
        &self,
        descriptor: &FavoriteDownloadDescriptor,
        http: &dyn HttpTransport,
        clock: &dyn Clock,
        progress: impl FnMut(u64, Option<u64>) -> Result<()>,
        sink: &mut (impl AsyncDownloadSink + ?Sized),
    ) -> Result<DownloadReceipt> {
        self.download_favorite_bounded(
            descriptor,
            MAX_LARGE_FILE_BYTES,
            http,
            clock,
            progress,
            sink,
        )
        .await
    }

    async fn download_favorite_bounded(
        &self,
        descriptor: &FavoriteDownloadDescriptor,
        max_plaintext_bytes: usize,
        http: &dyn HttpTransport,
        clock: &dyn Clock,
        mut progress: impl FnMut(u64, Option<u64>) -> Result<()>,
        sink: &mut (impl AsyncDownloadSink + ?Sized),
    ) -> Result<DownloadReceipt> {
        let mut state = FavoriteDownloadState::new(descriptor, max_plaintext_bytes)?;
        let mut session = self.async_session(http, clock);
        let mut sequence = 0u32;
        let mut accepted_ranges = 0u32;
        loop {
            let (position, total) = state.progress_snapshot();
            progress(position, total)?;
            let reply = self
                .fetch_favorite_range(&state, &mut sequence, &mut session, &mut || {
                    progress(position, total)
                })
                .await?;
            let (count, done) = state.accept_chunk(sequence, &reply)?;
            accepted_ranges += 1;
            if count > 0 {
                sink.write_all(&state.plain[..count]).await?;
            }
            let (next_position, next_total) = state.progress_snapshot();
            progress(next_position, next_total)?;
            if done {
                break;
            }
            ensure!(
                accepted_ranges < state.max_ranges,
                "CDN transfer did not finish within bound"
            );
        }
        let count = state.finalize_plaintext()?;
        if count > 0 {
            sink.write_all(&state.plain[..count]).await?;
        }
        sink.flush().await?;
        state.into_receipt()
    }

    /// Post one Favorites download range, retrying transient server errors
    /// with the session's backoff and endpoint failover policy while stopping
    /// immediately on permanent or expired codes.
    async fn fetch_favorite_range(
        &self,
        state: &FavoriteDownloadState<'_>,
        sequence: &mut u32,
        session: &mut AsyncCdnSession<'_>,
        check_fence: &mut impl FnMut() -> Result<()>,
    ) -> Result<CdnFields> {
        let start = state.position;
        let requested_end = state.requested_end();
        let mut server_attempt = 0usize;
        loop {
            *sequence = sequence
                .checked_add(1)
                .ok_or_else(|| anyhow::anyhow!("CDN sequence overflow"))?;
            let fields = favorite_download_fields(
                &self.config,
                state.descriptor,
                *sequence,
                start,
                requested_end,
            );
            let reply = session.post(state.path, &fields, &mut *check_fence).await?;
            let retcode = integer(&reply, "retcode")?;
            if retcode == 0 {
                return Ok(reply);
            }
            if is_retryable_favorite_reply(&reply, retcode) {
                if let Some(delay) = session.backoff(server_attempt) {
                    server_attempt += 1;
                    session.switch_endpoint();
                    session.wait(delay, check_fence).await?;
                    continue;
                }
            }
            ServiceRejected::check_wide(Service::CdnDownload, retcode)?;
        }
    }
}

#[cfg(test)]
#[path = "favorites_download_tests.rs"]
mod tests;
