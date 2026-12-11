//! On-demand HTTP Range streaming for regular (non-Channels) Moments videos
//! (`cmd = 10005` TLS and direct HTTPS), sharing the always-`206` planner and
//! bounded in-memory probe cache with [`crate::video_stream`].
//!
//! No unverified partial bytes are ever written to `cache/Sns/` or the sidecar
//! store. If the remote host rejects out-of-order ranges (`RangeUnsupported`),
//! playback falls back cleanly to `download_regular_moment_media`.
use crate::moments_media::{MomentMediaRangeRequest, MomentMediaStream};
use crate::runtime::SessionFence;
use crate::video_stream::{
    finish_non_streaming_plan, open_first_chunk_stream, plan_known_total_range, CachedRegularVideo,
    RegularVideoKey,
};
use crate::Core;
use anyhow::Result;
use std::sync::Arc;
use std::time::Instant;
use wechat_error::codes;
use wechat_profile::MomentPost;
use wechat_protocol::media::RangeUnsupported;
use wechat_protocol::moments::{
    probe_sns_video_range_cdn, probe_sns_video_range_https, sns_download_carrier,
    stream_sns_video_range_cdn, stream_sns_video_range_https, SnsCdnRoutes, SnsDownloadCarrier,
    SnsDownloadTarget, SnsMediaSource, SnsRouteStale, SnsVideoRangeProbe,
};
use wechat_protocol::transport::HttpTransport;

impl Core {
    /// Stream an uncached regular Moments video on demand using `cmd = 10005`
    /// (TLS) or direct HTTPS with a cached decrypted 128 KiB prefix. Falls back
    /// cleanly to `download_regular_moment_media` when `RangeUnsupported`.
    pub(crate) async fn stream_regular_moment_video(
        self: &Arc<Self>,
        account: &str,
        post: MomentPost,
        index: usize,
        range: MomentMediaRangeRequest,
    ) -> Result<MomentMediaStream> {
        self.ensure_full_offered(account, &post).await?;
        let source = crate::moments_media::build_sns_video_source(&post, index)?;
        let Some(public_http) = self.upstream.public_media_http() else {
            let downloaded = self
                .download_regular_moment_media(account, post, index, false)
                .await?;
            return Ok(MomentMediaStream::Bytes(downloaded));
        };
        let transport = self.upstream.protocol_transport();
        let key = RegularVideoKey::MomentVideo {
            tid: post.id,
            index,
        };

        self.session_request(account, "moments", |fence| async move {
            for attempt in 0..2 {
                let (probe, routes, was_cached) = match self
                    .probe_or_load_moment_video(
                        account,
                        &key,
                        &fence,
                        &source,
                        transport.as_ref(),
                        public_http.as_ref(),
                    )
                    .await
                {
                    Ok(loaded) => loaded,
                    Err(error) if RangeUnsupported::find(&error).is_some() => {
                        eprintln!(
                            "[wechat-video-stream] falling back to full download for Moments video {}[{index}]: {error}",
                            post.id
                        );
                        self.forget_regular_video(account, &key);
                        let downloaded = self
                            .download_regular_moment_media(account, post, index, false)
                            .await?;
                        return Ok(MomentMediaStream::Bytes(downloaded));
                    }
                    Err(error) => return Err(error),
                };

                let etag = format!("\"sns-stream-{}-{}-{}\"", post.id, index, probe.variant_tag);
                let plan = plan_known_total_range(
                    probe.total_bytes,
                    etag,
                    probe.content_type.clone(),
                    &range,
                );
                let fetch = match finish_non_streaming_plan(plan) {
                    Ok(parts) => parts,
                    Err(done) => return Ok(done),
                };
                let prefix_len = probe.prefix_plain.len() as u64;
                let probe_for_task = probe.clone();
                let http_for_task = public_http.clone();
                let source_for_task = source.clone();
                let transport_for_task = transport.clone();
                let core_for_task = self.clone();
                let account_for_task = account.to_owned();
                let key_for_task = key.clone();
                let (start, end) = (fetch.start, fetch.end);
                match open_first_chunk_stream(
                    fetch,
                    prefix_len,
                    move || core_for_task.forget_regular_video(&account_for_task, &key_for_task),
                    move |mut sink| async move {
                        let res = match (routes, transport_for_task) {
                            (Some(routes), Some(transport)) => {
                                stream_sns_video_range_cdn(
                                    routes.as_ref(),
                                    &source_for_task,
                                    &probe_for_task,
                                    start,
                                    end,
                                    transport.streams.as_ref(),
                                    http_for_task.as_ref(),
                                    transport.clock.as_ref(),
                                    &mut sink,
                                )
                                .await
                            }
                            _ => {
                                stream_sns_video_range_https(
                                    &source_for_task,
                                    &probe_for_task,
                                    start,
                                    end,
                                    http_for_task.as_ref(),
                                    &mut sink,
                                )
                                .await
                            }
                        };
                        (sink, res)
                    },
                )
                .await
                {
                    Ok(stream) => return Ok(stream),
                    Err(error) if RangeUnsupported::find(&error).is_some() => {
                        eprintln!(
                            "[wechat-video-stream] mid-file RangeUnsupported, falling back to full download for Moments video {}[{index}]: {error}",
                            post.id
                        );
                        self.forget_regular_video(account, &key);
                        let downloaded = self
                            .download_regular_moment_media(account, post, index, false)
                            .await?;
                        return Ok(MomentMediaStream::Bytes(downloaded));
                    }
                    Err(error)
                        if attempt == 0
                            && was_cached
                            && error.downcast_ref::<SnsRouteStale>().is_some() =>
                    {
                        self.forget_regular_video(account, &key);
                        continue;
                    }
                    Err(error) => {
                        self.forget_regular_video(account, &key);
                        return Err(error);
                    }
                }
            }
            unreachable!("bounded retry loop returns on final iteration")
        })
        .await
    }

    async fn probe_or_load_moment_video(
        self: &Arc<Self>,
        account: &str,
        key: &RegularVideoKey,
        fence: &SessionFence,
        source: &SnsMediaSource,
        transport: Option<&wechat_protocol::transport::ProtocolTransport>,
        public_http: &dyn HttpTransport,
    ) -> Result<(Arc<SnsVideoRangeProbe>, Option<Arc<SnsCdnRoutes>>, bool)> {
        if let Some(CachedRegularVideo::MomentVideo { probe, routes, .. }) =
            self.cached_regular_video(account, key, fence)
        {
            return Ok((probe, routes, true));
        }
        let inflight = self.regular_inflight_lock(account, key);
        let _flight = inflight.lock().await;
        if let Some(CachedRegularVideo::MomentVideo { probe, routes, .. }) =
            self.cached_regular_video(account, key, fence)
        {
            return Ok((probe, routes, true));
        }

        let mut fresh = false;
        let (probe, routes) = loop {
            let routes_opt = match transport {
                Some(_) => match self.download_routes(account, fresh).await {
                    Ok(routes) => Some(Arc::new(routes)),
                    Err(error)
                        if crate::authentication_required(&error)
                            || codes::SESSION_SUPERSEDED.is(&error) =>
                    {
                        return Err(error);
                    }
                    Err(_) => None,
                },
                None => None,
            };
            let use_cdn = routes_opt.as_ref().is_some_and(|r| {
                sns_download_carrier(r, source, SnsDownloadTarget::Video) == SnsDownloadCarrier::Cdn
            });
            if use_cdn {
                let Some(routes) = routes_opt else {
                    unreachable!("use_cdn implies routes_opt is Some")
                };
                let Some(transport) = transport else {
                    unreachable!("use_cdn implies transport is Some")
                };
                match probe_sns_video_range_cdn(
                    routes.as_ref(),
                    source,
                    transport.streams.as_ref(),
                    public_http,
                    transport.clock.as_ref(),
                )
                .await
                {
                    Ok(probe) => break (Arc::new(probe), Some(routes)),
                    Err(error) if !fresh && error.downcast_ref::<SnsRouteStale>().is_some() => {
                        fresh = true;
                        continue;
                    }
                    Err(error) => return Err(error),
                }
            }
            let probe = probe_sns_video_range_https(source, public_http).await?;
            break (Arc::new(probe), None);
        };

        self.verify_session_fence(account, fence).await?;
        let now = Instant::now();
        self.remember_regular_video(
            account,
            key.clone(),
            CachedRegularVideo::MomentVideo {
                fence: fence.clone(),
                probe: probe.clone(),
                routes: routes.clone(),
                resolved_at: now,
                last_used_at: now,
            },
        );
        Ok((probe, routes, false))
    }
}
