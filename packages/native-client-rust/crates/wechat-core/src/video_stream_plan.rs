//! Shared range planner, cache entry types, download sink, and error mapping
//! for on-demand regular-video HTTP Range streaming.
use crate::media_types::MediaAsset;
use crate::moments_media::{
    etag_matches, parse_byte_range_u64, MomentMediaRangeRequest, MomentMediaStream,
    MomentStreamBody,
};
use crate::runtime::SessionFence;
use crate::Core;
use anyhow::{bail, ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use wechat_error::codes;
use wechat_profile::CachedBytes;
use wechat_protocol::favorites::{is_favorite_media_expired_code, FavoriteDownloadDescriptor};
use wechat_protocol::media::{
    AsyncDownloadSink, CdnConfig, CdnRangeProbe, LargeCdnRoute, MediaDescriptor, MediaQuality,
    TpMediaDescriptor, MAX_CDN_TRANSFER_BYTES,
};
use wechat_protocol::moments::{SnsCdnRoutes, SnsVideoRangeProbe};
use wechat_protocol::transport::{Clock, TransportError, TransportFuture};
use wechat_protocol::{CdnHttpStatus, Service, ServiceRejected};

pub(crate) const REGULAR_VIDEO_TTL: Duration = Duration::from_secs(5 * 60);
pub(crate) const MAX_CACHED_REGULAR_VIDEOS: usize = 32;
pub(crate) const CDN_RANGE_TIMEOUT: Duration = Duration::from_secs(60);
pub(crate) const STREAM_CHANNEL_CAPACITY: usize = 4;

/// Cache key for ephemeral in-memory regular-video range probes.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum RegularVideoKey {
    Asset(String),
    MomentVideo { tid: u64, index: usize },
}

/// Ephemeral in-memory probe state for one uncached regular video. Never
/// persisted to disk and cleared whenever an account leaves its active session.
#[derive(Clone)]
pub(crate) enum CachedRegularVideo {
    Cdn {
        fence: SessionFence,
        config: Arc<CdnConfig>,
        probe: Arc<CdnRangeProbe>,
        effective_quality: Option<MediaQuality>,
        resolved_at: Instant,
        last_used_at: Instant,
    },
    TpHttp {
        fence: SessionFence,
        probe: Arc<CdnRangeProbe>,
        resolved_at: Instant,
        last_used_at: Instant,
    },
    MomentVideo {
        fence: SessionFence,
        probe: Arc<SnsVideoRangeProbe>,
        routes: Option<Arc<SnsCdnRoutes>>,
        resolved_at: Instant,
        last_used_at: Instant,
    },
}

impl CachedRegularVideo {
    pub(crate) fn fence(&self) -> &SessionFence {
        match self {
            Self::Cdn { fence, .. }
            | Self::TpHttp { fence, .. }
            | Self::MomentVideo { fence, .. } => fence,
        }
    }

    pub(crate) fn resolved_at(&self) -> Instant {
        match self {
            Self::Cdn { resolved_at, .. }
            | Self::TpHttp { resolved_at, .. }
            | Self::MomentVideo { resolved_at, .. } => *resolved_at,
        }
    }

    pub(crate) fn last_used_at(&self) -> Instant {
        match self {
            Self::Cdn { last_used_at, .. }
            | Self::TpHttp { last_used_at, .. }
            | Self::MomentVideo { last_used_at, .. } => *last_used_at,
        }
    }

    pub(crate) fn touch(&mut self, now: Instant) {
        match self {
            Self::Cdn { last_used_at, .. }
            | Self::TpHttp { last_used_at, .. }
            | Self::MomentVideo { last_used_at, .. } => *last_used_at = now,
        }
    }
}

/// Uncached streamable video asset plan resolved from `media_assets`.
pub(crate) enum StreamableVideoAsset {
    Channels(wechat_protocol::ChannelsPost),
    Cdn {
        descriptor: MediaDescriptor,
        retry: Option<MediaQuality>,
        content_type: String,
    },
    FavoriteCdn {
        descriptor: FavoriteDownloadDescriptor,
        content_type: String,
    },
    TpHttp {
        descriptor: TpMediaDescriptor,
        content_type: String,
    },
}

/// Resolved range-stream fetch parameters after evaluating conditional headers.
pub(crate) struct StreamRangeFetch {
    pub(crate) start: u64,
    pub(crate) end: u64,
    pub(crate) response_range: Option<(u64, u64)>,
    pub(crate) total_bytes: u64,
    pub(crate) etag: String,
    pub(crate) content_type: String,
}

/// Unified HTTP range decision when exact total byte length is known.
pub(crate) enum KnownRangePlan {
    NotModified {
        etag: String,
    },
    RangeNotSatisfiable {
        total_bytes: u64,
        etag: String,
    },
    Head {
        total_bytes: u64,
        range: Option<(u64, u64)>,
        etag: String,
        content_type: String,
    },
    Stream(StreamRangeFetch),
}

/// Shared planner enforcing `HEAD`/`GET` consistency, `If-None-Match` 304,
/// `If-Range`, `416`, and always-`206` on every satisfiable `Range` header
/// (including open-ended `bytes=0-`).
pub(crate) fn plan_known_total_range(
    total_bytes: u64,
    etag: String,
    content_type: String,
    req: &MomentMediaRangeRequest,
) -> KnownRangePlan {
    if req
        .if_none_match
        .as_deref()
        .is_some_and(|header| etag_matches(header, &etag))
    {
        return KnownRangePlan::NotModified { etag };
    }
    let use_range = req.range.is_some()
        && req
            .if_range
            .as_deref()
            .is_none_or(|value| value.trim() == etag);
    let selected = if use_range {
        let Some(bounds) =
            parse_byte_range_u64(req.range.as_deref().unwrap_or_default(), total_bytes)
        else {
            return KnownRangePlan::RangeNotSatisfiable { total_bytes, etag };
        };
        Some(bounds)
    } else {
        None
    };
    if req.head_only {
        return KnownRangePlan::Head {
            total_bytes,
            range: selected,
            etag,
            content_type,
        };
    }
    let (start, end) = selected.unwrap_or((0, total_bytes.saturating_sub(1)));
    KnownRangePlan::Stream(StreamRangeFetch {
        start,
        end,
        response_range: selected,
        total_bytes,
        etag,
        content_type,
    })
}

pub(crate) fn finish_non_streaming_plan(
    plan: KnownRangePlan,
) -> std::result::Result<StreamRangeFetch, MomentMediaStream> {
    match plan {
        KnownRangePlan::NotModified { etag } => Err(MomentMediaStream::NotModified { etag }),
        KnownRangePlan::RangeNotSatisfiable { total_bytes, etag } => {
            Err(MomentMediaStream::RangeNotSatisfiable { total_bytes, etag })
        }
        KnownRangePlan::Head {
            total_bytes,
            range,
            etag,
            content_type,
        } => {
            let (_tx, rx) = tokio::sync::mpsc::channel(1);
            Err(MomentMediaStream::Stream(MomentStreamBody {
                content_type,
                byte_length: Some(total_bytes),
                range,
                etag,
                rx,
            }))
        }
        KnownRangePlan::Stream(fetch) => Ok(fetch),
    }
}

/// Sink that buffers the first `wait_chunks` non-empty chunks into the bounded
/// `mpsc` channel before resolving `ready_tx`, letting callers catch
/// `RangeUnsupported`, stale authkeys, or stale routes *before* committing
/// HTTP `206 Partial Content` headers.
pub(crate) struct FirstChunkDownloadSink {
    ready_tx: Option<tokio::sync::oneshot::Sender<Result<()>>>,
    tx: tokio::sync::mpsc::Sender<std::io::Result<Vec<u8>>>,
    wait_chunks: usize,
    seen_chunks: usize,
}

impl FirstChunkDownloadSink {
    pub(crate) fn new(
        ready_tx: tokio::sync::oneshot::Sender<Result<()>>,
        tx: tokio::sync::mpsc::Sender<std::io::Result<Vec<u8>>>,
        wait_chunks: usize,
    ) -> Self {
        Self {
            ready_tx: Some(ready_tx),
            tx,
            wait_chunks: wait_chunks.clamp(1, STREAM_CHANNEL_CAPACITY),
            seen_chunks: 0,
        }
    }

    pub(crate) async fn finish(mut self, result: Result<u64>, on_midstream_err: impl FnOnce()) {
        match result {
            Ok(_) => {
                if let Some(ready_tx) = self.ready_tx.take() {
                    let _ = ready_tx.send(Ok(()));
                }
            }
            Err(err) => {
                if err.downcast_ref::<DownstreamClosed>().is_some() {
                    return;
                }
                if let Some(ready_tx) = self.ready_tx.take() {
                    let _ = ready_tx.send(Err(err));
                } else {
                    on_midstream_err();
                    let _ = self
                        .tx
                        .send(Err(std::io::Error::other(err.to_string())))
                        .await;
                }
            }
        }
    }
}

#[derive(Debug)]
pub(crate) struct DownstreamClosed;
impl std::fmt::Display for DownstreamClosed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("downstream_closed")
    }
}
impl std::error::Error for DownstreamClosed {}

impl AsyncDownloadSink for FirstChunkDownloadSink {
    fn write_all<'a>(&'a mut self, bytes: &'a [u8]) -> TransportFuture<'a, Result<()>> {
        let owned = bytes.to_vec();
        Box::pin(async move {
            if owned.is_empty() {
                return Ok(());
            }
            self.tx
                .send(Ok(owned))
                .await
                .map_err(|_| anyhow::Error::new(DownstreamClosed))?;
            self.seen_chunks += 1;
            if self.seen_chunks >= self.wait_chunks {
                if let Some(ready_tx) = self.ready_tx.take() {
                    let _ = ready_tx.send(Ok(()));
                }
            }
            Ok(())
        })
    }

    fn flush(&mut self) -> TransportFuture<'_, Result<()>> {
        if let Some(ready_tx) = self.ready_tx.take() {
            let _ = ready_tx.send(Ok(()));
        }
        Box::pin(async { Ok(()) })
    }
}

/// Spawn `drive` with a [`FirstChunkDownloadSink`] and wait for the initial
/// upstream slice before returning [`MomentMediaStream::Stream`], so callers
/// catch `RangeUnsupported`, stale authkeys, or stale routes *before*
/// committing HTTP `206 Partial Content` headers.
pub(crate) async fn open_first_chunk_stream<F, Fut>(
    fetch: StreamRangeFetch,
    prefix_len: u64,
    on_midstream_err: impl FnOnce() + Send + 'static,
    drive: F,
) -> Result<MomentMediaStream>
where
    F: FnOnce(FirstChunkDownloadSink) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = (FirstChunkDownloadSink, Result<u64>)> + Send + 'static,
{
    let wait_chunks = if fetch.start < prefix_len && fetch.end >= prefix_len {
        2
    } else {
        1
    };
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let (tx, rx) = tokio::sync::mpsc::channel(STREAM_CHANNEL_CAPACITY);
    let sink = FirstChunkDownloadSink::new(ready_tx, tx, wait_chunks);
    tokio::spawn(async move {
        let (sink, res) = drive(sink).await;
        sink.finish(res, on_midstream_err).await;
    });
    ready_rx
        .await
        .map_err(|_| anyhow::anyhow!("video stream task stopped"))??;
    Ok(MomentMediaStream::Stream(MomentStreamBody {
        content_type: fetch.content_type,
        byte_length: Some(fetch.total_bytes),
        range: fetch.response_range,
        etag: fetch.etag,
        rx,
    }))
}

pub(crate) struct WallClock;
impl Clock for WallClock {
    fn unix_time_secs(&self) -> Result<u32> {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        Ok(u32::try_from(secs).unwrap_or(u32::MAX))
    }

    fn unix_time_ms(&self) -> Result<u64> {
        Ok(SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64)
    }

    fn monotonic_ms(&self) -> u64 {
        0
    }

    fn sleep(&self, duration: Duration) -> TransportFuture<'_, ()> {
        Box::pin(tokio::time::sleep(duration))
    }
}

pub(crate) fn map_cdn_stream_error(error: anyhow::Error) -> anyhow::Error {
    if let Some(rejected) = ServiceRejected::find(&error) {
        if rejected.service == Service::CdnDownload
            && is_favorite_media_expired_code(i64::from(rejected.code))
        {
            return error.context(codes::MEDIA_EXPIRED);
        }
    }
    if error.chain().any(|cause| {
        matches!(
            cause.downcast_ref::<TransportError>(),
            Some(
                TransportError::Disconnected
                    | TransportError::Timeout
                    | TransportError::Interrupted
            )
        )
    }) {
        return error.context(codes::TRANSPORT_UNAVAILABLE);
    }
    error
}

/// Translate Channels streaming errors emitted for `/v1/accounts/{a}/media/{id}/content`
/// out of the `moments_media_*` error family into the `media_*` / `channels_*` family.
pub(crate) fn map_chat_channels_error(error: anyhow::Error) -> anyhow::Error {
    if codes::CHANNELS_UNSUPPORTED_MEDIA.is_in(&error) {
        return error.context(codes::CHANNELS_UNSUPPORTED_MEDIA);
    }
    if codes::MOMENT_MEDIA_UNAVAILABLE.is(&error) {
        return error.context(codes::MEDIA_NOT_AVAILABLE);
    }
    if codes::MOMENTS_MEDIA_INTEGRITY_FAILED.is(&error) {
        return error.context(codes::MEDIA_INTEGRITY_FAILED);
    }
    if codes::MOMENTS_MEDIA_DOWNLOAD_FAILED.is(&error) {
        return error.context(codes::TRANSPORT_UNAVAILABLE);
    }
    error
}

pub(crate) fn is_stale_cdn_config_error(error: &anyhow::Error) -> bool {
    if let Some(rejected) = ServiceRejected::find(error) {
        if is_favorite_media_expired_code(i64::from(rejected.code)) {
            return false;
        }
        return true;
    }
    CdnHttpStatus::find(error).is_some()
}

pub(crate) fn cached_bytes_from_plain(bytes: Vec<u8>, content_type: String) -> CachedBytes {
    let sha256 = format!("{:x}", Sha256::digest(&bytes));
    CachedBytes {
        media_type: content_type,
        sha256,
        bytes,
        source_database: "stream_fallback".into(),
        source_table: "media".into(),
    }
}

pub(crate) fn cdn_route_for_descriptor(descriptor: &MediaDescriptor) -> Option<LargeCdnRoute> {
    if descriptor.quality == MediaQuality::LargeFile {
        Some(LargeCdnRoute::Download)
    } else if descriptor.quality == MediaQuality::Video
        && descriptor
            .expected_bytes
            .is_some_and(|size| size > MAX_CDN_TRANSFER_BYTES as u64)
    {
        Some(LargeCdnRoute::VideoDownload)
    } else {
        None
    }
}

impl Core {
    /// Re-verify `fence` against stored account state after an unlocked probe
    /// so logout, disconnect, rebind, or removal never repopulates RAM caches.
    pub(crate) async fn verify_session_fence(
        self: &Arc<Self>,
        account: &str,
        fence: &SessionFence,
    ) -> Result<()> {
        let a = account.to_owned();
        let check = fence.clone();
        self.read(account, move |core| {
            core.session_state(&a, &check).map(|_| ())
        })
        .await
    }

    /// Reconcile `AccountState` after an unlocked `resolve_cdn_config` or
    /// `resolve_channels_media` call that may have renewed the session on `-13`.
    pub(crate) fn reconcile_stream_resolve_state(
        &self,
        account: &str,
        fence: &SessionFence,
        expected: &[u8],
        desired: Option<&[u8]>,
        before: &[u8],
        state: &mut wechat_protocol::AccountState,
    ) -> Result<SessionFence> {
        let state_auth = crate::runtime::authorization(state)?;
        let after = zeroize::Zeroizing::new(serde_json::to_vec(state)?);
        if state_auth == fence.authorization {
            let current = self.session_state(account, fence)?;
            if after.as_slice() != before {
                let current_bytes = zeroize::Zeroizing::new(serde_json::to_vec(&current)?);
                if after.as_slice() != current_bytes.as_slice() {
                    self.save_network_state(account, state, expected, fence, desired)?;
                }
            }
            return Ok(fence.clone());
        }
        ensure!(
            self.store.runtime(account, "logout-epoch")? == fence.logout_epoch
                && self.store.runtime(account, "logged-out")?.is_none(),
            codes::SESSION_SUPERSEDED
        );
        let current = self.account_state(account)?;
        let current_auth = crate::runtime::authorization(&current)?;
        ensure!(
            current_auth == state_auth || current_auth == fence.authorization,
            codes::SESSION_SUPERSEDED
        );
        let effective_fence = SessionFence {
            authorization: state_auth,
            logout_epoch: fence.logout_epoch.clone(),
        };
        let current_bytes = zeroize::Zeroizing::new(serde_json::to_vec(&current)?);
        if after.as_slice() != current_bytes.as_slice() {
            let cas_expected = self
                .store
                .runtime(account, "account-state")?
                .context(codes::AUTH_REQUIRED)?;
            let cas_fence = if current_auth == state_auth {
                &effective_fence
            } else {
                fence
            };
            self.save_network_state(account, state, &cas_expected, cas_fence, desired)?;
        }
        Ok(effective_fence)
    }

    /// Fallback when a carrier rejects out-of-order ranges: join or start the
    /// existing O(1)-RAM, MD5-verified full download worker through the normal
    /// per-source entry point (`start_favorite_media_transfer` or
    /// `start_media_transfer_owned`) and await its completion so this and every
    /// subsequent range request serves from disk.
    pub(crate) async fn fallback_download_asset_to_cache(
        self: &Arc<Self>,
        account: &str,
        asset_id: &str,
    ) -> Result<()> {
        let job_id = {
            let _guard = self.lock_account(account).await?;
            let core = self.clone();
            let a = account.to_owned();
            let id = asset_id.to_owned();
            tokio::task::spawn_blocking(move || -> Result<Option<String>> {
                let metadata = core.store.media_asset(&a, &id)?;
                core.authorize_media_record(&a, &metadata)?;
                let asset: MediaAsset = serde_json::from_value(metadata.metadata.clone())?;
                if asset.state == "available"
                    && (core.store.media_asset_cached(&a, &id)?
                        || core.store.media_asset_profile_key(&a, &id)?.is_some())
                {
                    return Ok(None);
                }
                let job = match (
                    asset.favorite_id,
                    asset.item_id.as_deref(),
                    asset.message_id.as_deref(),
                ) {
                    (Some(favorite_id), Some(data_id), _) => core.start_favorite_media_transfer(
                        &a,
                        favorite_id,
                        data_id,
                        crate::media_types::FavoriteMediaTransferRequest {
                            asset_id: Some(id.clone()),
                            quality: crate::media_types::MediaVariant::Best,
                        },
                    )?,
                    (_, _, Some(message_id)) => {
                        core.start_media_transfer_owned(
                            &a,
                            crate::media_types::MediaTransferRequest {
                                message_id: message_id.to_owned(),
                                asset_id: Some(id.clone()),
                                quality: crate::media_types::MediaVariant::Best,
                            },
                        )?
                        .0
                    }
                    _ => bail!(codes::UNSUPPORTED_MEDIA_TRANSPORT),
                };
                if job.state == "available" {
                    return Ok(None);
                }
                Ok(Some(job.id))
            })
            .await
            .context("account worker stopped")??
        };
        let Some(job_id) = job_id else {
            return Ok(());
        };
        loop {
            ensure!(
                !self.stopping.load(Ordering::Acquire),
                codes::SERVICE_STOPPING
            );
            let a = account.to_owned();
            let jid = job_id.clone();
            let row = self
                .read(account, move |core| core.store.media_job(&a, &jid))
                .await?;
            match row.state.as_str() {
                "queued" | "running" => tokio::time::sleep(Duration::from_millis(25)).await,
                "available" => return Ok(()),
                "unsupported" => {
                    if let Some(code) = row.error_code {
                        bail!("{code}");
                    }
                    bail!(codes::UNSUPPORTED_MEDIA_TRANSPORT);
                }
                "expired" => bail!(codes::MEDIA_EXPIRED),
                "cancelled" => bail!(codes::MEDIA_NOT_AVAILABLE),
                _ => {
                    if let Some(code) = row.error_code {
                        bail!("{code}");
                    }
                    bail!(codes::MEDIA_NOT_AVAILABLE);
                }
            }
        }
    }
}
