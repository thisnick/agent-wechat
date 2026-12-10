//! On-demand cover and video serving for Moments Channels posts (`ContentObject`
//! types 28 and 36). Neither path writes unknown files into the official
//! `cache/Sns/` directory.
#[path = "moments_channels_stream.rs"]
pub(crate) mod stream;
pub(crate) use stream::CachedChannelsSource;

use crate::account_network::AccountNetworkPermit;
use crate::Core;
use anyhow::{bail, ensure, Context, Result};
use std::sync::Arc;
use wechat_error::codes;
use wechat_profile::{MomentChannelsVideo, MomentMediaVariant};
use wechat_protocol::moments::{SnsMediaKind, SnsMediaSource};
use wechat_protocol::CdnHttpStatus;

fn https_cover_url(raw: &str) -> Result<String> {
    let mut url = wechat_protocol::media::validate_link_thumbnail_url(raw)
        .map_err(|_| anyhow::anyhow!(codes::MOMENT_MEDIA_UNAVAILABLE))?;
    if url.scheme() == "http" {
        url.set_scheme("https")
            .map_err(|_| anyhow::anyhow!(codes::MOMENT_MEDIA_UNAVAILABLE))?;
    }
    ensure!(url.scheme() == "https", codes::MOMENT_MEDIA_UNAVAILABLE);
    Ok(url.into())
}

fn map_cover_error(error: anyhow::Error) -> anyhow::Error {
    if codes::LINK_THUMBNAIL_SIZE_LIMIT.is(&error) {
        return error.context(codes::MOMENTS_MEDIA_TOO_LARGE);
    }
    if codes::MEDIA_INTEGRITY_FAILED.is(&error)
        || codes::IMAGE_DECODE_FAILED.is(&error)
        || codes::IMAGE_DECODE_LIMIT.is(&error)
        || codes::IMAGE_FORMAT_UNSUPPORTED.is(&error)
    {
        return error.context(codes::MOMENTS_MEDIA_INTEGRITY_FAILED);
    }
    if wechat_error::ErrorCode::of(&error).is_some() {
        return error;
    }
    error.context(codes::MOMENTS_MEDIA_DOWNLOAD_FAILED)
}

fn map_channels_video_error(error: anyhow::Error) -> anyhow::Error {
    if codes::CHANNELS_MEDIA_TOO_LARGE.is_in(&error) {
        return error.context(codes::MOMENTS_MEDIA_TOO_LARGE);
    }
    map_channels_common_error(error)
}

pub(super) fn map_channels_common_error(error: anyhow::Error) -> anyhow::Error {
    if codes::CHANNELS_POST_UNAVAILABLE.is_in(&error)
        || codes::CHANNELS_UNSUPPORTED_MEDIA.is_in(&error)
        || CdnHttpStatus::find(&error).is_some_and(|s| matches!(s.status, 404 | 410))
    {
        return error.context(codes::MOMENT_MEDIA_UNAVAILABLE);
    }
    if codes::CHANNELS_DOWNLOAD_FAILED.is_in(&error)
        || codes::CHANNELS_RANGE_NOT_SATISFIABLE.is_in(&error)
    {
        return error.context(codes::MOMENTS_MEDIA_DOWNLOAD_FAILED);
    }
    if crate::authentication_required(&error) || wechat_error::ErrorCode::of(&error).is_some() {
        return error;
    }
    if error.chain().any(|cause| {
        cause
            .downcast_ref::<wechat_protocol::media::ChannelsDownloadFailure>()
            .is_some()
    }) {
        return error.context(codes::MOMENTS_MEDIA_INTEGRITY_FAILED);
    }
    error.context(codes::MOMENTS_MEDIA_DOWNLOAD_FAILED)
}

fn inspect_channels_cover(bytes: Vec<u8>) -> Result<wechat_profile::CachedBytes> {
    use sha2::Digest;
    let info = wechat_media::inspect_image(&bytes)
        .map_err(|_| anyhow::anyhow!(codes::MOMENTS_MEDIA_INTEGRITY_FAILED))?;
    let sha256 = format!("{:x}", sha2::Sha256::digest(&bytes));
    Ok(wechat_profile::CachedBytes {
        media_type: info.content_type,
        sha256,
        bytes,
        source_database: "download".into(),
        source_table: "moments_channels".into(),
    })
}

fn inspect_channels_video(
    bytes: Vec<u8>,
    facts: Option<&wechat_protocol::media::ChannelsDownloadFacts>,
) -> Result<wechat_profile::CachedBytes> {
    use sha2::Digest;
    let media_type = wechat_media::inspect_video_container(&bytes).map_err(|_| match facts {
        Some(facts) => anyhow::Error::new(wechat_protocol::media::ChannelsDownloadFailure {
            check: "container",
            facts: facts.clone(),
        })
        .context(codes::MOMENTS_MEDIA_INTEGRITY_FAILED),
        None => anyhow::anyhow!(codes::MOMENTS_MEDIA_INTEGRITY_FAILED),
    })?;
    let sha256 = format!("{:x}", sha2::Sha256::digest(&bytes));
    Ok(wechat_profile::CachedBytes {
        media_type: media_type.to_owned(),
        sha256,
        bytes,
        source_database: "download".into(),
        source_table: "moments_channels".into(),
    })
}

impl Core {
    pub(super) fn check_moments_upstream(&self) -> Result<()> {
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

    pub(super) async fn read_moment_channels_post(
        self: &Arc<Self>,
        account: &str,
        id: u64,
    ) -> Result<wechat_profile::MomentChannelsPost> {
        let a = account.to_owned();
        let channels = self
            .read(account, move |core| {
                Ok(core
                    .profile_reader_owned(&a)?
                    .moment_channels_posts(&[id])?
                    .into_iter()
                    .next()
                    .map(|(_, post)| post))
            })
            .await?;
        channels.context(codes::MOMENT_MEDIA_UNAVAILABLE)
    }

    /// Serve index 0 of a Channels Moments post (`ContentObject` types 28 and 36)
    /// when `post.media` is empty: its verified cover image for `thumb`, or its
    /// decoded MP4 video for full when the post describes one retrievable video.
    pub(super) async fn moment_channels_media(
        self: &Arc<Self>,
        account: &str,
        id: u64,
        thumb: bool,
    ) -> Result<wechat_profile::CachedBytes> {
        let channels = self.read_moment_channels_post(account, id).await?;
        if thumb {
            self.moment_channels_cover(account, &channels.cover_url)
                .await
        } else {
            let Some(video) = channels.video else {
                bail!(codes::MOMENT_MEDIA_FULL_NOT_OFFERED);
            };
            self.moment_channels_video(account, video).await
        }
    }

    pub(super) async fn moment_channels_cover(
        self: &Arc<Self>,
        account: &str,
        raw_url: &str,
    ) -> Result<wechat_profile::CachedBytes> {
        let cover_url = https_cover_url(raw_url)?;
        self.check_moments_upstream()?;
        self.session_request(account, "moments", |fence| async move {
            let _permit = self.download_permit(account).await?;
            let bytes = if self.upstream.kind() == crate::upstream::UpstreamKind::Simulator {
                let source = SnsMediaSource {
                    kind: SnsMediaKind::Image,
                    url: cover_url,
                    key: 0,
                    enc_idx: 0,
                    token: String::new(),
                    enc_key: None,
                    md5: None,
                };
                self.simulator_moment_media(account, &fence, &source, MomentMediaVariant::Thumb)
                    .await?
                    .context(codes::UNSUPPORTED_SIMULATOR_OPERATION)?
            } else {
                let http = crate::upstream::public_media_http(&*self.upstream)?;
                wechat_protocol::media::fetch_link_thumbnail_async(
                    &cover_url,
                    &*http,
                    |_, _| Ok(()),
                )
                .await
                .map_err(map_cover_error)?
            };
            let a = account.to_owned();
            self.read(account, move |core| {
                core.session_state(&a, &fence).map(|_| ())
            })
            .await?;
            tokio::task::spawn_blocking(move || inspect_channels_cover(bytes))
                .await
                .context("media worker stopped")?
        })
        .await
    }

    pub(super) async fn moment_channels_video(
        self: &Arc<Self>,
        account: &str,
        video: MomentChannelsVideo,
    ) -> Result<wechat_profile::CachedBytes> {
        self.check_moments_upstream()?;
        self.session_request(account, "moments", |fence| async move {
            let _permit = self.download_permit(account).await?;
            if self.upstream.kind() == crate::upstream::UpstreamKind::Simulator {
                let source = SnsMediaSource {
                    kind: SnsMediaKind::Video,
                    url: format!(
                        "agentwechat-simulator://moments/video/channels-{}",
                        video.object_id
                    ),
                    key: 0,
                    enc_idx: 0,
                    token: String::new(),
                    enc_key: None,
                    md5: None,
                };
                let bytes = self
                    .simulator_moment_media(account, &fence, &source, MomentMediaVariant::Video)
                    .await?
                    .context(codes::UNSUPPORTED_SIMULATOR_OPERATION)?;
                let a = account.to_owned();
                self.read(account, move |core| {
                    core.session_state(&a, &fence).map(|_| ())
                })
                .await?;
                return tokio::task::spawn_blocking(move || inspect_channels_video(bytes, None))
                    .await
                    .context("media worker stopped")?;
            }
            let post = wechat_protocol::ChannelsPost {
                object_id: video.object_id,
                nonce: video.object_nonce_id,
            };
            let guard = self.lock_account(account).await?;
            let core = self.clone();
            let a = account.to_owned();
            let runtime = tokio::runtime::Handle::current();
            tokio::task::spawn_blocking(move || -> Result<wechat_profile::CachedBytes> {
                let mut permit = AccountNetworkPermit {
                    guard: Some(guard),
                    runtime,
                };
                let mut state = core.session_state(&a, &fence)?;
                let upstream = core.account_upstream(&a)?;
                let before = zeroize::Zeroizing::new(serde_json::to_vec(&state)?);
                let fetched = permit.transfer(&core, &a, || {
                    let mut checkpoint = || core.session_state(&a, &fence).map(|_| ());
                    upstream.fetch_channels_video(
                        &mut state,
                        &post,
                        wechat_protocol::media::MAX_CHANNELS_VIDEO_BYTES,
                        &mut checkpoint,
                        &|_, _| Ok(()),
                    )
                });
                let current = core.session_state(&a, &fence)?;
                let current_bytes = zeroize::Zeroizing::new(serde_json::to_vec(&current)?);
                let renewed = crate::runtime::authorization(&state).ok()
                    != crate::runtime::authorization(&current).ok();
                // A push may refresh cookies while the transfer is in flight;
                // keep a session renewal produced by the transfer itself.
                if !renewed && current_bytes.as_slice() != before.as_slice() {
                    state = current;
                }
                let final_bytes = zeroize::Zeroizing::new(serde_json::to_vec(&state)?);
                if final_bytes.as_slice() != current_bytes.as_slice() {
                    core.save_state(&a, &state)?;
                }
                drop(permit);
                let video = fetched.map_err(map_channels_video_error)?;
                inspect_channels_video(video.bytes, Some(&video.facts))
            })
            .await
            .context("account worker stopped")?
        })
        .await
    }
}
