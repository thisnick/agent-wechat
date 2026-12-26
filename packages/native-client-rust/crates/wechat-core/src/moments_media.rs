//! A Moments post's photo, video or thumbnail: served from the profile's
//! Moments cache, or downloaded from the Moments CDN, decrypted and cached
//! first. Never starts an upload.
#[path = "moments_channels_media.rs"]
pub(crate) mod channels;
#[path = "moments_media_stream.rs"]
mod stream;
pub(crate) use stream::parse_open_byte_range_u64;
pub use stream::{
    etag_matches, parse_byte_range_u64, MomentMediaRangeRequest, MomentMediaStream,
    MomentStreamBody,
};

use crate::moments::{coded, parse_id, INTENT};
use crate::runtime::SessionFence;
use crate::Core;
use anyhow::{ensure, Context, Result};
use std::sync::Arc;
use wechat_error::codes;
use wechat_profile::{MomentMediaFiles, MomentMediaVariant, MomentPost, ProfileError};
use wechat_protocol::moments::{
    sns_download_carrier, SnsCdnDownloadNotes, SnsDownloadCarrier, SnsDownloadTarget, SnsMediaKind,
    SnsMediaReply, SnsMediaSource, SnsRouteStale,
};

/// Whether a downloaded file is cached in the profile: a video always, a
/// photo or thumbnail only with the account's image key, which its official
/// `.dat` format needs. Only a file that is cached needs profile writes; one
/// that is not is served as downloaded.
pub(crate) fn cached_after_download(variant: MomentMediaVariant, image_key: bool) -> bool {
    variant == MomentMediaVariant::Video || image_key
}

impl Core {
    /// The content of one photo or video of a post, or its thumbnail with
    /// `thumb`: from the profile's cache when present, otherwise downloaded,
    /// decrypted and cached first. Never starts an upload. A share card's
    /// full photo that is not cached, which the official client never
    /// requests, is refused without asking WeChat.
    pub async fn moment_media(
        self: &Arc<Self>,
        account: &str,
        id: &str,
        index: usize,
        thumb: bool,
    ) -> Result<wechat_profile::CachedBytes> {
        parse_id(id)?;
        // An unknown account keeps the store's own error.
        self.store.account(account)?;
        self.moment_media_uncoded(account, id, index, thumb)
            .await
            .map_err(coded)
    }

    async fn moment_media_uncoded(
        self: &Arc<Self>,
        account: &str,
        id: &str,
        index: usize,
        thumb: bool,
    ) -> Result<wechat_profile::CachedBytes> {
        let id = parse_id(id)?;
        // A post known to be deleted (own receipt or stale-list tombstone)
        // serves no media without asking WeChat.
        ensure!(
            !self.moment_known_deleted(account, id).await?,
            codes::MOMENT_NOT_FOUND
        );
        // Cached verified bytes come first, without asking WeChat.
        if let Some(post) = self.stored_moment(account, id).await? {
            if let Some(cached) = self
                .cached_moment_media(account, post, index, thumb)
                .await?
            {
                return Ok(cached);
            }
        }
        let read = self.moment_post(account, id, false).await?;
        // A deleted post's media are not served.
        ensure!(!read.deleted, codes::MOMENT_NOT_FOUND);
        let post = read.post;
        if index == 0
            && post.media.is_empty()
            && crate::moments_view::is_channels_content_type(post.content_type)
        {
            return self.moment_channels_media(account, id, thumb).await;
        }
        if let Some(cached) = self
            .cached_moment_media(account, post.clone(), index, thumb)
            .await?
        {
            return Ok(cached);
        }
        self.download_regular_moment_media(account, post, index, thumb)
            .await
    }

    pub(crate) async fn download_regular_moment_media(
        self: &Arc<Self>,
        account: &str,
        post: MomentPost,
        index: usize,
        thumb: bool,
    ) -> Result<wechat_profile::CachedBytes> {
        let media = post
            .media
            .get(index)
            .cloned()
            .context(codes::MOMENT_MEDIA_UNAVAILABLE)?;
        let variant = variant_of(&media, thumb);
        // Not in the cache: the network decides. A share card's full file is
        // not asked for.
        if !thumb {
            self.ensure_full_offered(account, &post).await?;
        }
        let source = build_sns_media_source(&media, variant, thumb)?;
        if self.upstream.kind() == crate::upstream::UpstreamKind::Simulator {
            ensure!(
                self.upstream.answers_moments(),
                codes::UNSUPPORTED_SIMULATOR_OPERATION
            );
        } else {
            crate::upstream::require_native(self.upstream.kind())?;
        }
        // Refuse a profile this daemon may not write before downloading a
        // file that would be cached in it.
        let (_, keys) = self.profile_location_keys(account)?;
        if cached_after_download(variant, keys.image_dat.is_some()) {
            self.write_options(account, INTENT)?;
        }
        self.session_request(account, "moments", |fence| {
            self.download_moment_media(account, fence, &source, post, index, variant)
        })
        .await
    }

    /// Refuse the full file of a share card's media, which the official
    /// client never requests (it shows the thumbnail), without asking WeChat.
    pub(crate) async fn ensure_full_offered(
        self: &Arc<Self>,
        account: &str,
        post: &MomentPost,
    ) -> Result<()> {
        let a = account.to_owned();
        let post = post.clone();
        let files = self
            .read(account, move |core| {
                Ok(core
                    .profile_reader_owned(&a)?
                    .moment_media_files(&[(post.id, &post)])?)
            })
            .await?;
        ensure!(
            files.first().map(|(_, files)| *files) != Some(MomentMediaFiles::ThumbnailOnly),
            codes::MOMENT_MEDIA_FULL_NOT_OFFERED
        );
        Ok(())
    }

    /// The cached file of a stored post's photo, video or thumbnail, when the
    /// profile holds it.
    async fn cached_moment_media(
        self: &Arc<Self>,
        account: &str,
        post: MomentPost,
        index: usize,
        thumb: bool,
    ) -> Result<Option<wechat_profile::CachedBytes>> {
        let Some(variant) = post.media.get(index).map(|media| variant_of(media, thumb)) else {
            return Ok(None);
        };
        let a = account.to_owned();
        self.read(account, move |core| {
            match core
                .profile_reader_owned(&a)?
                .moment_media(&post, index, variant)
            {
                Ok(bytes) => Ok(Some(bytes)),
                Err(ProfileError::NotCached | ProfileError::ImageKeyUnavailable) => Ok(None),
                Err(error) => Err(error.into()),
            }
        })
        .await
    }

    /// Download, decrypt and cache one media file for the session `fence`
    /// names.
    async fn download_moment_media(
        self: &Arc<Self>,
        account: &str,
        fence: SessionFence,
        source: &SnsMediaSource,
        post: MomentPost,
        index: usize,
        variant: MomentMediaVariant,
    ) -> Result<wechat_profile::CachedBytes> {
        let _permit = self.download_permit(account).await?;
        let target = match variant {
            MomentMediaVariant::Video => Some(SnsDownloadTarget::Video),
            MomentMediaVariant::Thumb if post.media.get(index).is_some_and(|m| m.is_video()) => {
                Some(SnsDownloadTarget::VideoThumb)
            }
            MomentMediaVariant::Thumb | MomentMediaVariant::Full => None,
        };
        let mut carried = Carried::default();
        let fetched = if self.upstream.kind() == crate::upstream::UpstreamKind::Simulator {
            match self
                .simulator_moment_media(account, &fence, source, variant)
                .await
            {
                Ok(Some(bytes)) => plain_bytes(bytes, variant).await,
                Ok(None) => Err(anyhow::anyhow!(codes::UNSUPPORTED_SIMULATOR_OPERATION)),
                Err(error) => Err(error),
            }
        } else {
            match self
                .download_reply(account, source, target, &mut carried)
                .await
            {
                Ok(reply) => plain(reply, variant).await,
                Err(error) => Err(error),
            }
        };
        trace_download(source, variant, &carried, &fetched);
        let (bytes, media_type, sha256) = fetched?;
        let guard = self.lock_account(account).await?;
        let core = self.clone();
        let a = account.to_owned();
        // The bytes move into the write and come back, so a video is held once.
        let bytes = tokio::task::spawn_blocking(move || -> Result<Vec<u8>> {
            let _guard = guard;
            // Nothing is cached for a session that signed out or changed
            // during the download.
            core.session_state(&a, &fence)?;
            let (location, keys) = core.profile_location_keys(&a)?;
            if !cached_after_download(variant, keys.image_dat.is_some()) {
                return Ok(bytes);
            }
            let options = core.write_options(&a, INTENT)?;
            wechat_profile::apply_moment_media(
                &location, &keys, &post, index, variant, &bytes, &options,
            )?;
            Ok(bytes)
        })
        .await
        .context("account worker stopped")??;
        Ok(wechat_profile::CachedBytes {
            media_type,
            sha256,
            bytes,
            source_database: "download".into(),
            source_table: "moments".into(),
        })
    }
}

/// Download one media file and turn it into the plain file, its media type
/// and its SHA-256.
/// Which file of a media item a request is for.
fn variant_of(media: &wechat_profile::MomentMedia, thumb: bool) -> MomentMediaVariant {
    match (thumb, media.is_video()) {
        (true, _) => MomentMediaVariant::Thumb,
        (false, true) => MomentMediaVariant::Video,
        (false, false) => MomentMediaVariant::Full,
    }
}

fn build_sns_media_source(
    media: &wechat_profile::MomentMedia,
    variant: MomentMediaVariant,
    thumb: bool,
) -> Result<SnsMediaSource> {
    let address = if thumb {
        // As the official client, a photo with no thumbnail address shows
        // its full photo instead, a share card's too.
        let shown = media.thumbs.first().filter(|u| !u.url.is_empty());
        shown.or_else(|| media.url.as_ref().filter(|_| !media.is_video()))
    } else {
        media.url.as_ref()
    }
    .filter(|u| !u.url.is_empty())
    .context(codes::MOMENT_MEDIA_UNAVAILABLE)?;
    Ok(SnsMediaSource {
        kind: if variant == MomentMediaVariant::Video {
            SnsMediaKind::Video
        } else {
            SnsMediaKind::Image
        },
        url: address.url.clone(),
        key: address.key,
        enc_idx: address.enc_idx,
        token: address.token.clone(),
        enc_key: media.enc_key(),
        // The address MD5 is the plain file's for videos; for photos it
        // is not established, so it is not checked.
        md5: (variant == MomentMediaVariant::Video && !address.md5.is_empty())
            .then(|| address.md5.clone()),
    })
}

pub(crate) fn build_sns_video_source(post: &MomentPost, index: usize) -> Result<SnsMediaSource> {
    let media = post
        .media
        .get(index)
        .context(codes::MOMENT_MEDIA_UNAVAILABLE)?;
    ensure!(media.is_video(), codes::MOMENT_MEDIA_UNAVAILABLE);
    build_sns_media_source(media, MomentMediaVariant::Video, false)
}

/// How a Moments file came, for the download log.
#[derive(Default)]
struct Carried {
    /// Through the Moments CDN (command 10005) rather than the address's host.
    cdn: bool,
    /// The download route's TLS flag, when the address is on an approved
    /// video host and `getcdndns` has a route.
    route_tls: Option<bool>,
    notes: SnsCdnDownloadNotes,
}

impl Core {
    /// Download one file as the official client would: a video, or a video
    /// post's thumbnail, on an approved video host through the Moments CDN
    /// when the route offers TLS; anything else from the address's own host
    /// over HTTPS. Routes are kept per session; a stale route is read again
    /// once.
    async fn download_reply(
        self: &Arc<Self>,
        account: &str,
        source: &SnsMediaSource,
        target: Option<SnsDownloadTarget>,
        carried: &mut Carried,
    ) -> Result<SnsMediaReply> {
        if let Some(target) = target {
            // Read the routes again once after a stale route, and choose
            // again: routes that no longer give the CDN fall back to the host.
            let mut fresh = false;
            loop {
                // Without routes (not native, or `getcdndns` failed) the
                // official client downloads from the address's host.
                let Ok(routes) = self.download_routes(account, fresh).await else {
                    break;
                };
                match sns_download_carrier(&routes, source, target) {
                    SnsDownloadCarrier::Cdn => {
                        carried.cdn = true;
                        carried.route_tls = Some(true);
                        match self.cdn_download(account, routes, source, target).await {
                            Err(error)
                                if !fresh && error.downcast_ref::<SnsRouteStale>().is_some() =>
                            {
                                fresh = true;
                            }
                            result => {
                                let (reply, notes) = result?;
                                carried.notes = notes;
                                return Ok(reply);
                            }
                        }
                    }
                    SnsDownloadCarrier::CdnWithoutTls => {
                        carried.cdn = false;
                        carried.route_tls = Some(false);
                        break;
                    }
                    _ => {
                        carried.cdn = false;
                        carried.route_tls = None;
                        break;
                    }
                }
            }
        }
        let http = crate::upstream::public_media_http(&*self.upstream)?;
        // A video's thumbnail comes as the official video downloader reads it.
        if target == Some(SnsDownloadTarget::VideoThumb) {
            return wechat_protocol::moments::download_sns_video_thumb_async(source, &*http).await;
        }
        wechat_protocol::moments::download_sns_media_async(source, &*http).await
    }

    async fn simulator_moment_media(
        self: &Arc<Self>,
        account: &str,
        fence: &SessionFence,
        source: &SnsMediaSource,
        variant: MomentMediaVariant,
    ) -> Result<Option<Vec<u8>>> {
        let core = self.clone();
        let account = account.to_owned();
        let fence = fence.clone();
        let source = source.clone();
        tokio::task::spawn_blocking(move || {
            let mut state = core.session_state(&account, &fence)?;
            core.upstream
                .simulator_moment_media(&mut state, &source, variant)
        })
        .await
        .context("media worker stopped")?
    }

    async fn cdn_download(
        self: &Arc<Self>,
        account: &str,
        routes: wechat_protocol::moments::SnsCdnRoutes,
        source: &SnsMediaSource,
        target: SnsDownloadTarget,
    ) -> Result<(SnsMediaReply, SnsCdnDownloadNotes)> {
        let upstream = self.account_upstream(account)?;
        let source = source.clone();
        tokio::task::spawn_blocking(move || upstream.moments_cdn_download(&routes, &source, target))
            .await
            .context("media worker stopped")?
    }
}

/// The plain file of a downloaded reply, its media type and its SHA-256.
async fn plain(
    reply: SnsMediaReply,
    variant: MomentMediaVariant,
) -> Result<(Vec<u8>, String, String)> {
    // Decrypting and checking up to 512 MiB is CPU work: off the async
    // workers, and without the account lock.
    tokio::task::spawn_blocking(move || -> Result<_> {
        let bytes = reply.into_plain()?;
        inspect_plain(bytes, variant)
    })
    .await
    .context("media worker stopped")?
}

/// Inspect already-plain media bytes for their media type and SHA-256.
async fn plain_bytes(
    bytes: Vec<u8>,
    variant: MomentMediaVariant,
) -> Result<(Vec<u8>, String, String)> {
    tokio::task::spawn_blocking(move || inspect_plain(bytes, variant))
        .await
        .context("media worker stopped")?
}

fn inspect_plain(bytes: Vec<u8>, variant: MomentMediaVariant) -> Result<(Vec<u8>, String, String)> {
    use sha2::Digest;
    let media_type = if variant == MomentMediaVariant::Video {
        "video/mp4".to_owned()
    } else {
        wechat_media::inspect_image(&bytes)
            .map(|i| i.content_type)
            .unwrap_or_else(|_| "application/octet-stream".into())
    };
    let sha256 = format!("{:x}", sha2::Sha256::digest(&bytes));
    Ok((bytes, media_type, sha256))
}

/// Whether every Moments CDN download is logged (`WX_MOMENTS_MEDIA_TRACE=1`),
/// read once.
static TRACE: std::sync::LazyLock<bool> =
    std::sync::LazyLock::new(|| std::env::var("WX_MOMENTS_MEDIA_TRACE").as_deref() == Ok("1"));

/// Log one download's host, kind and result: always for a certificate that
/// isn't valid for its host, and for every download with
/// `WX_MOMENTS_MEDIA_TRACE=1`. The address's path and query, which carry the
/// media's keys, are never logged; reasons come from the transport, which
/// leaves the address out.
fn trace_download(
    source: &SnsMediaSource,
    variant: MomentMediaVariant,
    carried: &Carried,
    fetched: &Result<(Vec<u8>, String, String)>,
) {
    let mismatch = fetched
        .as_ref()
        .is_err_and(|error| codes::MOMENTS_MEDIA_CERTIFICATE_MISMATCH.is(error));
    // A refused plain-HTTP redirect, and a failed HTTPS one, are logged
    // whenever they happen.
    for host in &carried.notes.refused_redirects {
        eprintln!(
            "[wechat-moments] media-download host={host} transport=cdn10005 result=redirect_refused"
        );
    }
    for (host, reason) in &carried.notes.failed_redirects {
        eprintln!(
            "[wechat-moments] media-download host={host} transport=https_redirect \
             result=redirect_failed reason=\"{reason}\""
        );
    }
    if !mismatch && !*TRACE {
        return;
    }
    let host = url::Url::parse(&source.url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
        .unwrap_or_default();
    let kind = match variant {
        MomentMediaVariant::Video => "video",
        MomentMediaVariant::Thumb => "thumb",
        MomentMediaVariant::Full => "photo",
    };
    let from_http = source.url.starts_with("http://");
    let transport = if carried.cdn { "cdn10005" } else { "https" };
    let route_tls = match carried.route_tls {
        Some(true) => "1",
        Some(false) => "0",
        None => "-",
    };
    let notes = &carried.notes;
    let redirects = match &notes.https_redirect {
        Some(host) => format!(" https_redirect={host}"),
        None => String::new(),
    };
    let result = match fetched {
        Ok((bytes, _, _)) => format!("result=ok bytes={}", bytes.len()),
        Err(error) => {
            let code = wechat_error::ErrorCode::of(error)
                .map_or_else(|| "error".to_owned(), |code| code.to_string());
            let reason: Vec<String> = error.chain().skip(1).map(ToString::to_string).collect();
            format!("result={code} reason=\"{}\"", reason.join(": "))
        }
    };
    eprintln!(
        "[wechat-moments] media-download host={host} kind={kind} from_http={from_http} \
         transport={transport} route_tls={route_tls} retries={} private_redirects={}{redirects} {result}",
        notes.retries, notes.private_redirects
    );
}

#[cfg(test)]
#[path = "moments_stream_tests.rs"]
mod stream_tests;
