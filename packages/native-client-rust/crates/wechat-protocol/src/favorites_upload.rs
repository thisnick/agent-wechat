//! Favorites CDN storage uploads: `/uploadstorage` (up to 25 MiB in 128 KiB
//! chunks) and `/uploadstoragev4` (above 25 MiB up to 200 MiB, `filetype =
//! 10007`, in 512 KiB chunks).
//!
//! One sequential upload engine handles both routes, streaming AES-128-ECB +
//! PKCS#7 encryption one chunk at a time, sending one packet in flight with a
//! fresh monotonic `seq` per attempt, and enforcing the observed retry,
//! restart, backoff and wall-clock timeout rules within a single upload.
use super::*;
use crate::favorites::{
    FavoriteCdnFile, FavoriteFileDigest, FavoriteFileType, PreparedFavoriteSource,
    PreparedFavoriteUpload, FAVORITE_V4_THRESHOLD,
};
use std::future::Future;
use zeroize::Zeroizing;

/// Ciphertext bytes in one `/uploadstorage` request (`<= 25 MiB`).
const STORAGE_UPLOAD_CHUNK: usize = 128 * 1024;
/// Ciphertext bytes in one `/uploadstoragev4` request (`> 25 MiB`).
const V4_UPLOAD_CHUNK: usize = 512 * 1024;
/// CDN `filetype` carried by `/uploadstoragev4` requests.
const FAVORITE_V4_FILETYPE: u32 = 10007;
/// Per-packet HTTP timeout for `/uploadstorage`.
const STORAGE_PACKET_TIMEOUT: Duration = Duration::from_secs(10);
/// Per-packet HTTP timeout for `/uploadstoragev4`.
const V4_PACKET_TIMEOUT: Duration = Duration::from_secs(30);
/// Minimum initial wall-clock budget for one Favorites upload (4 minutes).
const TRANSFER_TIMEOUT_MIN_MS: u64 = 240_000;
/// Maximum initial wall-clock budget for one Favorites upload (15 minutes).
const TRANSFER_TIMEOUT_MAX_MS: u64 = 900_000;
/// Wall-clock budget extension applied when a reply arrives with at most this
/// much time left (2 minutes).
const TRANSFER_TIMEOUT_EXTEND_MS: u64 = 120_000;
/// Nominal rate used to size the initial wall-clock budget (`totalsize / 5120 s`).
const TRANSFER_TIMEOUT_BYTES_PER_SEC: u64 = 5120;
/// General retry cap across network and server retries (50 retries; the 51st
/// failure stops the upload).
const MAX_GENERAL_RETRIES: u32 = 50;
/// Server error cap (8 retries; the 9th server error fails the upload).
const MAX_SERVER_ERROR_ATTEMPTS: u32 = 9;
/// `-5103011` (`InvalidAuthKey`) cap (7 refreshes/retries; the 8th fails).
const MAX_AUTHKEY_ATTEMPTS: u32 = 8;
/// Exclusive upper bound on server-supplied `retrysec` (seconds).
const RETRYSEC_EXCLUSIVE_MAX: i64 = 900;
/// CDN reply code indicating an expired or rejected `authkey`.
const INVALID_AUTH_KEY: i64 = -5103011;
/// Stepped retry waits (seconds) before clamping at 10 s.
const STEPPED_BACKOFF_SECS: [u64; 13] = [1, 1, 1, 3, 3, 3, 6, 6, 6, 9, 9, 9, 10];

/// Route, wire `filetype`, chunk size and per-packet timeout selected from the
/// plaintext byte length.
#[derive(Clone, Copy, Debug)]
struct FavoriteUploadRoute {
    path: &'static str,
    filetype: u32,
    chunk_size: usize,
    packet_timeout: Duration,
}

impl FavoriteUploadRoute {
    fn for_upload(file_type: FavoriteFileType, plaintext_len: u64) -> Self {
        if plaintext_len > FAVORITE_V4_THRESHOLD as u64 {
            Self {
                path: "/uploadstoragev4",
                filetype: FAVORITE_V4_FILETYPE,
                chunk_size: V4_UPLOAD_CHUNK,
                packet_timeout: V4_PACKET_TIMEOUT,
            }
        } else {
            Self {
                path: "/uploadstorage",
                filetype: file_type.code(),
                chunk_size: STORAGE_UPLOAD_CHUNK,
                packet_timeout: STORAGE_PACKET_TIMEOUT,
            }
        }
    }
}

/// Ciphertext provider for one Favorites upload: either an already-encrypted
/// in-memory slice ([`PreparedFavoriteUpload`]) or a streaming plaintext
/// [`AsyncUploadSource`] ([`PreparedFavoriteSource`]).
enum FavoriteCipherSource<'a> {
    Encrypted(&'a [u8]),
    Streaming {
        source: &'a dyn AsyncUploadSource,
        aes_key: &'a [u8],
        plaintext_len: u64,
    },
}

impl FavoriteCipherSource<'_> {
    async fn read_ciphertext_chunk(
        &self,
        start: u64,
        len: usize,
        totalsize: u64,
    ) -> Result<Vec<u8>> {
        match *self {
            Self::Encrypted(encrypted) => {
                let start = usize::try_from(start)?;
                let end = start
                    .checked_add(len)
                    .ok_or_else(|| anyhow::anyhow!("Favorites upload range overflow"))?;
                ensure!(end <= encrypted.len(), "Invalid upload range");
                Ok(encrypted[start..end].to_vec())
            }
            Self::Streaming {
                source,
                aes_key,
                plaintext_len,
            } => {
                let end = start + len as u64;
                let plain_read = end.min(plaintext_len).saturating_sub(start) as usize;
                let mut plain = Zeroizing::new(vec![0u8; len]);
                if plain_read > 0 {
                    source.read_at(start, &mut plain[..plain_read]).await?;
                }
                if end == totalsize {
                    // PKCS#7 padding fills the remaining 1..=16 bytes of the
                    // final cipher block; for exact chunk multiples this is the
                    // standalone 16-byte `[0x10; 16]` spillover chunk.
                    let pad = (totalsize - plaintext_len) as u8;
                    plain[plain_read..].fill(pad);
                }
                let mut encrypted = crate::crypto::aes_128_ecb_encrypt_no_pad(aes_key, &plain)?;
                ensure!(encrypted.len() == len, "Invalid upload range");
                Ok(std::mem::take(&mut *encrypted))
            }
        }
    }
}

/// Shared upload metadata independent of how ciphertext chunks are produced.
struct FavoriteUploadMeta<'a> {
    file_type: FavoriteFileType,
    file_key: &'a str,
    key_hex: String,
    digest: &'a FavoriteFileDigest,
    totalsize: u64,
}

/// Fields for one Favorites storage upload request carrying `chunk`, the
/// ciphertext that starts at `start`. On an exact-multiple 16-byte padding-only
/// spillover chunk (`start == rawtotalsize`), `filedatamd5` is omitted while
/// `blockmd5` is still sent.
fn storage_upload_fields(
    conf: &CdnConfig,
    meta: &FavoriteUploadMeta<'_>,
    route: FavoriteUploadRoute,
    sequence: u32,
    start: u64,
    chunk: Vec<u8>,
) -> Result<CdnFields> {
    let plaintext_len = u64::from(meta.digest.size);
    ensure!(
        sequence > 0 && !chunk.is_empty() && chunk.len() <= route.chunk_size,
        "Invalid upload range"
    );
    let end = start + chunk.len() as u64 - 1;
    ensure!(end < meta.totalsize, "Invalid upload range");
    let mut fields = shared(conf, sequence, route.filetype);
    for (key, value) in [
        ("apptype", 10),
        ("isstorevideo", 0),
        ("hasthumb", 0),
        ("nocheckaeskey", 1),
        ("enablehit", 0),
        ("existancecheck", 0),
        ("totalsize", meta.totalsize),
        ("rawtotalsize", plaintext_len),
        ("thumbtotalsize", 0),
        ("rawthumbsize", 0),
        ("encthumbcrc", 0),
        ("advideoflag", 0),
        ("rangestart", start),
        ("rangeend", end),
    ] {
        put(&mut fields, key, value);
    }
    let chunk_md5 = hex::encode(md5(&chunk));
    let is_padding_only = start == plaintext_len;
    for (key, value) in [
        ("filekey", meta.file_key),
        ("filemd5", meta.digest.full_md5.as_str()),
        ("rawfilemd5", meta.digest.full_md5.as_str()),
        ("blockmd5", chunk_md5.as_str()),
    ] {
        fields.insert(key.into(), value.as_bytes().to_vec());
    }
    if !is_padding_only {
        fields.insert("filedatamd5".into(), chunk_md5.into_bytes());
    }
    fields.insert("rawthumbmd5".into(), vec![]);
    fields.insert("filedata".into(), chunk);
    Ok(fields)
}

fn is_overload_retcode(code: i64) -> bool {
    matches!(code, -5102902 | -5202156 | -5202157)
}

fn is_fast_retry_retcode(code: i64) -> bool {
    matches!(
        code,
        -5103179 | -5103202 | -5103205 | -5103211 | -5103215 | -5103216 | -5103217
    )
}

fn is_retryable_upload_retcode(code: i64) -> bool {
    is_fast_retry_retcode(code) || matches!(code, -5103100 | -5202163)
}

fn keeps_progress_on_server_error(code: i64) -> bool {
    matches!(code, -5103100 | -5103216)
}

fn stepped_backoff(step: u32) -> Duration {
    let idx = step.saturating_sub(1) as usize;
    let secs = STEPPED_BACKOFF_SECS.get(idx).copied().unwrap_or(10);
    Duration::from_secs(secs)
}

fn initial_transfer_timeout_ms(totalsize: u64) -> u64 {
    (totalsize / TRANSFER_TIMEOUT_BYTES_PER_SEC)
        .saturating_mul(1000)
        .clamp(TRANSFER_TIMEOUT_MIN_MS, TRANSFER_TIMEOUT_MAX_MS)
}

fn optional_integer(fields: &CdnFields, key: &str) -> Result<Option<i64>> {
    match fields.get(key) {
        None => Ok(None),
        Some(raw) if raw.is_empty() => Ok(None),
        Some(_) => integer(fields, key).map(Some),
    }
}

fn valid_file_id(raw: &[u8]) -> Result<Option<String>> {
    if raw.is_empty() {
        return Ok(None);
    }
    let value = std::str::from_utf8(raw)?;
    ensure!(
        value.len() <= 4096
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_@.+/=".contains(&b)),
        "Invalid uploaded file identifier"
    );
    Ok(Some(value.to_owned()))
}

fn check_deadline_with_delay(
    clock: &dyn Clock,
    start_ms: u64,
    budget_ms: u64,
    delay: Duration,
) -> Result<()> {
    let deadline_ms = start_ms.saturating_add(budget_ms);
    let delay_ms = u64::try_from(delay.as_millis()).unwrap_or(u64::MAX);
    let wake_ms = clock.monotonic_ms().saturating_add(delay_ms);
    ensure!(wake_ms < deadline_ms, "Favorites CDN upload timed out");
    Ok(())
}

fn check_deadline(clock: &dyn Clock, start_ms: u64, budget_ms: u64) -> Result<()> {
    check_deadline_with_delay(clock, start_ms, budget_ms, Duration::ZERO)
}

/// Mutable retry counters carried across one Favorites upload.
#[derive(Default)]
struct RetryCounters {
    total_retries: u32,
    server_errors: u32,
    authkey_errors: u32,
    backoff_step: u32,
}

impl RetryCounters {
    fn next_stepped_wait(&mut self) -> Duration {
        self.backoff_step = self.backoff_step.saturating_add(1);
        stepped_backoff(self.backoff_step)
    }

    fn server_retry_wait(&mut self, reply: &CdnFields, retcode: i64) -> Result<Duration> {
        if let Some(sec) = optional_integer(reply, "retrysec")? {
            if (0..RETRYSEC_EXCLUSIVE_MAX).contains(&sec) {
                self.backoff_step = self.backoff_step.saturating_add(1);
                return Ok(Duration::from_secs(sec as u64));
            }
        }
        if is_fast_retry_retcode(retcode) {
            self.backoff_step = 0;
            return Ok(Duration::ZERO);
        }
        Ok(self.next_stepped_wait())
    }
}

enum ReplyAction {
    Complete(String),
    Acked,
    RefreshAuthKey {
        delay: Duration,
    },
    RetryServer {
        delay: Duration,
        reset_progress: bool,
    },
}

fn classify_favorite_reply(
    reply: &CdnFields,
    sequence: u32,
    start: u64,
    end: u64,
    can_refresh_authkey: bool,
    counters: &mut RetryCounters,
) -> Result<ReplyAction> {
    let retcode = integer(reply, "retcode")?;
    let overload = optional_integer(reply, "isoverload")?.unwrap_or(0) != 0;
    if overload || is_overload_retcode(retcode) {
        bail!("Favorites CDN overloaded (retcode {retcode})");
    }
    let retrans = optional_integer(reply, "retrans")?.unwrap_or(0) == 1;
    if retcode == INVALID_AUTH_KEY {
        if !can_refresh_authkey {
            ServiceRejected::check_wide(Service::CdnUpload, retcode)?;
        }
        counters.authkey_errors += 1;
        counters.total_retries += 1;
        if counters.authkey_errors >= MAX_AUTHKEY_ATTEMPTS
            || counters.total_retries > MAX_GENERAL_RETRIES
        {
            ServiceRejected::check_wide(Service::CdnUpload, retcode)?;
        }
        let delay = counters.server_retry_wait(reply, retcode)?;
        return Ok(ReplyAction::RefreshAuthKey { delay });
    }
    if retcode != 0 || retrans {
        let retryable = match optional_integer(reply, "isretry")? {
            Some(0) => false,
            Some(_) => true,
            None => retrans || is_retryable_upload_retcode(retcode),
        };
        if !retryable {
            if retcode != 0 {
                ServiceRejected::check_wide(Service::CdnUpload, retcode)?;
            }
            bail!("Favorites CDN refused retry");
        }
        counters.server_errors += 1;
        counters.total_retries += 1;
        if counters.server_errors >= MAX_SERVER_ERROR_ATTEMPTS
            || counters.total_retries > MAX_GENERAL_RETRIES
        {
            if retcode != 0 {
                ServiceRejected::check_wide(Service::CdnUpload, retcode)?;
            }
            bail!("Favorites CDN server retries exhausted");
        }
        let reset_progress = retrans || !keeps_progress_on_server_error(retcode);
        let delay = counters.server_retry_wait(reply, retcode)?;
        return Ok(ReplyAction::RetryServer {
            delay,
            reset_progress,
        });
    }
    for (key, expected) in [
        ("seq", u64::from(sequence)),
        ("rangestart", start),
        ("rangeend", end),
    ] {
        if reply.contains_key(key) {
            ensure!(
                u64::try_from(integer(reply, key)?)? == expected,
                "CDN upload correlation mismatch"
            );
        }
    }
    if let Some(raw) = reply.get("fileid") {
        if let Some(file_id) = valid_file_id(raw)? {
            return Ok(ReplyAction::Complete(file_id));
        }
    }
    Ok(ReplyAction::Acked)
}

async fn upload_favorite_engine<F, Fut>(
    client: &CdnClient,
    meta: FavoriteUploadMeta<'_>,
    cipher: FavoriteCipherSource<'_>,
    http: &dyn HttpTransport,
    clock: &dyn Clock,
    mut refresh_config: Option<F>,
) -> Result<FavoriteCdnFile>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<CdnConfig>>,
{
    let route = FavoriteUploadRoute::for_upload(meta.file_type, u64::from(meta.digest.size));
    let chunk_count = usize::try_from(meta.totalsize.div_ceil(route.chunk_size as u64))?;
    let mut config = client.config.clone();
    let mut session = client.async_session(http, clock);
    let mut acked = vec![false; chunk_count];
    let mut counters = RetryCounters::default();
    let mut next_sequence = 1u32;
    let mut ip_index = session.current_ip();
    let mut retried_same_ip = false;
    let mut close_connection = session.take_force_close();
    let start_ms = clock.monotonic_ms();
    let mut budget_ms = initial_transfer_timeout_ms(meta.totalsize);

    while let Some(chunk_idx) = acked.iter().position(|&done| !done) {
        check_deadline(clock, start_ms, budget_ms)?;
        let start = (chunk_idx as u64) * (route.chunk_size as u64);
        let len = (meta.totalsize - start).min(route.chunk_size as u64) as usize;
        let end = start + len as u64 - 1;
        let sequence = next_sequence;
        next_sequence = next_sequence
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("Favorites CDN sequence exhausted"))?;
        let chunk = cipher
            .read_ciphertext_chunk(start, len, meta.totalsize)
            .await?;
        let fields = storage_upload_fields(&config, &meta, route, sequence, start, chunk)?;
        let (_, body) = cdn_request_body(route.path, &fields, config.uin, session.endpoints())?;
        let ip = session.ip(ip_index);

        match post_cdn_once(
            http,
            route.packet_timeout,
            ip,
            route.path.to_owned(),
            sequence,
            body,
            close_connection,
        )
        .await
        {
            Ok(reply) => {
                match classify_favorite_reply(
                    &reply,
                    sequence,
                    start,
                    end,
                    refresh_config.is_some(),
                    &mut counters,
                )? {
                    ReplyAction::Complete(file_id) => {
                        session.mark_ip_success(ip_index);
                        return Ok(FavoriteCdnFile {
                            url: file_id,
                            key: meta.key_hex,
                            digest: meta.digest.clone(),
                        });
                    }
                    ReplyAction::Acked => {
                        session.mark_ip_success(ip_index);
                        retried_same_ip = false;
                        close_connection = false;
                        let now_ms = clock.monotonic_ms();
                        let deadline_ms = start_ms.saturating_add(budget_ms);
                        if now_ms < deadline_ms
                            && deadline_ms - now_ms <= TRANSFER_TIMEOUT_EXTEND_MS
                        {
                            budget_ms = budget_ms.saturating_add(TRANSFER_TIMEOUT_EXTEND_MS);
                        }
                        acked[chunk_idx] = true;
                    }
                    ReplyAction::RefreshAuthKey { delay } => {
                        check_deadline(clock, start_ms, budget_ms)?;
                        let refresh = refresh_config
                            .as_mut()
                            .ok_or_else(|| anyhow::anyhow!("Missing CDN config refresher"))?;
                        let fresh = refresh().await?;
                        fresh.validate()?;
                        config = fresh;
                        session.update_endpoints(&config.server_ips);
                        ip_index = session.current_ip();
                        retried_same_ip = false;
                        close_connection = session.take_force_close();
                        acked.fill(false);
                        if !delay.is_zero() {
                            check_deadline_with_delay(clock, start_ms, budget_ms, delay)?;
                            clock.sleep(delay).await;
                        }
                    }
                    ReplyAction::RetryServer {
                        delay,
                        reset_progress,
                    } => {
                        if reset_progress {
                            acked.fill(false);
                        }
                        ip_index = session.switch_endpoint_from(ip_index);
                        retried_same_ip = false;
                        close_connection = session.take_force_close();
                        if !delay.is_zero() {
                            check_deadline_with_delay(clock, start_ms, budget_ms, delay)?;
                            clock.sleep(delay).await;
                        }
                    }
                }
            }
            Err(PostAttemptError::Fatal(error)) => return Err(error),
            Err(PostAttemptError::Retryable {
                error,
                prefer_failover,
            }) => {
                counters.total_retries += 1;
                if counters.total_retries > MAX_GENERAL_RETRIES {
                    return Err(error);
                }
                ip_index = session.choose_retry_ip(ip_index, prefer_failover, &mut retried_same_ip);
                close_connection = true;
                let delay = counters.next_stepped_wait();
                check_deadline_with_delay(clock, start_ms, budget_ms, delay)?;
                clock.sleep(delay).await;
            }
        }
    }

    bail!("CDN upload returned no file identifier")
}

impl AsyncCdnSession<'_> {
    /// Replace the active CDN endpoints after a refreshed [`CdnConfig`] and
    /// force a fresh connection on the next request.
    fn update_endpoints(&mut self, server_ips: &[Ipv4Addr]) {
        let mut endpoints = Vec::with_capacity(server_ips.len());
        for ip in server_ips {
            if !endpoints.contains(ip) {
                endpoints.push(*ip);
            }
        }
        if !endpoints.is_empty() {
            self.endpoints = endpoints;
            self.ip_cooldown_until_ms = vec![0; self.endpoints.len()];
            self.current_ip = 0;
            self.had_success_on_current_ip = false;
            self.force_close_next = true;
        }
    }
}

impl CdnClient {
    /// Asynchronously upload one in-memory file to the Favorites CDN storage:
    /// `POST /uploadstorage` in 128 KiB ciphertext chunks (up to
    /// [`FAVORITE_V4_THRESHOLD`], 25 MiB). The reply gives only the CDN file
    /// ID; the item's XML names it with the upload's own key. To stream larger
    /// files up to 200 MiB through `/uploadstoragev4`, use
    /// [`Self::upload_favorite_source_async`].
    pub async fn upload_favorite_async(
        &self,
        prepared: &PreparedFavoriteUpload,
        http: &dyn HttpTransport,
        clock: &dyn Clock,
    ) -> Result<FavoriteCdnFile> {
        prepared.validate()?;
        let meta = FavoriteUploadMeta {
            file_type: prepared.file_type,
            file_key: &prepared.file_key,
            key_hex: prepared.key_hex(),
            digest: &prepared.digest,
            totalsize: prepared.encrypted.len() as u64,
        };
        let none: Option<fn() -> std::future::Ready<Result<CdnConfig>>> = None;
        upload_favorite_engine(
            self,
            meta,
            FavoriteCipherSource::Encrypted(&prepared.encrypted),
            http,
            clock,
            none,
        )
        .await
    }

    /// Asynchronously stream one file from a [`PreparedFavoriteSource`] to the
    /// Favorites CDN storage without buffering the whole file in memory.
    ///
    /// Files up to [`FAVORITE_V4_THRESHOLD`] (25 MiB) upload through
    /// `/uploadstorage` in 128 KiB chunks (10 s per-packet timeout); larger
    /// files up to 200 MiB upload through `/uploadstoragev4`
    /// (`filetype = 10007`) in 512 KiB chunks (30 s per-packet timeout).
    pub async fn upload_favorite_source_async(
        &self,
        prepared: &PreparedFavoriteSource,
        http: &dyn HttpTransport,
        clock: &dyn Clock,
    ) -> Result<FavoriteCdnFile> {
        prepared.validate()?;
        let meta = FavoriteUploadMeta {
            file_type: prepared.file_type,
            file_key: &prepared.file_key,
            key_hex: prepared.key_hex(),
            digest: &prepared.digest,
            totalsize: prepared.encrypted_len(),
        };
        let none: Option<fn() -> std::future::Ready<Result<CdnConfig>>> = None;
        upload_favorite_engine(
            self,
            meta,
            FavoriteCipherSource::Streaming {
                source: prepared.source(),
                aes_key: &prepared.aes_key,
                plaintext_len: u64::from(prepared.digest.size),
            },
            http,
            clock,
            none,
        )
        .await
    }

    /// Like [`Self::upload_favorite_source_async`], but refreshes [`CdnConfig`]
    /// through `refresh_config` on `-5103011` (`InvalidAuthKey`) up to 7 times
    /// (failing on the 8th), restarting from chunk 0 with the same AES key and
    /// `filekey`.
    pub async fn upload_favorite_source_with_refresh_async<F, Fut>(
        &self,
        prepared: &PreparedFavoriteSource,
        http: &dyn HttpTransport,
        clock: &dyn Clock,
        refresh_config: F,
    ) -> Result<FavoriteCdnFile>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = Result<CdnConfig>>,
    {
        prepared.validate()?;
        let meta = FavoriteUploadMeta {
            file_type: prepared.file_type,
            file_key: &prepared.file_key,
            key_hex: prepared.key_hex(),
            digest: &prepared.digest,
            totalsize: prepared.encrypted_len(),
        };
        upload_favorite_engine(
            self,
            meta,
            FavoriteCipherSource::Streaming {
                source: prepared.source(),
                aes_key: &prepared.aes_key,
                plaintext_len: u64::from(prepared.digest.size),
            },
            http,
            clock,
            Some(refresh_config),
        )
        .await
    }
}

#[cfg(test)]
#[path = "favorites_upload_tests.rs"]
mod tests;
