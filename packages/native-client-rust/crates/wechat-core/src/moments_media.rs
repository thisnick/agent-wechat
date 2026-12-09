//! A Moments post's photo, video or thumbnail: served from the profile's
//! Moments cache, or downloaded from the Moments CDN, decrypted and cached
//! first. Never starts an upload.
use crate::moments::{coded, parse_id, INTENT};
use crate::runtime::SessionFence;
use crate::Core;
use anyhow::{ensure, Context, Result};
use std::sync::Arc;
use wechat_error::codes;
use wechat_profile::{MomentMediaVariant, MomentPost, ProfileError};
use wechat_protocol::moments::{SnsMediaKind, SnsMediaSource};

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
    /// decrypted and cached first. Never starts an upload.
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
        let read = self.moment_post(account, id, false).await?;
        // A deleted post's media are not served.
        ensure!(!read.deleted, codes::MOMENT_NOT_FOUND);
        let post = read.post;
        let media = post
            .media
            .get(index)
            .cloned()
            .context(codes::MOMENT_MEDIA_UNAVAILABLE)?;
        let video = media.is_video();
        let variant = match (thumb, video) {
            (true, _) => MomentMediaVariant::Thumb,
            (false, true) => MomentMediaVariant::Video,
            (false, false) => MomentMediaVariant::Full,
        };
        let a = account.to_owned();
        let cached_post = post.clone();
        let cached = self
            .read(account, move |core| {
                match core
                    .profile_reader_owned(&a)?
                    .moment_media(&cached_post, index, variant)
                {
                    Ok(bytes) => Ok(Some(bytes)),
                    Err(ProfileError::NotCached | ProfileError::ImageKeyUnavailable) => Ok(None),
                    Err(error) => Err(error.into()),
                }
            })
            .await?;
        if let Some(cached) = cached {
            return Ok(cached);
        }
        let address = if thumb {
            media.thumbs.first()
        } else {
            media.url.as_ref()
        }
        .filter(|u| !u.url.is_empty())
        .context(codes::MOMENT_MEDIA_UNAVAILABLE)?;
        let source = SnsMediaSource {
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
        };
        crate::upstream::require_native(self.upstream.kind())?;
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
        let http = crate::upstream::public_media_http(&*self.upstream)?;
        let fetched = fetch_moment_media(source, variant, &*http).await;
        trace_download(source, variant, &fetched);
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
async fn fetch_moment_media(
    source: &SnsMediaSource,
    variant: MomentMediaVariant,
    http: &dyn wechat_protocol::transport::HttpTransport,
) -> Result<(Vec<u8>, String, String)> {
    let reply = wechat_protocol::moments::download_sns_media_async(source, http).await?;
    // Decrypting and checking up to 512 MiB is CPU work: off the async
    // workers, and without the account lock.
    tokio::task::spawn_blocking(move || -> Result<_> {
        use sha2::Digest;
        let bytes = reply.into_plain()?;
        let media_type = if variant == MomentMediaVariant::Video {
            "video/mp4".to_owned()
        } else {
            wechat_media::inspect_image(&bytes)
                .map(|i| i.content_type)
                .unwrap_or_else(|_| "application/octet-stream".into())
        };
        let sha256 = format!("{:x}", sha2::Sha256::digest(&bytes));
        Ok((bytes, media_type, sha256))
    })
    .await
    .context("media worker stopped")?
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
    fetched: &Result<(Vec<u8>, String, String)>,
) {
    let mismatch = fetched
        .as_ref()
        .is_err_and(|error| codes::MOMENTS_MEDIA_CERTIFICATE_MISMATCH.is(error));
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
        "[wechat-moments] media-download host={host} kind={kind} from_http={from_http} {result}"
    );
}
