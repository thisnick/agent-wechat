//! Source-neutral HTTP Range streaming and ephemeral in-memory source cache for
//! WeChat Channels videos across Chat messages, Moments posts, and Favorites.
//!
//! Playback sources (signed CDN URL, probed total size, and decoded 128 KiB prefix)
//! are kept strictly in RAM, bounded to at most 16 entries per account with a
//! 5-minute TTL, and cleared on logout, disconnect, stop, profile rebind, or removal.
//! No streamed Channels bytes are persisted to the official profile or sidecar store.
#[path = "channels_stream_plan.rs"]
mod plan;

pub(crate) use self::plan::download_channels_media_to_writer;
use self::plan::{
    channels_etag, is_retryable_cached_source_error, open_channels_upstream_stream,
    plan_channels_stream, probe_channels_prefix, resolve_final_range, PlannedChannelsStream,
};
use crate::account_network::AccountNetworkPermit;
use crate::moments_media::channels::map_channels_common_error;
use crate::moments_media::{MomentMediaRangeRequest, MomentMediaStream, MomentStreamBody};
use crate::runtime::SessionFence;
use crate::Core;
use anyhow::{bail, ensure, Context, Result};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use wechat_error::codes;
use wechat_protocol::transport::HttpTransport;
use wechat_protocol::ChannelsPost;

/// How long a resolved Channels playback source stays in memory before a fresh
/// MMTLS detail lookup is required.
const CHANNELS_SOURCE_TTL: Duration = Duration::from_secs(5 * 60);
/// Maximum resolved Channels playback sources kept in memory per account.
const MAX_CACHED_CHANNELS_SOURCES: usize = 16;

/// Resolved Channels playback source held strictly in memory for Range streaming.
/// Never persisted to disk and never logged. Cleared when the account signs out,
/// disconnects, stops, rebinds, or is removed.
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

/// Per-account ephemeral cache of resolved video playback sources (Channels and
/// regular CDN/Moments videos) kept strictly in memory for Range streaming.
#[derive(Default)]
pub(crate) struct ChannelsSourceCache {
    accounts: BTreeMap<String, BTreeMap<u64, CachedChannelsSource>>,
    pub(crate) regular: BTreeMap<
        String,
        BTreeMap<crate::video_stream::RegularVideoKey, crate::video_stream::CachedRegularVideo>,
    >,
}

impl ChannelsSourceCache {
    pub(crate) fn clear_account(&mut self, account: &str) {
        self.accounts.remove(account);
        self.regular.remove(account);
    }

    pub(crate) fn clear_all(&mut self) {
        self.accounts.clear();
        self.regular.clear();
    }
}

enum AttemptOutcome {
    Done(MomentMediaStream),
    RetryFresh,
}

impl Core {
    fn check_channels_upstream(&self) -> Result<()> {
        if self.upstream.kind() == crate::upstream::UpstreamKind::Simulator {
            ensure!(
                self.upstream.answers_moments(),
                codes::UNSUPPORTED_SIMULATOR_OPERATION
            );
        } else {
            crate::upstream::require_native(self.upstream.kind())?;
        }
        Ok(())
    }

    pub(crate) fn forget_channels_sources(&self, account: &str) {
        if let Ok(mut cache) = self.channels_sources.lock() {
            cache.clear_account(account);
        }
    }

    pub(crate) fn clear_all_video_caches(&self) {
        if let Ok(mut cache) = self.channels_sources.lock() {
            cache.clear_all();
        }
    }

    fn with_channels_account<R>(
        &self,
        account: &str,
        f: impl FnOnce(&mut BTreeMap<u64, CachedChannelsSource>) -> R,
    ) -> Option<R> {
        self.channels_sources
            .lock()
            .ok()
            .map(|mut cache| f(cache.accounts.entry(account.to_owned()).or_default()))
    }

    fn cached_channels_source(
        &self,
        account: &str,
        object_id: u64,
        fence: &SessionFence,
    ) -> Option<CachedChannelsSource> {
        let now = Instant::now();
        self.with_channels_account(account, |sources| {
            sources.retain(|_, item| {
                now.saturating_duration_since(item.resolved_at) < CHANNELS_SOURCE_TTL
            });
            let matching = sources
                .get(&object_id)
                .is_some_and(|item| item.fence == *fence);
            if !matching {
                sources.remove(&object_id);
                return None;
            }
            let entry = sources.get_mut(&object_id)?;
            entry.last_used_at = now;
            Some(entry.clone())
        })
        .flatten()
    }

    fn remember_channels_source(
        &self,
        account: &str,
        object_id: u64,
        source: CachedChannelsSource,
    ) {
        let now = Instant::now();
        self.with_channels_account(account, |sources| {
            sources.retain(|_, item| {
                now.saturating_duration_since(item.resolved_at) < CHANNELS_SOURCE_TTL
            });
            sources.insert(object_id, source);
            while sources.len() > MAX_CACHED_CHANNELS_SOURCES {
                let oldest = sources
                    .iter()
                    .min_by_key(|(_, item)| item.last_used_at)
                    .map(|(key, _)| *key);
                let Some(oldest) = oldest else {
                    break;
                };
                sources.remove(&oldest);
            }
        });
    }

    fn update_channels_source_meta(
        &self,
        account: &str,
        object_id: u64,
        fence: &SessionFence,
        total_bytes: Option<u64>,
        content_type: &str,
    ) {
        let now = Instant::now();
        self.with_channels_account(account, |sources| {
            if let Some(entry) = sources.get_mut(&object_id) {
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

    fn forget_channels_source(&self, account: &str, object_id: u64) {
        self.with_channels_account(account, |sources| {
            sources.remove(&object_id);
        });
    }

    /// Moment adapter: read or stream the cover image (`thumb == true`) or video
    /// (`thumb == false`) of a Moments Channels post (`ContentObject` types 28 and 36).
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
        let post = ChannelsPost {
            object_id: video.object_id,
            nonce: video.object_nonce_id,
        };
        self.channels_video_stream(account, post, range).await
    }

    /// Favorite adapter: read or stream the cover image (`thumb == true`) or video
    /// (`thumb == false`) of a stored Channels favorite.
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
        let post = ChannelsPost {
            object_id: video.object_id,
            nonce: video.object_nonce_id,
        };
        self.channels_video_stream(account, post, range).await
    }

    pub(crate) async fn resolve_channels_media_locked(
        self: &Arc<Self>,
        account: &str,
        fence: &SessionFence,
        post: &ChannelsPost,
    ) -> Result<(wechat_protocol::ChannelsMedia, SessionFence)> {
        // Hold `lock_account` strictly for MMTLS resolution & state persistence;
        // it is dropped before any Channels CDN HTTP streaming starts.
        let guard = self.lock_account(account).await?;
        let core = self.clone();
        let a = account.to_owned();
        let fence_owned = fence.clone();
        let post_owned = post.clone();
        let runtime = tokio::runtime::Handle::current();
        tokio::task::spawn_blocking(
            move || -> Result<(wechat_protocol::ChannelsMedia, SessionFence)> {
                let mut permit = AccountNetworkPermit {
                    guard: Some(guard),
                    runtime,
                };
                let mut state = core.session_state(&a, &fence_owned)?;
                let expected = core
                    .store
                    .runtime(&a, "account-state")?
                    .context(codes::AUTH_REQUIRED)?;
                let desired = core.store.runtime(&a, "desired")?;
                let upstream = core.account_upstream(&a)?;
                let before = zeroize::Zeroizing::new(serde_json::to_vec(&state)?);
                let resolved = permit.transfer(&core, &a, || {
                    let mut checkpoint = || {
                        ensure!(
                            core.store.runtime(&a, "logout-epoch")? == fence_owned.logout_epoch
                                && core.store.runtime(&a, "logged-out")?.is_none(),
                            codes::SESSION_SUPERSEDED
                        );
                        let _ = core.account_state(&a)?;
                        Ok(())
                    };
                    upstream.resolve_channels_media(&mut state, &post_owned, &mut checkpoint)
                });
                let effective_fence = core.reconcile_stream_resolve_state(
                    &a,
                    &fence_owned,
                    &expected,
                    desired.as_deref(),
                    before.as_slice(),
                    &mut state,
                )?;
                drop(permit);
                let media = resolved.map_err(map_channels_common_error)?;
                Ok((media, effective_fence))
            },
        )
        .await
        .context("account worker stopped")?
    }

    async fn resolve_channels_source(
        self: &Arc<Self>,
        account: &str,
        fence: &SessionFence,
        post: &ChannelsPost,
        http: &dyn HttpTransport,
    ) -> Result<CachedChannelsSource> {
        let (media, effective_fence) = self
            .resolve_channels_media_locked(account, fence, post)
            .await?;
        let probed = probe_channels_prefix(&media, http)
            .await
            .map_err(map_channels_common_error)?;
        // Re-verify the session fence after the unlocked CDN probe so a logout
        // or account stop during the probe never repopulates ephemeral caches.
        let a = account.to_owned();
        let fence_check = effective_fence.clone();
        self.read(account, move |core| {
            core.session_state(&a, &fence_check).map(|_| ())
        })
        .await?;
        let now = Instant::now();
        let source = CachedChannelsSource {
            fence: effective_fence,
            media: Arc::new(media),
            total_bytes: probed.total_bytes,
            content_type: probed.content_type,
            prefix: probed.prefix,
            resolved_at: now,
            last_used_at: now,
        };
        self.remember_channels_source(account, post.object_id, source.clone());
        Ok(source)
    }

    /// Stream any Channels video (`Chat`, `Moments`, or `Favorites`) with HTTP
    /// byte-range support, consistent `HEAD`/`GET` metadata, and no full-file size cap.
    pub(crate) async fn channels_video_stream(
        self: &Arc<Self>,
        account: &str,
        post: ChannelsPost,
        request: MomentMediaRangeRequest,
    ) -> Result<MomentMediaStream> {
        self.check_channels_upstream()?;
        if self.upstream.kind() == crate::upstream::UpstreamKind::Simulator {
            let bytes = self
                .simulator_channels_video(account, post.object_id)
                .await?;
            return Ok(MomentMediaStream::Bytes(bytes));
        }
        let http = crate::upstream::public_media_http(&*self.upstream)?;
        self.session_request(account, "channels", |fence| async move {
            let mut cached = self.cached_channels_source(account, post.object_id, &fence);
            let mut can_retry = cached.is_some();
            for _ in 0..2 {
                let source = match cached.take() {
                    Some(source) => source,
                    None => {
                        self.resolve_channels_source(account, &fence, &post, &*http)
                            .await?
                    }
                };
                match self
                    .try_open_channels_stream(
                        account,
                        &fence,
                        post.object_id,
                        source,
                        &http,
                        &request,
                        can_retry,
                    )
                    .await?
                {
                    AttemptOutcome::Done(stream) => return Ok(stream),
                    AttemptOutcome::RetryFresh => {
                        self.forget_channels_source(account, post.object_id);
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
