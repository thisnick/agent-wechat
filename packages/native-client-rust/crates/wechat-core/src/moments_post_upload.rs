//! A post's photos and video: preparing them, uploading them one at a time as
//! steps of the post job, and copying them into the profile's Moments cache
//! once the post is accepted, as the official Linux 4.1.13.26 client does.
//!
//! Prepared media lives only as long as the job's run: a job that stops
//! partway is never resumed, so nothing of it needs keeping. Each finished
//! upload's addresses are kept in the sealed plan before the next request.
use super::media::{prepare_photo, prepare_video, PreparedPhoto, PreparedVideo};
use super::*;
use wechat_profile::{MomentMediaVariant, MomentPost};
use wechat_protocol::moments::SnsCdnRoutes;
use wechat_protocol::moments::{sns_photo_file_key, SnsUpload, SnsUploadKind};

/// Largest photo source read. The official client sets no limit on the
/// source file, only on its decoded pixels.
const MAX_PHOTO_SOURCE_BYTES: u64 = 64 * 1024 * 1024;

/// One prepared photo or video, in post order.
pub(crate) enum PreparedMedia {
    Photo(PreparedPhoto),
    Video(PreparedVideo),
}

impl PreparedMedia {
    /// The upload for item `index` and the upload's own ID.
    fn upload(&self, index: usize, created_ms: u64) -> (SnsUpload, String) {
        let (data, width, height) = match self {
            Self::Photo(photo) => (&photo.jpeg, photo.width, photo.height),
            Self::Video(video) => (&video.mp4, video.width, video.height),
        };
        let client_id = format!(
            "{}_{created_ms}",
            crate::media::hex_string(&wechat_protocol::crypto::md5(data))
        );
        let (kind, file_key, cover) = match self {
            Self::Photo(_) => (
                SnsUploadKind::Photo,
                sns_photo_file_key(created_ms, index),
                None,
            ),
            Self::Video(video) => (
                SnsUploadKind::Video,
                client_id.clone(),
                Some(video.cover.clone()),
            ),
        };
        let upload = SnsUpload {
            kind,
            data: data.clone(),
            file_key,
            width,
            height,
            cover,
        };
        (upload, client_id)
    }
}

/// Refuse a video before the job starts, and before the account lock, when
/// FFmpeg here has no HEVC encoder to prepare it.
pub(super) async fn check_video_encoder(request: &MomentPostRequest) -> Result<()> {
    if !matches!(request.content, MomentContent::Video { .. }) {
        return Ok(());
    }
    let found = tokio::task::spawn_blocking(super::media::hevc_encoder_available)
        .await
        .context("media worker stopped")?;
    if !found {
        let missing = anyhow::anyhow!("FFmpeg here has no libx265 (HEVC) encoder");
        return Err(missing.context(codes::MOMENT_UPLOAD_UNSUPPORTED));
    }
    Ok(())
}

impl Core {
    /// Check at admission that each named upload exists and is within the
    /// size this daemon reads for its kind.
    pub(super) fn check_moment_sources(
        &self,
        account: &str,
        request: &MomentPostRequest,
    ) -> Result<()> {
        let limit = match request.content {
            MomentContent::Video { .. } => wechat_media::MAX_VIDEO_SOURCE_BYTES as u64,
            _ => MAX_PHOTO_SOURCE_BYTES,
        };
        for source in &request.content.sources() {
            let meta = self.store.media_source_metadata(account, source)?;
            ensure!(
                meta.byte_length <= limit,
                codes::MOMENT_POST_MEDIA_TOO_LARGE
            );
        }
        Ok(())
    }

    /// Prepare a shared post's covers as photos: from their uploads, or
    /// fetched from their addresses over HTTPS.
    fn prepare_moment_covers(
        &self,
        account: &str,
        request: &MomentPostRequest,
    ) -> Result<Vec<PreparedMedia>> {
        let mut prepared = Vec::new();
        for cover in request.content.covers() {
            let bytes = match (&cover.source, &cover.url) {
                (Some(source), _) => {
                    let (meta, file) = self.source_file(account, source)?;
                    ensure!(
                        meta.byte_length <= MAX_PHOTO_SOURCE_BYTES,
                        codes::MOMENT_POST_MEDIA_TOO_LARGE
                    );
                    std::fs::read(&file.path)?
                }
                (None, Some(url)) => {
                    let address = super::cards::cover_address(url)?;
                    self.upstream
                        .download_moment_cover(&address)
                        .context(codes::MOMENT_COVER_UNAVAILABLE)?
                }
                (None, None) => bail!(codes::INVALID_MOMENT_POST),
            };
            prepared.push(PreparedMedia::Photo(prepare_photo(&bytes)?));
        }
        Ok(prepared)
    }

    /// Prepare the post's photos or video from their uploads.
    fn prepare_moment_media(
        &self,
        account: &str,
        request: &MomentPostRequest,
    ) -> Result<Vec<PreparedMedia>> {
        if !request.content.covers().is_empty() {
            return self.prepare_moment_covers(account, request);
        }
        let mut prepared = Vec::new();
        for source in &request.content.sources() {
            let (meta, file) = self.source_file(account, source)?;
            prepared.push(match request.content {
                MomentContent::Video { .. } => PreparedMedia::Video(prepare_video(&file.path)?),
                _ => {
                    ensure!(
                        meta.byte_length <= MAX_PHOTO_SOURCE_BYTES,
                        codes::MOMENT_POST_MEDIA_TOO_LARGE
                    );
                    PreparedMedia::Photo(prepare_photo(&std::fs::read(&file.path)?)?)
                }
            });
        }
        Ok(prepared)
    }

    /// Prepare and upload the post's photos or video, one request at a time,
    /// keeping each finished upload in the plan before the next. Returns the
    /// prepared media for the cache copies after the post.
    pub(super) async fn upload_moment_media(
        self: &Arc<Self>,
        account: &str,
        id: &str,
        plan: &mut PostPlan,
    ) -> Result<Vec<PreparedMedia>> {
        if super::media_count(&plan.request) == 0 {
            return Ok(vec![]);
        }
        let (core, owned, request) = (self.clone(), account.to_owned(), plan.request.clone());
        let prepared = work(move || core.prepare_moment_media(&owned, &request)).await?;
        let routes = self.moments_cdn_routes(account).await?;
        eprintln!("[wechat-moments] upload routes: {routes:?}");
        for (index, item) in prepared.iter().enumerate() {
            let (upload, client_id) = item.upload(index, plan.created_ms);
            let (width, height) = (upload.width, upload.height);
            let routes = routes.clone();
            let (uploaded, _) = self
                .moment_job_step(
                    account,
                    id,
                    MomentPostPhase::Uploading,
                    move |core, account, _| {
                        core.account_upstream(account)
                            .map_err(super::not_submitted)?
                            .moments_upload(&routes, &upload)
                            .map_err(unsupported_carrier)
                    },
                )
                .await?;
            plan.uploads.push(UploadedItem {
                client_id,
                url: uploaded.url,
                thumb_url: uploaded.thumb_url,
                md5: uploaded.md5,
                total_size: uploaded.total_size,
                width,
                height,
            });
            let sealed = self
                .vault
                .seal(account, &purpose(id), &serde_json::to_vec(plan)?)?;
            let count = u32::try_from(plan.uploads.len())?;
            let (core, owned, job) = (self.clone(), account.to_owned(), id.to_owned());
            work(move || {
                core.store
                    .record_moment_post_upload(&owned, &job, &sealed, count)
            })
            .await?;
        }
        Ok(prepared)
    }

    /// The Moments CDN routes, read from WeChat (`getcdndns`): for a post's
    /// uploads, or for a video download.
    pub(crate) async fn moments_cdn_routes(
        self: &Arc<Self>,
        account: &str,
    ) -> Result<SnsCdnRoutes> {
        self.session_request(account, "moments", |fence| {
            let (core, account) = (self.clone(), account.to_owned());
            async move {
                let guard = core.lock_account(&account).await?;
                let runtime = tokio::runtime::Handle::current();
                work(move || {
                    let mut permit = AccountNetworkPermit {
                        guard: Some(guard),
                        runtime,
                    };
                    crate::upstream::require_native(core.upstream.kind())?;
                    let mut state = core.session_state(&account, &fence)?;
                    let expected = core
                        .store
                        .runtime(&account, "account-state")?
                        .context(codes::AUTH_REQUIRED)?;
                    let desired = core.store.runtime(&account, "desired")?;
                    let routes = permit.transfer(&core, &account, || {
                        core.moments_read(&account, &mut state, MomentsRequest::CdnRoutes)
                            .and_then(MomentsReply::cdn_routes)
                    })?;
                    core.save_network_state(
                        &account,
                        &state,
                        &expected,
                        &fence,
                        desired.as_deref(),
                    )?;
                    Ok(routes)
                })
                .await
            }
        })
        .await
    }

    /// Copy the prepared media into the Moments cache under the accepted
    /// post's ID, media IDs and creation month: each photo as its full image
    /// (kind 2, a V2 `.dat`), a video as its MP4 (kind 3) and its cover
    /// (kind 1, a V2 `.dat`). The `.dat` files need the account's image key
    /// and are left out without it, as downloads are not cached without it.
    /// Written with the account lock under the post's session fence; one
    /// file that fails does not stop the others. Returns the first failure's
    /// code.
    pub(super) async fn keep_moment_media(
        self: &Arc<Self>,
        account: &str,
        fence: &SessionFence,
        object: &SnsObject,
        prepared: Vec<PreparedMedia>,
    ) -> std::result::Result<(), String> {
        if prepared.is_empty() {
            return Ok(());
        }
        let object = object.clone();
        self.moment_fenced_write(account, fence, move |core, account| {
            let staged = wechat_profile::stage_moment(&moments_view::object_input(&object), true)?;
            let post = MomentPost::parse(
                staged
                    .content
                    .as_deref()
                    .context(codes::MOMENTS_REPLY_INVALID)?,
            )?;
            let (location, keys) = core.profile_location_keys(account)?;
            let options = core.write_options(account, POST_INTENT)?;
            let dat = keys.image_dat.is_some();
            let mut first = None;
            let mut keep = |index: usize, variant: MomentMediaVariant, bytes: &[u8]| {
                if !crate::moments_media::cached_after_download(variant, dat) {
                    return;
                }
                let kept = wechat_profile::apply_moment_media(
                    &location, &keys, &post, index, variant, bytes, &options,
                );
                if let Err(error) = kept {
                    first.get_or_insert(anyhow::Error::from(error));
                }
            };
            for (index, item) in prepared.iter().enumerate().take(post.media.len()) {
                match item {
                    PreparedMedia::Photo(photo) => {
                        keep(index, MomentMediaVariant::Full, &photo.jpeg)
                    }
                    PreparedMedia::Video(video) => {
                        keep(index, MomentMediaVariant::Video, &video.mp4);
                        keep(index, MomentMediaVariant::Thumb, &video.cover);
                    }
                }
            }
            first.map_or(Ok(()), Err)
        })
        .await
        .map_err(|error| {
            eprintln!("[wechat-moments] media not cached after a post: {error:#}");
            code_of(&error, codes::MOMENTS_REQUEST_FAILED)
        })
    }
}

/// An upload this host can't send the official way (no TLS, or a route
/// needing plain TCP with a check the crate doesn't send) carries
/// `moment_upload_unsupported`; it was not sent.
fn unsupported_carrier(error: anyhow::Error) -> anyhow::Error {
    // `downcast_ref` also finds it where it was attached as context.
    if error
        .downcast_ref::<wechat_protocol::moments::SnsCarrierUnsupported>()
        .is_some()
    {
        error.context(codes::MOMENT_UPLOAD_UNSUPPORTED)
    } else {
        error
    }
}
