//! Range-capable streaming and short-lived in-memory source cache for Moments
//! Channels videos (`ContentObject` types 28 and 36).
use super::map_channels_common_error;
use crate::account_network::AccountNetworkPermit;
use crate::moments_media::{
    etag_matches, parse_byte_range_u64, parse_open_byte_range_u64, MomentMediaRangeRequest,
    MomentMediaStream, MomentStreamBody,
};
use crate::runtime::SessionFence;
use crate::Core;
use anyhow::{bail, Context, Result};
use std::sync::Arc;
use std::time::{Duration, Instant};
use wechat_error::codes;
use wechat_media::channels::CHANNELS_PREFIX_BYTES;
use wechat_profile::MomentChannelsVideo;
use wechat_protocol::media::{
    stream_channels_video_range_async, ChannelsRangeHead, ChannelsRangeSink,
};
use wechat_protocol::transport::{HttpTransport, TransportFuture};
use wechat_protocol::CdnHttpStatus;

/// How long a resolved Channels playback source stays in memory before a fresh
/// MMTLS detail lookup is required.
const CHANNELS_SOURCE_TTL: Duration = Duration::from_secs(5 * 60);
/// Maximum resolved Channels playback sources kept in memory per account.
const MAX_CACHED_CHANNELS_SOURCES: usize = 16;
/// Bounded in-flight chunks per active streaming HTTP response (`4 * <= 256 KiB <= 1 MiB`).
const STREAM_CHANNEL_CAPACITY: usize = 4;
/// Maximum bytes skipped when slicing an upstream `200 OK` fallback into a `206` range.
const MAX_200_FALLBACK_SKIP_BYTES: u64 = 4 * 1024 * 1024;

/// Resolved Channels playback source held strictly in memory for Range streaming.
/// Never persisted to disk and never logged. Cleared when the account signs out,
/// disconnects, stops, or is removed.
#[derive(Clone)]
pub(crate) struct CachedChannelsSource {
    pub(crate) fence: SessionFence,
    pub(crate) media: Arc<wechat_protocol::ChannelsMedia>,
    pub(crate) total_bytes: Option<u64>,
    pub(crate) content_type: String,
    pub(crate) prefix: Arc<[u8]>,
    pub(crate) resolved_at: Instant,
    pub(crate) last_used_at: Instant,
}

fn channels_etag(object_id: u64, total_bytes: Option<u64>) -> String {
    match total_bytes {
        Some(total) => format!("\"channels-{object_id}-{total}\""),
        None => format!("\"channels-{object_id}\""),
    }
}

fn is_retryable_cached_source_error(error: &anyhow::Error) -> bool {
    CdnHttpStatus::find(error).is_some() || codes::CHANNELS_DOWNLOAD_FAILED.is_in(error)
}

#[derive(Debug)]
struct StreamStop;
impl std::fmt::Display for StreamStop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("stream_stop")
    }
}
impl std::error::Error for StreamStop {}

struct ProbedChannelsPrefix {
    total_bytes: Option<u64>,
    content_type: String,
    prefix: Arc<[u8]>,
}

struct PrefixProbeSink {
    head: Option<ChannelsRangeHead>,
    bytes: Vec<u8>,
    stopped_early: bool,
}

impl ChannelsRangeSink for PrefixProbeSink {
    fn head<'a>(&'a mut self, head: ChannelsRangeHead) -> TransportFuture<'a, Result<()>> {
        self.head = Some(head);
        Box::pin(std::future::ready(Ok(())))
    }

    fn chunk<'a>(&'a mut self, bytes: Vec<u8>) -> TransportFuture<'a, Result<()>> {
        let remaining = CHANNELS_PREFIX_BYTES.saturating_sub(self.bytes.len());
        let overflow = bytes.len() > remaining;
        let take = bytes.len().min(remaining);
        self.bytes.extend_from_slice(&bytes[..take]);
        let known_longer_200 = self.head.as_ref().is_some_and(|head| {
            head.status == 200
                && head
                    .content_length
                    .is_some_and(|len| len > CHANNELS_PREFIX_BYTES as u64)
        });
        if overflow || (self.bytes.len() >= CHANNELS_PREFIX_BYTES && known_longer_200) {
            self.stopped_early = true;
            return Box::pin(std::future::ready(Err(StreamStop.into())));
        }
        Box::pin(std::future::ready(Ok(())))
    }
}

#[derive(Default)]
struct UpstreamStreamSpec {
    upstream_range: Option<(u64, Option<u64>)>,
    prepend: Option<Vec<u8>>,
    slice_if_200: Option<(u64, u64)>,
}

struct MpscRangeSink {
    head_tx: Option<tokio::sync::oneshot::Sender<Result<ChannelsRangeHead>>>,
    chunk_tx: tokio::sync::mpsc::Sender<std::io::Result<Vec<u8>>>,
    prepend: Option<Vec<u8>>,
    slice_if_200: Option<(u64, u64)>,
    skip_remaining: u64,
    take_remaining: Option<u64>,
}

impl ChannelsRangeSink for MpscRangeSink {
    fn head<'a>(&'a mut self, head: ChannelsRangeHead) -> TransportFuture<'a, Result<()>> {
        if head.status == 200 {
            if let Some((skip, take_bytes)) = self.slice_if_200 {
                if skip > MAX_200_FALLBACK_SKIP_BYTES {
                    return Box::pin(std::future::ready(Err(anyhow::anyhow!(
                        codes::CHANNELS_DOWNLOAD_FAILED
                    ))));
                }
                let Some(cl) = head.content_length else {
                    return Box::pin(std::future::ready(Err(anyhow::anyhow!(
                        codes::CHANNELS_DOWNLOAD_FAILED
                    ))));
                };
                if cl <= skip {
                    let code = if self.prepend.is_some() {
                        codes::CHANNELS_DOWNLOAD_FAILED
                    } else {
                        codes::CHANNELS_RANGE_NOT_SATISFIABLE
                    };
                    return Box::pin(std::future::ready(Err(anyhow::anyhow!(code))));
                }
                self.skip_remaining = skip;
                self.take_remaining = Some(take_bytes.min(cl - skip));
            }
        }
        if let Some(prefix_bytes) = self.prepend.take() {
            if !prefix_bytes.is_empty() && self.chunk_tx.try_send(Ok(prefix_bytes)).is_err() {
                return Box::pin(std::future::ready(Err(StreamStop.into())));
            }
        }
        if let Some(tx) = self.head_tx.take() {
            let _ = tx.send(Ok(head));
        }
        Box::pin(std::future::ready(Ok(())))
    }

    fn chunk<'a>(&'a mut self, mut bytes: Vec<u8>) -> TransportFuture<'a, Result<()>> {
        Box::pin(async move {
            if self.skip_remaining > 0 {
                let drop_len = usize::try_from(self.skip_remaining)
                    .unwrap_or(usize::MAX)
                    .min(bytes.len());
                self.skip_remaining -= drop_len as u64;
                if drop_len == bytes.len() {
                    return Ok(());
                }
                bytes.drain(..drop_len);
            }
            if let Some(rem) = self.take_remaining.as_mut() {
                if *rem == 0 {
                    return Err(StreamStop.into());
                }
                if bytes.len() as u64 > *rem {
                    bytes.truncate(*rem as usize);
                }
                *rem -= bytes.len() as u64;
                if bytes.is_empty() {
                    return Err(StreamStop.into());
                }
            }
            self.chunk_tx
                .send(Ok(bytes))
                .await
                .map_err(|_| anyhow::Error::new(StreamStop))?;
            if self.take_remaining == Some(0) {
                return Err(StreamStop.into());
            }
            Ok(())
        })
    }
}

async fn probe_channels_prefix(
    media: &wechat_protocol::ChannelsMedia,
    http: &dyn HttpTransport,
) -> Result<ProbedChannelsPrefix> {
    let mut sink = PrefixProbeSink {
        head: None,
        bytes: Vec::new(),
        stopped_early: false,
    };
    let end = (CHANNELS_PREFIX_BYTES as u64).saturating_sub(1);
    match stream_channels_video_range_async(media, Some((0, Some(end))), http, &mut sink).await {
        Ok(_) => {}
        Err(error) if error.downcast_ref::<StreamStop>().is_some() => {}
        Err(error) => return Err(error),
    }
    let head = sink
        .head
        .ok_or_else(|| anyhow::anyhow!(codes::CHANNELS_DOWNLOAD_FAILED))?;
    if head.start != 0 || sink.bytes.is_empty() {
        bail!(codes::CHANNELS_DOWNLOAD_FAILED);
    }
    let total_bytes = head
        .total_bytes
        .or_else(|| {
            (head.status == 200)
                .then_some(head.content_length)
                .flatten()
        })
        .or_else(|| (!sink.stopped_early && head.status == 200).then_some(sink.bytes.len() as u64))
        .filter(|&n| n > 0);
    Ok(ProbedChannelsPrefix {
        total_bytes,
        content_type: head.content_type,
        prefix: Arc::from(sink.bytes),
    })
}

async fn open_channels_upstream_stream(
    media: Arc<wechat_protocol::ChannelsMedia>,
    http: Arc<dyn HttpTransport>,
    spec: UpstreamStreamSpec,
) -> Result<(
    ChannelsRangeHead,
    tokio::sync::mpsc::Receiver<std::io::Result<Vec<u8>>>,
)> {
    let (head_tx, head_rx) = tokio::sync::oneshot::channel();
    let (chunk_tx, chunk_rx) = tokio::sync::mpsc::channel(STREAM_CHANNEL_CAPACITY);
    let UpstreamStreamSpec {
        upstream_range,
        prepend,
        slice_if_200,
    } = spec;
    tokio::spawn(async move {
        let mut sink = MpscRangeSink {
            head_tx: Some(head_tx),
            chunk_tx: chunk_tx.clone(),
            prepend,
            slice_if_200,
            skip_remaining: 0,
            take_remaining: None,
        };
        let outcome =
            stream_channels_video_range_async(&media, upstream_range, &*http, &mut sink).await;
        match outcome {
            Ok(_) => {
                if let Some(tx) = sink.head_tx.take() {
                    let _ = tx.send(Err(anyhow::anyhow!(codes::CHANNELS_DOWNLOAD_FAILED)));
                } else if (sink.skip_remaining > 0
                    || sink.take_remaining.is_some_and(|rem| rem > 0))
                    && !chunk_tx.is_closed()
                {
                    let _ = chunk_tx
                        .send(Err(std::io::Error::new(
                            std::io::ErrorKind::UnexpectedEof,
                            "upstream stream ended before requested range completed",
                        )))
                        .await;
                }
            }
            Err(error) if error.downcast_ref::<StreamStop>().is_some() => {}
            Err(error) => {
                if let Some(tx) = sink.head_tx.take() {
                    let _ = tx.send(Err(error));
                } else if !chunk_tx.is_closed() {
                    let _ = chunk_tx
                        .send(Err(std::io::Error::other(error.to_string())))
                        .await;
                }
            }
        }
    });
    let head = head_rx
        .await
        .map_err(|_| anyhow::anyhow!(codes::CHANNELS_DOWNLOAD_FAILED))??;
    Ok((head, chunk_rx))
}

enum PlannedChannelsStream {
    NotModified {
        etag: String,
    },
    RangeNotSatisfiable {
        total_bytes: u64,
        etag: String,
    },
    Immediate {
        range: Option<(u64, u64)>,
        total_bytes: Option<u64>,
        body: Option<Vec<u8>>,
        etag: String,
        content_type: String,
    },
    Stream {
        client_range: Option<(u64, Option<u64>)>,
        spec: UpstreamStreamSpec,
        etag: String,
    },
}

fn plan_bounded_range(
    start: u64,
    end: u64,
    total_bytes: Option<u64>,
    source: &CachedChannelsSource,
    etag: String,
) -> PlannedChannelsStream {
    let prefix_len = source.prefix.len() as u64;
    if end < prefix_len {
        return PlannedChannelsStream::Immediate {
            range: Some((start, end)),
            total_bytes,
            body: Some(source.prefix[start as usize..=end as usize].to_vec()),
            etag,
            content_type: source.content_type.clone(),
        };
    }
    let (upstream_start, prepend) = if start < prefix_len {
        (prefix_len, Some(source.prefix[start as usize..].to_vec()))
    } else {
        (start, None)
    };
    let take = end - upstream_start + 1;
    PlannedChannelsStream::Stream {
        client_range: Some((start, Some(end))),
        spec: UpstreamStreamSpec {
            upstream_range: Some((upstream_start, Some(end))),
            prepend,
            slice_if_200: Some((upstream_start, take)),
        },
        etag,
    }
}

fn resolve_final_range(
    client_range: Option<(u64, Option<u64>)>,
    head: &ChannelsRangeHead,
) -> Result<Option<(u64, u64)>> {
    let valid = |start: u64, end: u64| {
        end.checked_sub(start)
            .and_then(|d| d.checked_add(1))
            .map(|_| (start, end))
            .ok_or_else(|| anyhow::anyhow!(codes::MOMENTS_MEDIA_DOWNLOAD_FAILED))
    };
    match client_range {
        Some((client_start, Some(client_end))) => {
            let actual_end = head.end.map_or(client_end, |end| end.min(client_end));
            Ok(Some(valid(client_start, actual_end)?))
        }
        Some((client_start, None)) if head.status == 206 => {
            Ok(Some(valid(client_start, head.end.unwrap_or(head.start))?))
        }
        _ => Ok(None),
    }
}

fn plan_channels_stream(
    object_id: u64,
    source: &CachedChannelsSource,
    request: &MomentMediaRangeRequest,
) -> PlannedChannelsStream {
    let etag = channels_etag(object_id, source.total_bytes);
    if request
        .if_none_match
        .as_deref()
        .is_some_and(|header| etag_matches(header, &etag))
    {
        return PlannedChannelsStream::NotModified { etag };
    }
    let use_range = request.range.is_some()
        && request
            .if_range
            .as_deref()
            .is_none_or(|value| value.trim() == etag);
    let prefix_len = source.prefix.len() as u64;
    if !use_range {
        if request.head_only {
            return PlannedChannelsStream::Immediate {
                range: None,
                total_bytes: source.total_bytes,
                body: None,
                etag,
                content_type: source.content_type.clone(),
            };
        }
        if let Some(total) = source.total_bytes.filter(|&total| total <= prefix_len) {
            return PlannedChannelsStream::Immediate {
                range: None,
                total_bytes: Some(total),
                body: Some(source.prefix[..total as usize].to_vec()),
                etag,
                content_type: source.content_type.clone(),
            };
        }
        return PlannedChannelsStream::Stream {
            client_range: None,
            spec: UpstreamStreamSpec::default(),
            etag,
        };
    }
    let raw_range = request.range.as_deref().unwrap_or_default();
    if let Some(total) = source.total_bytes {
        let Some((start, end)) = parse_byte_range_u64(raw_range, total) else {
            return PlannedChannelsStream::RangeNotSatisfiable {
                total_bytes: total,
                etag,
            };
        };
        if request.head_only {
            return PlannedChannelsStream::Immediate {
                range: Some((start, end)),
                total_bytes: Some(total),
                body: None,
                etag,
                content_type: source.content_type.clone(),
            };
        }
        return plan_bounded_range(start, end, Some(total), source, etag);
    }
    if request.head_only {
        return PlannedChannelsStream::Immediate {
            range: None,
            total_bytes: None,
            body: None,
            etag,
            content_type: source.content_type.clone(),
        };
    }
    let Some((start, end_opt)) = parse_open_byte_range_u64(raw_range) else {
        return PlannedChannelsStream::Stream {
            client_range: None,
            spec: UpstreamStreamSpec::default(),
            etag,
        };
    };
    if let Some(end) = end_opt {
        if end
            .checked_sub(start)
            .and_then(|d| d.checked_add(1))
            .is_none()
        {
            return PlannedChannelsStream::Stream {
                client_range: None,
                spec: UpstreamStreamSpec::default(),
                etag,
            };
        }
        return plan_bounded_range(start, end, None, source, etag);
    }
    PlannedChannelsStream::Stream {
        client_range: Some((start, None)),
        spec: UpstreamStreamSpec {
            upstream_range: Some((start, None)),
            ..Default::default()
        },
        etag,
    }
}

enum AttemptOutcome {
    Done(MomentMediaStream),
    RetryFresh,
}

impl Core {
    fn cached_channels_source(
        &self,
        account: &str,
        post_id: u64,
        fence: &SessionFence,
    ) -> Option<CachedChannelsSource> {
        let now = Instant::now();
        self.with_moments_account(account, |memory| {
            memory.channels_sources.retain(|_, item| {
                now.saturating_duration_since(item.resolved_at) < CHANNELS_SOURCE_TTL
            });
            let matching = memory
                .channels_sources
                .get(&post_id)
                .is_some_and(|item| item.fence == *fence);
            if !matching {
                memory.channels_sources.remove(&post_id);
                return None;
            }
            let entry = memory.channels_sources.get_mut(&post_id)?;
            entry.last_used_at = now;
            Some(entry.clone())
        })
        .flatten()
    }

    fn remember_channels_source(&self, account: &str, post_id: u64, source: CachedChannelsSource) {
        let now = Instant::now();
        self.with_moments_account(account, |memory| {
            memory.channels_sources.retain(|_, item| {
                now.saturating_duration_since(item.resolved_at) < CHANNELS_SOURCE_TTL
            });
            memory.channels_sources.insert(post_id, source);
            while memory.channels_sources.len() > MAX_CACHED_CHANNELS_SOURCES {
                let oldest = memory
                    .channels_sources
                    .iter()
                    .min_by_key(|(_, item)| item.last_used_at)
                    .map(|(key, _)| *key);
                let Some(oldest) = oldest else {
                    break;
                };
                memory.channels_sources.remove(&oldest);
            }
        });
    }

    fn update_channels_source_meta(
        &self,
        account: &str,
        post_id: u64,
        fence: &SessionFence,
        total_bytes: Option<u64>,
        content_type: &str,
    ) {
        let now = Instant::now();
        self.with_moments_account(account, |memory| {
            if let Some(entry) = memory.channels_sources.get_mut(&post_id) {
                if entry.fence == *fence {
                    if entry.total_bytes.is_none() {
                        if let Some(total) = total_bytes.filter(|&n| n > 0) {
                            entry.total_bytes = Some(total);
                        }
                    }
                    if !content_type.is_empty() && content_type != "application/octet-stream" {
                        entry.content_type = content_type.to_owned();
                    }
                    entry.last_used_at = now;
                }
            }
        });
    }

    fn forget_channels_source(&self, account: &str, post_id: u64) {
        self.with_moments_account(account, |memory| {
            memory.channels_sources.remove(&post_id);
        });
    }

    /// Streaming variant of [`Self::moment_channels_media`] supporting HTTP byte
    /// ranges and videos larger than `MAX_CHANNELS_VIDEO_BYTES`.
    pub(crate) async fn moment_channels_media_stream(
        self: &Arc<Self>,
        account: &str,
        id: u64,
        thumb: bool,
        range: MomentMediaRangeRequest,
    ) -> Result<MomentMediaStream> {
        let channels = self.read_moment_channels_post(account, id).await?;
        if thumb {
            let cover = self
                .moment_channels_cover(account, &channels.cover_url)
                .await?;
            return Ok(MomentMediaStream::Bytes(cover));
        }
        let Some(video) = channels.video else {
            bail!(codes::MOMENT_MEDIA_FULL_NOT_OFFERED);
        };
        self.moment_channels_video_stream(account, video, range)
            .await
    }

    /// Read or stream the cover image (`thumb == true`) or single video
    /// (`thumb == false`) of a stored Channels favorite, with HTTP byte-range
    /// support.
    pub async fn favorite_channels_media_stream(
        self: &Arc<Self>,
        account: &str,
        id: u32,
        thumb: bool,
        range: MomentMediaRangeRequest,
    ) -> Result<MomentMediaStream> {
        let owned = account.to_owned();
        let item = self
            .read(account, move |core| {
                Ok(core.profile_reader_owned(&owned)?.favorite_item(id)?)
            })
            .await?
            .context(codes::FAVORITE_NOT_FOUND)?;
        let complete = item.sync_status != Some(wechat_profile::FavoriteSyncStatus::NoDetail)
            && !item.content.is_empty();
        let channels = complete
            .then(|| {
                wechat_profile::FavoriteChannelsData::parse(&item.content)
                    .ok()
                    .flatten()
            })
            .flatten()
            .context(codes::MOMENT_MEDIA_UNAVAILABLE)?;
        if thumb {
            let cover = self
                .moment_channels_cover(account, &channels.cover_url)
                .await?;
            return Ok(MomentMediaStream::Bytes(cover));
        }
        let Some(video) = channels.video else {
            bail!(codes::MOMENT_MEDIA_FULL_NOT_OFFERED);
        };
        self.moment_channels_video_stream(account, video, range)
            .await
    }

    async fn resolve_channels_source(
        self: &Arc<Self>,
        account: &str,
        fence: &SessionFence,
        video: &MomentChannelsVideo,
        http: &dyn HttpTransport,
    ) -> Result<CachedChannelsSource> {
        let post = wechat_protocol::ChannelsPost {
            object_id: video.object_id,
            nonce: video.object_nonce_id.clone(),
        };
        // Hold `lock_account` strictly for MMTLS resolution & state persistence;
        // it is dropped before any Channels CDN HTTP streaming starts.
        let guard = self.lock_account(account).await?;
        let core = self.clone();
        let a = account.to_owned();
        let fence_owned = fence.clone();
        let runtime = tokio::runtime::Handle::current();
        let media =
            tokio::task::spawn_blocking(move || -> Result<wechat_protocol::ChannelsMedia> {
                let mut permit = AccountNetworkPermit {
                    guard: Some(guard),
                    runtime,
                };
                let mut state = core.session_state(&a, &fence_owned)?;
                let upstream = core.account_upstream(&a)?;
                let before = zeroize::Zeroizing::new(serde_json::to_vec(&state)?);
                let resolved = permit.transfer(&core, &a, || {
                    let mut checkpoint = || core.session_state(&a, &fence_owned).map(|_| ());
                    upstream.resolve_channels_media(&mut state, &post, &mut checkpoint)
                });
                let current = core.session_state(&a, &fence_owned)?;
                let current_bytes = zeroize::Zeroizing::new(serde_json::to_vec(&current)?);
                let renewed = crate::runtime::authorization(&state).ok()
                    != crate::runtime::authorization(&current).ok();
                if !renewed && current_bytes.as_slice() != before.as_slice() {
                    state = current;
                }
                let final_bytes = zeroize::Zeroizing::new(serde_json::to_vec(&state)?);
                if final_bytes.as_slice() != current_bytes.as_slice() {
                    core.save_state(&a, &state)?;
                }
                drop(permit);
                resolved.map_err(map_channels_common_error)
            })
            .await
            .context("account worker stopped")??;
        let probed = probe_channels_prefix(&media, http)
            .await
            .map_err(map_channels_common_error)?;
        // Re-verify the session fence after the unlocked CDN probe so a logout
        // or account stop during the probe never repopulates ephemeral caches.
        let a = account.to_owned();
        let fence_check = fence.clone();
        self.read(account, move |core| {
            core.session_state(&a, &fence_check).map(|_| ())
        })
        .await?;
        let now = Instant::now();
        let source = CachedChannelsSource {
            fence: fence.clone(),
            media: Arc::new(media),
            total_bytes: probed.total_bytes,
            content_type: probed.content_type,
            prefix: probed.prefix,
            resolved_at: now,
            last_used_at: now,
        };
        self.remember_channels_source(account, video.object_id, source.clone());
        Ok(source)
    }

    async fn moment_channels_video_stream(
        self: &Arc<Self>,
        account: &str,
        video: MomentChannelsVideo,
        request: MomentMediaRangeRequest,
    ) -> Result<MomentMediaStream> {
        self.check_moments_upstream()?;
        if self.upstream.kind() == crate::upstream::UpstreamKind::Simulator {
            let bytes = self.moment_channels_video(account, video).await?;
            return Ok(MomentMediaStream::Bytes(bytes));
        }
        let http = crate::upstream::public_media_http(&*self.upstream)?;
        self.session_request(account, "moments", |fence| async move {
            let mut cached = self.cached_channels_source(account, video.object_id, &fence);
            let mut can_retry = cached.is_some();
            for _ in 0..2 {
                let source = match cached.take() {
                    Some(source) => source,
                    None => {
                        self.resolve_channels_source(account, &fence, &video, &*http)
                            .await?
                    }
                };
                match self
                    .try_open_channels_stream(
                        account,
                        &fence,
                        video.object_id,
                        source,
                        &http,
                        &request,
                        can_retry,
                    )
                    .await?
                {
                    AttemptOutcome::Done(stream) => return Ok(stream),
                    AttemptOutcome::RetryFresh => {
                        self.forget_channels_source(account, video.object_id);
                        can_retry = false;
                    }
                }
            }
            Err(anyhow::anyhow!(codes::MOMENTS_MEDIA_DOWNLOAD_FAILED))
        })
        .await
    }

    #[expect(clippy::too_many_arguments)]
    async fn try_open_channels_stream(
        self: &Arc<Self>,
        account: &str,
        fence: &SessionFence,
        object_id: u64,
        source: CachedChannelsSource,
        http: &Arc<dyn HttpTransport>,
        request: &MomentMediaRangeRequest,
        can_retry: bool,
    ) -> Result<AttemptOutcome> {
        match plan_channels_stream(object_id, &source, request) {
            PlannedChannelsStream::NotModified { etag } => {
                Ok(AttemptOutcome::Done(MomentMediaStream::NotModified {
                    etag,
                }))
            }
            PlannedChannelsStream::RangeNotSatisfiable { total_bytes, etag } => Ok(
                AttemptOutcome::Done(MomentMediaStream::RangeNotSatisfiable { total_bytes, etag }),
            ),
            PlannedChannelsStream::Immediate {
                range,
                total_bytes,
                body,
                etag,
                content_type,
            } => {
                let (tx, rx) = tokio::sync::mpsc::channel(1);
                if let Some(slice) = body {
                    let _ = tx.try_send(Ok(slice));
                }
                Ok(AttemptOutcome::Done(MomentMediaStream::Stream(
                    MomentStreamBody {
                        content_type,
                        byte_length: total_bytes,
                        range,
                        etag,
                        rx,
                    },
                )))
            }
            PlannedChannelsStream::Stream {
                client_range,
                spec,
                etag,
            } => {
                match open_channels_upstream_stream(source.media.clone(), http.clone(), spec).await
                {
                    Ok((head, rx)) => {
                        let final_range = resolve_final_range(client_range, &head)?;
                        let final_total = source.total_bytes.or(head.total_bytes).or_else(|| {
                            (head.status == 200)
                                .then_some(head.content_length)
                                .flatten()
                        });
                        let content_type = if head.content_type == "application/octet-stream"
                            && source.content_type != "application/octet-stream"
                        {
                            source.content_type.clone()
                        } else {
                            head.content_type
                        };
                        self.update_channels_source_meta(
                            account,
                            object_id,
                            fence,
                            final_total,
                            &content_type,
                        );
                        let final_etag = channels_etag(object_id, final_total);
                        Ok(AttemptOutcome::Done(MomentMediaStream::Stream(
                            MomentStreamBody {
                                content_type,
                                byte_length: final_total,
                                range: final_range,
                                etag: final_etag,
                                rx,
                            },
                        )))
                    }
                    Err(error) if can_retry && is_retryable_cached_source_error(&error) => {
                        Ok(AttemptOutcome::RetryFresh)
                    }
                    Err(error) => {
                        if codes::CHANNELS_RANGE_NOT_SATISFIABLE.is_in(&error) {
                            if let Some(total_bytes) = source.total_bytes {
                                return Ok(AttemptOutcome::Done(
                                    MomentMediaStream::RangeNotSatisfiable { total_bytes, etag },
                                ));
                            }
                        }
                        Err(map_channels_common_error(error))
                    }
                }
            }
        }
    }
}
