//! Unified on-demand HTTP Range streaming for regular (non-Channels) videos
//! across Chat messages (`/download`, `/downloadbig`, WeCom `tp_media`),
//! Favorites (`/downloadstorage`, `/downloadstoragev4`), and (via
//! [`crate::moments_video_stream`]) Moments (`cmd = 10005` TLS and direct HTTPS).
//!
//! # Official-profile and cache boundary
//!
//! - Verified files already cached in the official profile (`msg/video/`,
//!   `business/favorite/data/`, `cache/Sns/`) or verified sidecar are served
//!   from disk by the caller before reaching this module.
//! - Uncached playback streams straight from the CDN using a bounded,
//!   in-memory-only probe/prefix cache (at most 32 entries per account, 5-minute
//!   TTL, cleared on logout, disconnect, stop, rebind, shutdown, or removal).
//! - No unverified partial bytes are ever written to official profile paths or
//!   the sidecar store. Official cache population stays strictly on complete,
//!   MD5-verified downloads.
//! - If a carrier rejects out-of-order ranges (`RangeUnsupported`), this module
//!   logs the carrier and reason and falls back cleanly to the existing
//!   O(1)-RAM MD5-verified full download worker, then returns `Ok(None)` so the
//!   route serves this and every subsequent range straight from verified disk.
#[path = "video_stream_plan.rs"]
mod plan;
pub(crate) use plan::*;

use crate::account_network::AccountNetworkPermit;
use crate::moments_media::{MomentMediaRangeRequest, MomentMediaStream};
use crate::runtime::SessionFence;
use crate::Core;
use anyhow::{Context, Result};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;
use wechat_error::codes;
use wechat_protocol::favorites::FavoriteDownloadDescriptor;
use wechat_protocol::media::{
    probe_tp_media_range_async, stream_tp_media_range_async, CdnClient, CdnConfig, CdnRangeProbe,
    LargeCdnRoute, MediaDescriptor, MediaQuality, RangeUnsupported, TpMediaDescriptor,
};
use wechat_protocol::transport::Clock;
use wechat_protocol::ServiceRejected;

impl Core {
    fn with_regular_video_cache<R>(
        &self,
        account: &str,
        f: impl FnOnce(&mut BTreeMap<RegularVideoKey, CachedRegularVideo>) -> R,
    ) -> Option<R> {
        self.channels_sources
            .lock()
            .ok()
            .map(|mut cache| f(cache.regular.entry(account.to_owned()).or_default()))
    }

    pub(crate) fn cached_regular_video(
        &self,
        account: &str,
        key: &RegularVideoKey,
        fence: &SessionFence,
    ) -> Option<CachedRegularVideo> {
        let now = Instant::now();
        self.with_regular_video_cache(account, |entries| {
            entries.retain(|_, item| {
                now.saturating_duration_since(item.resolved_at()) < REGULAR_VIDEO_TTL
            });
            let matches = entries.get(key).is_some_and(|item| item.fence() == fence);
            if !matches {
                return None;
            }
            let entry = entries.get_mut(key)?;
            entry.touch(now);
            Some(entry.clone())
        })
        .flatten()
    }

    pub(crate) fn remember_regular_video(
        &self,
        account: &str,
        key: RegularVideoKey,
        entry: CachedRegularVideo,
    ) {
        if self.stopping.load(std::sync::atomic::Ordering::Acquire) {
            return;
        }
        let now = Instant::now();
        self.with_regular_video_cache(account, |entries| {
            entries.retain(|_, item| {
                now.saturating_duration_since(item.resolved_at()) < REGULAR_VIDEO_TTL
            });
            entries.insert(key, entry);
            while entries.len() > MAX_CACHED_REGULAR_VIDEOS {
                let oldest = entries
                    .iter()
                    .min_by_key(|(_, item)| item.last_used_at())
                    .map(|(k, _)| k.clone());
                let Some(oldest) = oldest else {
                    break;
                };
                entries.remove(&oldest);
            }
        });
    }

    pub(crate) fn forget_regular_video(&self, account: &str, key: &RegularVideoKey) {
        self.with_regular_video_cache(account, |entries| {
            entries.remove(key);
        });
    }

    async fn resolve_cdn_config_for_stream(
        self: &Arc<Self>,
        account: &str,
        fence: &SessionFence,
        route: Option<LargeCdnRoute>,
    ) -> Result<(CdnConfig, SessionFence)> {
        let guard = self.lock_account(account).await?;
        let core = self.clone();
        let account = account.to_owned();
        let fence = fence.clone();
        let runtime = tokio::runtime::Handle::current();
        tokio::task::spawn_blocking(move || -> Result<(CdnConfig, SessionFence)> {
            let mut permit = AccountNetworkPermit {
                guard: Some(guard),
                runtime,
            };
            let mut state = core.session_state(&account, &fence)?;
            let expected = core
                .store
                .runtime(&account, "account-state")?
                .context(codes::AUTH_REQUIRED)?;
            let desired = core.store.runtime(&account, "desired")?;
            let before = zeroize::Zeroizing::new(serde_json::to_vec(&state)?);
            let upstream = core.account_upstream(&account)?;
            let config = permit.transfer(&core, &account, || {
                upstream.resolve_cdn_config(&mut state, route)
            })?;
            let effective_fence = core.reconcile_stream_resolve_state(
                &account,
                &fence,
                &expected,
                desired.as_deref(),
                before.as_slice(),
                &mut state,
            )?;
            Ok((config, effective_fence))
        })
        .await
        .context("account worker stopped")?
    }

    async fn stream_simulator_video_bytes(
        self: &Arc<Self>,
        account: &str,
        fence: &SessionFence,
        content_type: String,
        fetch: impl FnOnce(
                &dyn crate::upstream::media::MediaTransport,
            ) -> Result<wechat_protocol::media::DownloadedMedia>
            + Send
            + 'static,
    ) -> Result<MomentMediaStream> {
        let core = self.clone();
        let account = account.to_owned();
        let fence = fence.clone();
        let bytes = tokio::task::spawn_blocking(move || -> Result<Vec<u8>> {
            let mut state = core.session_state(&account, &fence)?;
            let upstream = core.account_upstream(&account)?;
            let transport = upstream.media_transport_route(&mut state, None)?;
            let downloaded = fetch(transport.as_ref())?;
            Ok(downloaded.into_parts().0)
        })
        .await
        .context("account worker stopped")??;
        Ok(MomentMediaStream::Bytes(cached_bytes_from_plain(
            bytes,
            content_type,
        )))
    }

    /// Unified streaming entry point for `/v1/accounts/{a}/media/{id}/content`.
    ///
    /// Returns `Ok(None)` when the asset is not a video, is already verified
    /// and cached locally on disk (sidecar or official profile), or after a
    /// `RangeUnsupported` fallback populates the verified disk cache so the
    /// caller serves straight from disk.
    pub(crate) async fn try_video_asset_stream(
        self: &Arc<Self>,
        account: &str,
        asset_id: &str,
        range: MomentMediaRangeRequest,
    ) -> Result<Option<MomentMediaStream>> {
        let owned_account = account.to_owned();
        let owned_id = asset_id.to_owned();
        let Some(plan) = self
            .read(account, move |core| {
                core.streamable_video_asset(&owned_account, &owned_id)
            })
            .await?
        else {
            return Ok(None);
        };
        match plan {
            StreamableVideoAsset::Channels(post) => self
                .channels_video_stream(account, post, range)
                .await
                .map_err(map_chat_channels_error)
                .map(Some),
            StreamableVideoAsset::Cdn {
                descriptor,
                retry,
                content_type,
            } => {
                self.stream_cdn_video_asset(
                    account,
                    asset_id,
                    descriptor,
                    retry,
                    content_type,
                    range,
                )
                .await
            }
            StreamableVideoAsset::FavoriteCdn {
                descriptor,
                content_type,
            } => {
                self.stream_favorite_video_asset(account, asset_id, descriptor, content_type, range)
                    .await
            }
            StreamableVideoAsset::TpHttp {
                descriptor,
                content_type,
            } => {
                self.stream_tp_video_asset(account, asset_id, descriptor, content_type, range)
                    .await
            }
        }
    }

    async fn stream_cdn_video_asset(
        self: &Arc<Self>,
        account: &str,
        asset_id: &str,
        mut descriptor: MediaDescriptor,
        retry: Option<MediaQuality>,
        content_type: String,
        range: MomentMediaRangeRequest,
    ) -> Result<Option<MomentMediaStream>> {
        self.session_request(account, "media", |fence| async move {
            if self.upstream.kind() == crate::upstream::UpstreamKind::Simulator {
                let stream = self
                    .stream_simulator_video_bytes(
                        account,
                        &fence,
                        content_type,
                        move |transport| transport.download(&descriptor, &|_, _| Ok(())),
                    )
                    .await?;
                return Ok(Some(stream));
            }
            let Some(transport) = self.upstream.protocol_transport() else {
                return Ok(None);
            };
            let key = RegularVideoKey::Asset(asset_id.to_owned());
            let route = cdn_route_for_descriptor(&descriptor);
            let mut active_fence = fence;

            for attempt in 0..2 {
                let (config, probe, used_descriptor, next_fence, was_cached) = match self
                    .probe_or_load_cdn_video(
                        account,
                        &key,
                        &active_fence,
                        route,
                        &mut descriptor,
                        retry,
                        &transport,
                    )
                    .await
                {
                    Ok(loaded) => loaded,
                    Err(error) if RangeUnsupported::find(&error).is_some() => {
                        eprintln!(
                            "[wechat-video-stream] falling back to full download for chat CDN asset {asset_id}: {error}"
                        );
                        self.forget_regular_video(account, &key);
                        self.fallback_download_asset_to_cache(account, asset_id)
                            .await?;
                        return Ok(None);
                    }
                    Err(error) => return Err(map_cdn_stream_error(error)),
                };
                active_fence = next_fence;

                let etag = format!("\"video-{asset_id}-{}\"", probe.variant_tag);
                let plan = plan_known_total_range(
                    probe.total_plaintext_bytes,
                    etag,
                    content_type.clone(),
                    &range,
                );
                let fetch = match finish_non_streaming_plan(plan) {
                    Ok(parts) => parts,
                    Err(done) => return Ok(Some(done)),
                };
                let prefix_len = probe.head_bytes.len() as u64;
                let client = CdnClient::new((*config).clone(), CDN_RANGE_TIMEOUT)?;
                let http = transport.http.clone();
                let clock = transport.clock.clone();
                let probe_for_task = probe.clone();
                let core_for_task = self.clone();
                let account_for_task = account.to_owned();
                let key_for_task = key.clone();
                let (start, end) = (fetch.start, fetch.end);
                match open_first_chunk_stream(
                    fetch,
                    prefix_len,
                    move || core_for_task.forget_regular_video(&account_for_task, &key_for_task),
                    move |mut sink| async move {
                        let res = client
                            .stream_media_range_async(
                                &used_descriptor,
                                &probe_for_task,
                                start,
                                end,
                                http.as_ref(),
                                clock.as_ref(),
                                &mut sink,
                            )
                            .await;
                        (sink, res)
                    },
                )
                .await
                {
                    Ok(stream) => return Ok(Some(stream)),
                    Err(error) if RangeUnsupported::find(&error).is_some() => {
                        eprintln!(
                            "[wechat-video-stream] mid-file RangeUnsupported, falling back to full download for chat CDN asset {asset_id}: {error}"
                        );
                        self.forget_regular_video(account, &key);
                        self.fallback_download_asset_to_cache(account, asset_id)
                            .await?;
                        return Ok(None);
                    }
                    Err(error) if attempt == 0 && was_cached && is_stale_cdn_config_error(&error) => {
                        self.forget_regular_video(account, &key);
                        continue;
                    }
                    Err(error) => {
                        self.forget_regular_video(account, &key);
                        return Err(map_cdn_stream_error(error));
                    }
                }
            }
            unreachable!("bounded retry loop returns on final iteration")
        })
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn probe_or_load_cdn_video(
        self: &Arc<Self>,
        account: &str,
        key: &RegularVideoKey,
        fence: &SessionFence,
        route: Option<LargeCdnRoute>,
        descriptor: &mut MediaDescriptor,
        retry: Option<MediaQuality>,
        transport: &wechat_protocol::transport::ProtocolTransport,
    ) -> Result<(
        Arc<CdnConfig>,
        Arc<CdnRangeProbe>,
        MediaDescriptor,
        SessionFence,
        bool,
    )> {
        if let Some(CachedRegularVideo::Cdn {
            config,
            probe,
            effective_quality,
            ..
        }) = self.cached_regular_video(account, key, fence)
        {
            if let Some(quality) = effective_quality {
                descriptor.quality = quality;
            }
            return Ok((config, probe, descriptor.clone(), fence.clone(), true));
        }
        let inflight = self.regular_inflight_lock(account, key);
        let _flight = inflight.lock().await;
        if let Some(CachedRegularVideo::Cdn {
            config,
            probe,
            effective_quality,
            ..
        }) = self.cached_regular_video(account, key, fence)
        {
            if let Some(quality) = effective_quality {
                descriptor.quality = quality;
            }
            return Ok((config, probe, descriptor.clone(), fence.clone(), true));
        }
        let mut fresh = false;
        let mut switched_quality = false;
        let mut active_fence = fence.clone();
        loop {
            let (config, next_fence) = self
                .resolve_cdn_config_for_stream(account, &active_fence, route)
                .await?;
            active_fence = next_fence;
            let config = Arc::new(config);
            let client = CdnClient::new((*config).clone(), CDN_RANGE_TIMEOUT)?;
            match client
                .probe_media_range_async(
                    descriptor,
                    transport.http.as_ref(),
                    transport.clock.as_ref(),
                )
                .await
            {
                Ok(probe) => {
                    self.verify_session_fence(account, &active_fence).await?;
                    let probe = Arc::new(probe);
                    let now = Instant::now();
                    self.remember_regular_video(
                        account,
                        key.clone(),
                        CachedRegularVideo::Cdn {
                            fence: active_fence.clone(),
                            config: config.clone(),
                            probe: probe.clone(),
                            effective_quality: Some(descriptor.quality),
                            resolved_at: now,
                            last_used_at: now,
                        },
                    );
                    return Ok((config, probe, descriptor.clone(), active_fence, false));
                }
                Err(error)
                    if !switched_quality
                        && retry.is_some()
                        && ServiceRejected::find(&error).is_some_and(|r| r.code == -5_103_017) =>
                {
                    if let Some(quality) = retry {
                        descriptor.quality = quality;
                        switched_quality = true;
                        continue;
                    }
                }
                Err(error) if !fresh && is_stale_cdn_config_error(&error) => {
                    fresh = true;
                }
                Err(error) => return Err(error),
            }
        }
    }

    async fn probe_or_load_favorite_video(
        self: &Arc<Self>,
        account: &str,
        key: &RegularVideoKey,
        fence: &SessionFence,
        descriptor: &FavoriteDownloadDescriptor,
        transport: &wechat_protocol::transport::ProtocolTransport,
    ) -> Result<(Arc<CdnConfig>, Arc<CdnRangeProbe>, SessionFence, bool)> {
        if let Some(CachedRegularVideo::Cdn { config, probe, .. }) =
            self.cached_regular_video(account, key, fence)
        {
            return Ok((config, probe, fence.clone(), true));
        }
        let inflight = self.regular_inflight_lock(account, key);
        let _flight = inflight.lock().await;
        if let Some(CachedRegularVideo::Cdn { config, probe, .. }) =
            self.cached_regular_video(account, key, fence)
        {
            return Ok((config, probe, fence.clone(), true));
        }
        let mut fresh = false;
        let mut active_fence = fence.clone();
        loop {
            let (config, next_fence) = self
                .resolve_cdn_config_for_stream(account, &active_fence, None)
                .await?;
            active_fence = next_fence;
            let config = Arc::new(config);
            let client = CdnClient::new((*config).clone(), CDN_RANGE_TIMEOUT)?;
            match client
                .probe_favorite_range_async(
                    descriptor,
                    transport.http.as_ref(),
                    transport.clock.as_ref(),
                )
                .await
            {
                Ok(probe) => {
                    self.verify_session_fence(account, &active_fence).await?;
                    let probe = Arc::new(probe);
                    let now = Instant::now();
                    self.remember_regular_video(
                        account,
                        key.clone(),
                        CachedRegularVideo::Cdn {
                            fence: active_fence.clone(),
                            config: config.clone(),
                            probe: probe.clone(),
                            effective_quality: None,
                            resolved_at: now,
                            last_used_at: now,
                        },
                    );
                    return Ok((config, probe, active_fence, false));
                }
                Err(error) if !fresh && is_stale_cdn_config_error(&error) => {
                    fresh = true;
                }
                Err(error) => return Err(error),
            }
        }
    }

    async fn stream_favorite_video_asset(
        self: &Arc<Self>,
        account: &str,
        asset_id: &str,
        descriptor: FavoriteDownloadDescriptor,
        content_type: String,
        range: MomentMediaRangeRequest,
    ) -> Result<Option<MomentMediaStream>> {
        self.session_request(account, "media", |fence| async move {
            if self.upstream.kind() == crate::upstream::UpstreamKind::Simulator {
                let stream = self
                    .stream_simulator_video_bytes(
                        account,
                        &fence,
                        content_type,
                        move |transport| transport.download_favorite(&descriptor, &|_, _| Ok(())),
                    )
                    .await?;
                return Ok(Some(stream));
            }
            let Some(transport) = self.upstream.protocol_transport() else {
                return Ok(None);
            };
            let key = RegularVideoKey::Asset(asset_id.to_owned());
            let mut active_fence = fence;

            for attempt in 0..2 {
                let (config, probe, next_fence, was_cached) = match self
                    .probe_or_load_favorite_video(
                        account,
                        &key,
                        &active_fence,
                        &descriptor,
                        &transport,
                    )
                    .await
                {
                    Ok(loaded) => loaded,
                    Err(error) if RangeUnsupported::find(&error).is_some() => {
                        eprintln!(
                            "[wechat-video-stream] falling back to full download for Favorites CDN asset {asset_id}: {error}"
                        );
                        self.forget_regular_video(account, &key);
                        self.fallback_download_asset_to_cache(account, asset_id)
                            .await?;
                        return Ok(None);
                    }
                    Err(error) => return Err(map_cdn_stream_error(error)),
                };
                active_fence = next_fence;

                let etag = format!("\"video-{asset_id}-{}\"", probe.variant_tag);
                let plan = plan_known_total_range(
                    probe.total_plaintext_bytes,
                    etag,
                    content_type.clone(),
                    &range,
                );
                let fetch = match finish_non_streaming_plan(plan) {
                    Ok(parts) => parts,
                    Err(done) => return Ok(Some(done)),
                };
                let prefix_len = probe.head_bytes.len() as u64;
                let client = CdnClient::new((*config).clone(), CDN_RANGE_TIMEOUT)?;
                let http = transport.http.clone();
                let clock = transport.clock.clone();
                let probe_for_task = probe.clone();
                let desc_for_task = descriptor.clone();
                let core_for_task = self.clone();
                let account_for_task = account.to_owned();
                let key_for_task = key.clone();
                let (start, end) = (fetch.start, fetch.end);
                match open_first_chunk_stream(
                    fetch,
                    prefix_len,
                    move || core_for_task.forget_regular_video(&account_for_task, &key_for_task),
                    move |mut sink| async move {
                        let res = client
                            .stream_favorite_range_async(
                                &desc_for_task,
                                &probe_for_task,
                                start,
                                end,
                                http.as_ref(),
                                clock.as_ref(),
                                &mut sink,
                            )
                            .await;
                        (sink, res)
                    },
                )
                .await
                {
                    Ok(stream) => return Ok(Some(stream)),
                    Err(error) if RangeUnsupported::find(&error).is_some() => {
                        eprintln!(
                            "[wechat-video-stream] mid-file RangeUnsupported, falling back to full download for Favorites CDN asset {asset_id}: {error}"
                        );
                        self.forget_regular_video(account, &key);
                        self.fallback_download_asset_to_cache(account, asset_id)
                            .await?;
                        return Ok(None);
                    }
                    Err(error) if attempt == 0 && was_cached && is_stale_cdn_config_error(&error) => {
                        self.forget_regular_video(account, &key);
                        continue;
                    }
                    Err(error) => {
                        self.forget_regular_video(account, &key);
                        return Err(map_cdn_stream_error(error));
                    }
                }
            }
            unreachable!("bounded retry loop returns on final iteration")
        })
        .await
    }

    async fn stream_tp_video_asset(
        self: &Arc<Self>,
        account: &str,
        asset_id: &str,
        descriptor: TpMediaDescriptor,
        content_type: String,
        range: MomentMediaRangeRequest,
    ) -> Result<Option<MomentMediaStream>> {
        self.session_request(account, "media", |fence| async move {
            let Some(http) = self.upstream.public_media_http() else {
                return Ok(None);
            };
            let clock: Arc<dyn Clock> = self
                .upstream
                .protocol_transport()
                .map(|t| t.clock)
                .unwrap_or_else(|| Arc::new(WallClock));
            let key = RegularVideoKey::Asset(asset_id.to_owned());

            let probe = if let Some(CachedRegularVideo::TpHttp { probe, .. }) =
                self.cached_regular_video(account, &key, &fence)
            {
                probe
            } else {
                let inflight = self.regular_inflight_lock(account, &key);
                let _flight = inflight.lock().await;
                if let Some(CachedRegularVideo::TpHttp { probe, .. }) =
                    self.cached_regular_video(account, &key, &fence)
                {
                    probe
                } else {
                    match probe_tp_media_range_async(&descriptor, http.as_ref(), clock.as_ref())
                        .await
                    {
                        Ok(probed) => {
                            self.verify_session_fence(account, &fence).await?;
                            let probe = Arc::new(probed);
                            let now = Instant::now();
                            self.remember_regular_video(
                                account,
                                key.clone(),
                                CachedRegularVideo::TpHttp {
                                    fence: fence.clone(),
                                    probe: probe.clone(),
                                    resolved_at: now,
                                    last_used_at: now,
                                },
                            );
                            probe
                        }
                        Err(error) if RangeUnsupported::find(&error).is_some() => {
                            eprintln!(
                                "[wechat-video-stream] falling back to full download for WeCom tp_media asset {asset_id}: {error}"
                            );
                            self.forget_regular_video(account, &key);
                            drop(_flight);
                            self.fallback_download_asset_to_cache(account, asset_id)
                                .await?;
                            return Ok(None);
                        }
                        Err(error) => return Err(map_cdn_stream_error(error)),
                    }
                }
            };

            let etag = format!("\"video-{asset_id}-{}\"", probe.variant_tag);
            let plan =
                plan_known_total_range(probe.total_plaintext_bytes, etag, content_type, &range);
            let fetch = match finish_non_streaming_plan(plan) {
                Ok(parts) => parts,
                Err(done) => return Ok(Some(done)),
            };
            let prefix_len = probe.head_bytes.len() as u64;
            let probe_for_task = probe.clone();
            let core_for_task = self.clone();
            let account_for_task = account.to_owned();
            let key_for_task = key.clone();
            let (start, end) = (fetch.start, fetch.end);
            match open_first_chunk_stream(
                fetch,
                prefix_len,
                move || core_for_task.forget_regular_video(&account_for_task, &key_for_task),
                move |mut sink| async move {
                    let res = stream_tp_media_range_async(
                        &descriptor,
                        &probe_for_task,
                        start,
                        end,
                        http.as_ref(),
                        clock.as_ref(),
                        &mut sink,
                    )
                    .await;
                    (sink, res)
                },
            )
            .await
            {
                Ok(stream) => Ok(Some(stream)),
                Err(error) if RangeUnsupported::find(&error).is_some() => {
                    eprintln!(
                        "[wechat-video-stream] mid-file RangeUnsupported, falling back to full download for WeCom tp_media asset {asset_id}: {error}"
                    );
                    self.forget_regular_video(account, &key);
                    self.fallback_download_asset_to_cache(account, asset_id)
                        .await?;
                    Ok(None)
                }
                Err(error) => {
                    self.forget_regular_video(account, &key);
                    Err(map_cdn_stream_error(error))
                }
            }
        })
        .await
    }
}

#[cfg(test)]
#[path = "video_stream_tests.rs"]
mod tests;
