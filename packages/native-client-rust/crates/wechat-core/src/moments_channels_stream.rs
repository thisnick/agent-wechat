//! Range-capable streaming and short-lived in-memory source cache for Moments
//! Channels videos (`ContentObject` types 28 and 36).
#[path = "moments_channels_plan.rs"]
mod plan;

use self::plan::{
    channels_etag, is_retryable_cached_source_error, open_channels_upstream_stream,
    plan_channels_stream, probe_channels_prefix, resolve_final_range, PlannedChannelsStream,
};
use super::map_channels_common_error;
use crate::account_network::AccountNetworkPermit;
use crate::moments_media::{MomentMediaRangeRequest, MomentMediaStream, MomentStreamBody};
use crate::runtime::SessionFence;
use crate::Core;
use anyhow::{bail, Context, Result};
use std::sync::Arc;
use std::time::{Duration, Instant};
use wechat_error::codes;
use wechat_profile::MomentChannelsVideo;
use wechat_protocol::transport::HttpTransport;

/// How long a resolved Channels playback source stays in memory before a fresh
/// MMTLS detail lookup is required.
const CHANNELS_SOURCE_TTL: Duration = Duration::from_secs(5 * 60);
/// Maximum resolved Channels playback sources kept in memory per account.
const MAX_CACHED_CHANNELS_SOURCES: usize = 16;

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
