//! Posting to Moments and deleting this account's own post, as the official
//! Linux 4.1.13.26 client does.
//!
//! A post runs as a job (`wechat_store::MomentPostJob`) under its idempotency
//! key: the same key and body return the same job, another body under the key
//! is a conflict. The job's plan (the request, its creation time and client ID,
//! fixed before anything is sent) is sealed in the sidecar. The post request
//! (CGI 209) is sent once, with the account's authorization checked right
//! before it is handed over: a refusal fails the job, and a lost or unreadable
//! reply leaves it `needs_review`, never sent again, as the official client
//! never retries it either.
//!
//! Once WeChat accepts the post the profile is updated as the official client
//! does: the feed's first page is read again (the reply's post is not stored
//! directly) and the post's `<publish_data>` is kept in
//! `SnsPendingDraftDeletionTable`. The pending record is the sidecar job, not
//! the official `SnsPublishTask`, which would be orphaned work for the
//! official client's composer after a handoff. A refused post is not written
//! to `SnsErrorMessage`: that row's fields for a failed post are not fully
//! known.
//!
//! Deleting a post (CGI 218, operation 1) is sent once and needs no key: a
//! repeat leaves the post deleted. It removes the post's feed row and stored
//! post, then reads the account's album again from its first page.
use super::*;
use crate::moments_post_types::{
    MomentContent, MomentDeletion, MomentPostRequest, MomentVisibility,
};
use crate::{authentication_required, SessionFence};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicBool, Ordering};
use wechat_profile::{MomentPrivacy, MomentPublished, MomentPublishedMedia};
use wechat_protocol::moments::{
    post_client_id, PostContent, PostMedia, PostObject, PostRequest, PostVisibility,
    MAX_POST_AUDIENCE, MAX_POST_MENTIONS, MAX_POST_PHOTOS, MAX_POST_TEXT_BYTES, POST_MEDIA_PHOTO,
    POST_MEDIA_VIDEO,
};
use wechat_store::{
    MomentPostFence, MomentPostJob, MomentPostOutcome, MomentPostPhase, MomentPostResult,
    Operation, StoredMomentPost, MOMENT_POST_KIND,
};

/// The durable intent named for the profile writes after a post or a
/// deletion.
const POST_INTENT: &str = "moments-post";

/// What a post job runs from, sealed in the sidecar.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PostPlan {
    request: MomentPostRequest,
    /// This account's WeChat ID when the job was admitted.
    own: String,
    /// The post's creation time, also the client ID's time.
    create_time: u32,
    /// The admission time in Unix milliseconds, used in upload file keys.
    created_ms: u64,
    client_id: String,
    /// Each finished upload, in post order.
    #[serde(default)]
    uploads: Vec<UploadedItem>,
}

/// One finished upload of a photo or the video.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UploadedItem {
    /// The upload's own ID, `<MD5 of the file>_<admission ms>`.
    client_id: String,
    url: String,
    thumb_url: String,
    md5: String,
    total_size: u64,
    width: u32,
    height: u32,
}

fn purpose(id: &str) -> String {
    format!("moment-post:{id}")
}

async fn work<T: Send + 'static>(action: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(action)
        .await
        .context("account worker stopped")?
}

fn invalid() -> anyhow::Error {
    anyhow::anyhow!(codes::INVALID_MOMENT_POST)
}

fn check_identities(values: &[String], limit: usize) -> Result<()> {
    ensure!(values.len() <= limit, codes::INVALID_MOMENT_POST);
    let mut seen = std::collections::BTreeSet::new();
    for value in values {
        wechat_protocol::ordinary_identity(value).map_err(|_| invalid())?;
        ensure!(seen.insert(value), codes::INVALID_MOMENT_POST);
    }
    Ok(())
}

/// Check a post before it is admitted: text within bounds without control
/// characters other than tab and line feed, at most ten distinct mentions and
/// none for only me, and a non-empty list for a list visibility.
fn validate(request: &MomentPostRequest) -> Result<()> {
    let text = request.content.text();
    ensure!(
        text.len() <= MAX_POST_TEXT_BYTES
            && !text
                .chars()
                .any(|c| c.is_control() && c != '\n' && c != '\t'),
        codes::INVALID_MOMENT_POST
    );
    match &request.content {
        MomentContent::Text { text } => ensure!(!text.is_empty(), codes::INVALID_MOMENT_POST),
        MomentContent::Images { sources, .. } => ensure!(
            (1..=MAX_POST_PHOTOS).contains(&sources.len()),
            codes::INVALID_MOMENT_POST
        ),
        MomentContent::Video { .. } => {}
    }
    for source in request.content.sources() {
        ensure!(
            !source.is_empty() && source.len() <= 128 && !source.chars().any(char::is_control),
            codes::INVALID_MOMENT_POST
        );
    }
    check_identities(&request.mentions, MAX_POST_MENTIONS)?;
    match &request.visibility {
        None | Some(MomentVisibility::Everyone) => {}
        Some(MomentVisibility::OnlyMe) => {
            ensure!(request.mentions.is_empty(), codes::INVALID_MOMENT_POST);
        }
        Some(
            MomentVisibility::VisibleTo { users, label_ids }
            | MomentVisibility::HiddenFrom { users, label_ids },
        ) => {
            check_identities(users, MAX_POST_AUDIENCE)?;
            ensure!(
                label_ids.len() <= MAX_POST_AUDIENCE
                    && label_ids.iter().all(|id| *id != 0)
                    && (!users.is_empty() || !label_ids.is_empty()),
                codes::INVALID_MOMENT_POST
            );
        }
    }
    Ok(())
}

/// The post's content with the uploads finished so far.
fn post_content(request: &MomentPostRequest, uploads: &[UploadedItem]) -> PostContent {
    let media = |item: &UploadedItem| PostMedia {
        url: item.url.clone(),
        thumb_url: item.thumb_url.clone(),
        md5: item.md5.clone(),
        width: item.width,
        height: item.height,
        total_size: item.total_size,
    };
    match &request.content {
        MomentContent::Text { .. } => PostContent::Text,
        MomentContent::Images { .. } => PostContent::Photos(uploads.iter().map(media).collect()),
        MomentContent::Video { .. } => {
            PostContent::Video(uploads.first().map(media).unwrap_or_default())
        }
    }
}

fn post_visibility(visibility: Option<&MomentVisibility>) -> PostVisibility {
    match visibility {
        None | Some(MomentVisibility::Everyone) => PostVisibility::Everyone,
        Some(MomentVisibility::OnlyMe) => PostVisibility::OnlyMe,
        Some(MomentVisibility::VisibleTo { users, label_ids }) => PostVisibility::VisibleTo {
            users: users.clone(),
            tags: label_ids.clone(),
        },
        Some(MomentVisibility::HiddenFrom { users, label_ids }) => PostVisibility::HiddenFrom {
            users: users.clone(),
            tags: label_ids.clone(),
        },
    }
}

fn profile_privacy(visibility: Option<&MomentVisibility>) -> MomentPrivacy {
    match post_visibility(visibility) {
        PostVisibility::Everyone => MomentPrivacy::Everyone,
        PostVisibility::OnlyMe => MomentPrivacy::OnlyMe,
        PostVisibility::VisibleTo { users, tags } => MomentPrivacy::VisibleTo { users, tags },
        PostVisibility::HiddenFrom { users, tags } => MomentPrivacy::HiddenFrom { users, tags },
    }
}

impl PostPlan {
    fn request(&self) -> PostRequest {
        PostRequest {
            object: PostObject {
                username: self.own.clone(),
                create_time: self.create_time,
                text: self.request.content.text().to_owned(),
                content: post_content(&self.request, &self.uploads),
            },
            client_id: self.client_id.clone(),
            visibility: post_visibility(self.request.visibility.as_ref()),
            mentions: self.request.mentions.clone(),
        }
    }

    fn published(&self, tid: u64) -> MomentPublished {
        let content = post_content(&self.request, &self.uploads);
        let kind = match content {
            PostContent::Video(_) => POST_MEDIA_VIDEO,
            _ => POST_MEDIA_PHOTO,
        };
        MomentPublished {
            tid,
            content_style: content.content_style(),
            ui_type: content.ui_type(),
            create_time: self.create_time,
            client_id: self.client_id.clone(),
            text: self.request.content.text().to_owned(),
            media: self
                .uploads
                .iter()
                .map(|item| MomentPublishedMedia {
                    kind,
                    client_id: item.client_id.clone(),
                    width: item.width,
                    height: item.height,
                    md5: item.md5.clone(),
                    buffer_url: item.url.clone(),
                    thumb_url: item.thumb_url.clone(),
                })
                .collect(),
            privacy: profile_privacy(self.request.visibility.as_ref()),
            mentions: self.request.mentions.clone(),
        }
    }
}

/// True when a failed request stopped before it was handed to transport.
fn not_sent(error: &anyhow::Error) -> bool {
    error.is::<wechat_protocol::NativeRequestNotSubmitted>()
        || codes::UNSUPPORTED_SIMULATOR_OPERATION.is(error)
        || codes::ACCOUNT_RUNTIME_REQUIRED.is(error)
}

/// A local failure before a request was handed over.
fn not_submitted(error: anyhow::Error) -> anyhow::Error {
    error.context(wechat_protocol::NativeRequestNotSubmitted)
}

/// The session refused the request before WeChat acted on it.
fn session_refused(error: &anyhow::Error) -> bool {
    authentication_required(error) || codes::SESSION_SUPERSEDED.is_in(error)
}

/// A refusal from the Moments service itself, with its code.
pub(super) fn moments_refusal(error: &anyhow::Error) -> Option<i32> {
    wechat_protocol::ServiceRejected::find(error)
        .filter(|r| matches!(r.service, wechat_protocol::Service::Moments))
        .map(|r| r.code)
}

fn code_of(error: &anyhow::Error, fallback: wechat_error::ErrorCode) -> String {
    wechat_error::ErrorCode::of(error)
        .unwrap_or(fallback)
        .as_str()
        .to_owned()
}

/// How a job that stopped with `error` ends: `sent` says whether its last
/// request was handed over. A refused upload or post fails it, as does one
/// never sent; any other failure after handing a request over leaves the
/// outcome unknown.
fn ended(error: &anyhow::Error, sent: bool, mut result: MomentPostResult) -> MomentPostResult {
    let upload = result.phase == MomentPostPhase::Uploading;
    if !sent || not_sent(error) {
        eprintln!("[wechat-moments] not sent: {error:#}");
        result.phase = MomentPostPhase::Failed;
        result.remote_outcome = MomentPostOutcome::NotAttempted;
        result.code = Some(code_of(error, codes::MOMENTS_REQUEST_FAILED));
    } else if let Some(service) = moments_refusal(error) {
        eprintln!("[wechat-moments] post refused with service code {service}");
        result.phase = MomentPostPhase::Failed;
        result.remote_outcome = MomentPostOutcome::Rejected;
        result.service_code = Some(service);
        result.code = Some(codes::MOMENTS_REJECTED.as_str().to_owned());
    } else if session_refused(error) {
        result.phase = MomentPostPhase::Failed;
        result.remote_outcome = MomentPostOutcome::Rejected;
        result.code = Some(code_of(error, codes::AUTH_REQUIRED));
    } else if upload && cdn_refusal(error) {
        result.phase = MomentPostPhase::Failed;
        result.remote_outcome = MomentPostOutcome::Rejected;
        result.code = Some(codes::MOMENT_UPLOAD_REJECTED.as_str().to_owned());
    } else {
        eprintln!("[wechat-moments] outcome unknown: {error:#}");
        result.phase = MomentPostPhase::NeedsReview;
        result.remote_outcome = MomentPostOutcome::Unknown;
        result.code = Some(
            if upload {
                codes::MOMENT_UPLOAD_UNCERTAIN
            } else {
                codes::MOMENT_POST_UNCERTAIN
            }
            .as_str()
            .to_owned(),
        );
    }
    result
}

/// The CDN refused an upload request: with a refusal code in its reply, or
/// with an HTTP status from 400 to 499, which it answers without storing
/// anything. Any other status (a 5xx) leaves the outcome unknown.
fn cdn_refusal(error: &anyhow::Error) -> bool {
    if let Some(refused) = wechat_protocol::CdnHttpStatus::find(error).filter(|s| s.is_refusal()) {
        eprintln!(
            "[wechat-moments] upload refused with HTTP status {}",
            refused.status
        );
        return true;
    }
    wechat_protocol::ServiceRejected::find(error)
        .is_some_and(|r| matches!(r.service, wechat_protocol::Service::CdnUpload))
}

impl Core {
    /// Publish a post as a job and return the job. With `key`, the same key
    /// and body return the job admitted first, whatever state it reached;
    /// without one, each call admits a new job.
    pub async fn post_moment(
        self: &Arc<Self>,
        account: &str,
        key: Option<&str>,
        request: MomentPostRequest,
    ) -> Result<MomentPostJob> {
        ensure!(
            !self.stopping.load(Ordering::Acquire),
            codes::SERVICE_STOPPING
        );
        // An unknown account keeps the store's own error.
        self.store.account(account)?;
        validate(&request)?;
        let guard = self.lock_account(account).await?;
        // Without a key the job gets one of its own, which no request repeats.
        let key = key.map_or_else(
            || format!("generated:{}", uuid::Uuid::new_v4()),
            str::to_owned,
        );
        let (core, owned) = (self.clone(), account.to_owned());
        let (stored, created) = work(move || {
            let _guard = guard;
            core.admit_moment_post(&owned, &key, request)
        })
        .await?;
        if created {
            let (core, account, id) = (
                self.clone(),
                account.to_owned(),
                stored.operation.id.clone(),
            );
            tokio::spawn(async move {
                if let Err(error) = core.run_moment_post(&account, &id).await {
                    eprintln!("[wechat-moments] post job stopped: {error:#}");
                    let _ = core.end_moment_post(&account, &id, &error).await;
                }
            });
        }
        stored.job()
    }

    /// Store a new job, or find the one stored under the key.
    pub(crate) fn admit_moment_post(
        &self,
        account: &str,
        key: &str,
        request: MomentPostRequest,
    ) -> Result<(StoredMomentPost, bool)> {
        let hash = format!("{:x}", Sha256::digest(serde_json::to_vec(&request)?));
        if let Some(prior) = self.store.moment_post_by_key(account, key, &hash)? {
            return Ok((prior, false));
        }
        let own = self.account_state(account)?.own_username.clone();
        self.check_moment_sources(account, &request)?;
        let created_ms = u64::try_from(chrono::Utc::now().timestamp_millis())?;
        let create_time = u32::try_from(created_ms / 1000)?;
        let client_id = post_client_id(create_time, &post_content(&request, &[]));
        let media = u32::try_from(request.content.sources().len())?;
        let plan = PostPlan {
            request,
            own,
            create_time,
            created_ms,
            client_id: client_id.clone(),
            uploads: vec![],
        };
        let id = uuid::Uuid::new_v4().to_string();
        let stamp = chrono::Utc::now().to_rfc3339();
        let op = Operation {
            id: id.clone(),
            account_id: account.to_owned(),
            kind: MOMENT_POST_KIND.into(),
            state: MomentPostPhase::Pending.state().name().into(),
            result: serde_json::to_value(MomentPostResult {
                media,
                ..Default::default()
            })?,
            created_at: stamp.clone(),
            updated_at: stamp,
        };
        let sealed = self
            .vault
            .seal(account, &purpose(&id), &serde_json::to_vec(&plan)?)?;
        self.store
            .create_moment_post(&op, key, &hash, &client_id, &sealed)
    }

    fn moment_post_plan(&self, account: &str, record: &StoredMomentPost) -> Result<PostPlan> {
        Ok(serde_json::from_slice(&self.vault.open_record(
            account,
            &purpose(&record.operation.id),
            &record.encrypted_request,
        )?)?)
    }

    /// Run a pending job to its end. A job that already started is left
    /// alone: nothing is sent twice.
    pub(crate) async fn run_moment_post(self: &Arc<Self>, account: &str, id: &str) -> Result<()> {
        // One post runs at a time per account; the official client keeps at
        // most one publish task per composer (`SnsPublishTask` is unique by
        // `ui_type`).
        let _turn = self.lock_operation(account, "moment_post").await?;
        let (core, owned, job) = (self.clone(), account.to_owned(), id.to_owned());
        let plan = work(move || {
            let record = core.store.moment_post(&owned, &job)?;
            if record.phase != MomentPostPhase::Pending {
                return Ok(None);
            }
            core.moment_post_plan(&owned, &record).map(Some)
        })
        .await?;
        let Some(mut plan) = plan else {
            return Ok(());
        };
        let prepared = match self.upload_moment_media(account, id, &mut plan).await {
            Ok(prepared) => prepared,
            Err(error) => return self.end_moment_post(account, id, &error).await,
        };
        let request = plan.request();
        let sent = self
            .moment_job_step(
                account,
                id,
                MomentPostPhase::Posting,
                move |core, account, state| {
                    // No account to send with: nothing was sent.
                    let upstream = core.account_upstream(account).map_err(not_submitted)?;
                    upstream
                        .moments(state, &MomentsRequest::Post(Box::new(request)))
                        .and_then(MomentsReply::posted)
                },
            )
            .await;
        let (object, fence) = match sent {
            Ok(sent) => sent,
            Err(error) => return self.end_moment_post(account, id, &error).await,
        };
        let (core, owned, job) = (self.clone(), account.to_owned(), id.to_owned());
        let record = work(move || core.store.moment_post(&owned, &job)).await?;
        let mut result = record.result;
        result.phase = MomentPostPhase::Done;
        result.remote_outcome = MomentPostOutcome::Accepted;
        result.moment_id = Some(object.id.to_string());
        result.code = None;
        let (core, owned, job, done) = (
            self.clone(),
            account.to_owned(),
            id.to_owned(),
            result.clone(),
        );
        work(move || core.store.finish_moment_post(&owned, &job, &done)).await?;
        if let Some(error) = self
            .after_moment_posted(account, &fence, &plan, &object, prepared)
            .await
        {
            result.profile_error = Some(error);
            let (core, owned, job) = (self.clone(), account.to_owned(), id.to_owned());
            work(move || core.store.finish_moment_post(&owned, &job, &result)).await?;
        }
        Ok(())
    }

    /// End a job that stopped with `error`, from whether its last request
    /// was handed over (the job is still marked in flight). A job that
    /// already ended is left as it is.
    async fn end_moment_post(
        self: &Arc<Self>,
        account: &str,
        id: &str,
        error: &anyhow::Error,
    ) -> Result<()> {
        let (core, owned, job) = (self.clone(), account.to_owned(), id.to_owned());
        let record = work(move || core.store.moment_post(&owned, &job)).await?;
        if record.phase.finished() {
            return Ok(());
        }
        let result = ended(error, record.in_flight, record.result);
        let (core, owned, job) = (self.clone(), account.to_owned(), id.to_owned());
        work(move || core.store.finish_moment_post(&owned, &job, &result)).await?;
        Ok(())
    }

    /// Run one network step of job `id` once: with the account lock and the
    /// session fenced, the job moves to `phase` with a request in flight,
    /// under the account's authorization, right before `request` hands it
    /// over; the lock is released while it is out. Returns the reply and the
    /// session fence it was sent under, for the writes that follow.
    async fn moment_job_step<T: Send + 'static>(
        self: &Arc<Self>,
        account: &str,
        id: &str,
        phase: MomentPostPhase,
        request: impl FnOnce(&Core, &str, &mut AccountState) -> Result<T> + Send + 'static,
    ) -> Result<(T, SessionFence)> {
        self.session_request(account, "moments", |fence| {
            let (core, account, id) = (self.clone(), account.to_owned(), id.to_owned());
            async move {
                let guard = core.lock_account(&account).await?;
                let runtime = tokio::runtime::Handle::current();
                work(move || {
                    let mut permit = AccountNetworkPermit {
                        guard: Some(guard),
                        runtime,
                    };
                    // Refuse a profile this daemon may not write before posting.
                    core.write_options(&account, POST_INTENT)?;
                    let mut state = core.session_state(&account, &fence)?;
                    core.ensure_moments_database(&account, &state)?;
                    let expected = core
                        .store
                        .runtime(&account, "account-state")?
                        .context(codes::AUTH_REQUIRED)?;
                    let epoch = core.store.runtime(&account, "logout-epoch")?;
                    let desired = core.store.runtime(&account, "desired")?;
                    let fenced = MomentPostFence {
                        expected: &expected,
                        epoch: epoch.as_deref(),
                        owner: &core.ownership_generation,
                    };
                    ensure!(
                        core.store
                            .begin_moment_post_step(&account, &id, phase, &fenced)?,
                        codes::INVALID_MOMENT_POST_TRANSITION
                    );
                    let reply = permit
                        .transfer(&core, &account, || Ok(request(&core, &account, &mut state)))?;
                    if reply.is_ok() {
                        // The reply is known whatever happens to the saved
                        // credentials; a session that changed meanwhile keeps
                        // its own.
                        if let Err(error) = core.save_network_state(
                            &account,
                            &state,
                            &expected,
                            &fence,
                            desired.as_deref(),
                        ) {
                            eprintln!(
                                "[wechat-moments] credentials after a step not saved: {error:#}"
                            );
                        }
                    }
                    reply.map(|value| (value, fence.clone()))
                })
                .await
            }
        })
        .await
    }

    /// Write after an accepted request: with the account lock, and only while
    /// the session is still the one the request was sent under (`fence`); a
    /// sign-out or a new login since then refuses the write.
    async fn moment_fenced_write<T: Send + 'static>(
        self: &Arc<Self>,
        account: &str,
        fence: &SessionFence,
        write: impl FnOnce(&Core, &str) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let guard = self.lock_account(account).await?;
        let (core, owned, fence) = (self.clone(), account.to_owned(), fence.clone());
        work(move || {
            let _guard = guard;
            core.session_state(&owned, &fence)?;
            write(&core, &owned)
        })
        .await
    }

    /// The official client's writes after a post is accepted: the prepared
    /// media copied into the Moments cache, the feed's first page read again,
    /// then the `<publish_data>` row. Returns the first failure's code; the
    /// post stands either way.
    async fn after_moment_posted(
        self: &Arc<Self>,
        account: &str,
        fence: &SessionFence,
        plan: &PostPlan,
        object: &SnsObject,
        prepared: Vec<PreparedMedia>,
    ) -> Option<String> {
        let mut failure = self
            .keep_moment_media(account, fence, object, prepared)
            .await
            .err();
        // The official client forgets the feed's first-page hash, so the
        // whole first page comes back with the new post.
        self.remember_first_page(account, &MomentTimeline::Feed, String::new());
        if let Err(error) = self
            .refresh_moments(account, MomentTimeline::Feed, 0, None)
            .await
        {
            eprintln!("[wechat-moments] feed not read after a post: {error:#}");
            failure.get_or_insert(code_of(&error, codes::MOMENTS_REQUEST_FAILED));
        }
        let published = plan.published(object.id);
        let kept = self
            .moment_fenced_write(account, fence, move |core, account| {
                let (location, keys) = core.profile_location_keys(account)?;
                let options = core.write_options(account, POST_INTENT)?;
                wechat_profile::apply_moment_published(&location, &keys, &published, &options)?;
                Ok(())
            })
            .await;
        if let Err(error) = kept {
            eprintln!("[wechat-moments] publish record not kept: {error:#}");
            failure.get_or_insert(code_of(&error, codes::MOMENTS_REQUEST_FAILED));
        }
        failure
    }

    /// Delete this account's own post by its decimal ID. The post is read
    /// from the profile, or from WeChat when it is not stored, to check its
    /// author.
    pub async fn delete_moment(
        self: &Arc<Self>,
        account: &str,
        id: &str,
    ) -> Result<MomentDeletion> {
        parse_id(id)?;
        // An unknown account keeps the store's own error.
        self.store.account(account)?;
        self.delete_moment_uncoded(account, id).await.map_err(coded)
    }

    async fn delete_moment_uncoded(
        self: &Arc<Self>,
        account: &str,
        id: &str,
    ) -> Result<MomentDeletion> {
        let tid = parse_id(id)?;
        // Deleting it again leaves it deleted; nothing is sent.
        if self.moment_deleted(account, tid).await? {
            return Ok(MomentDeletion {
                id: tid.to_string(),
                profile_error: None,
            });
        }
        let read = self.moment_post(account, tid, false).await?;
        let (core, owned) = (self.clone(), account.to_owned());
        let own = work(move || Ok(core.account_state(&owned)?.own_username.clone())).await?;
        ensure!(read.post.username == own, codes::MOMENT_NOT_OWN);
        // WeChat already reports it deleted: nothing is sent, and it is
        // recorded as an accepted deletion would be, so lists drop it.
        let created = read.post.create_time;
        if read.deleted {
            let (core, owned) = (self.clone(), account.to_owned());
            let fence = work(move || core.session_fence(&owned)).await?;
            let profile_error = self
                .record_moment_deletion(account, &fence, (tid, created), own)
                .await;
            return Ok(MomentDeletion {
                id: tid.to_string(),
                profile_error,
            });
        }
        let sent = Arc::new(AtomicBool::new(false));
        let marker = sent.clone();
        let result = self
            .session_request(account, "moments", |fence| {
                let (core, account) = (self.clone(), account.to_owned());
                async move {
                    let guard = core.lock_account(&account).await?;
                    let runtime = tokio::runtime::Handle::current();
                    work(move || {
                        let mut permit = AccountNetworkPermit {
                            guard: Some(guard),
                            runtime,
                        };
                        core.write_options(&account, POST_INTENT)?;
                        let mut state = core.session_state(&account, &fence)?;
                        let expected = core
                            .store
                            .runtime(&account, "account-state")?
                            .context(codes::AUTH_REQUIRED)?;
                        let desired = core.store.runtime(&account, "desired")?;
                        marker.store(true, Ordering::Release);
                        let reply = permit.transfer(&core, &account, || {
                            core.moments_read(
                                &account,
                                &mut state,
                                MomentsRequest::DeletePost(tid),
                            )
                            .and_then(MomentsReply::object_op)
                        });
                        if reply.is_ok() {
                            // WeChat deleted the post whatever happens to the
                            // saved credentials; a session that changed
                            // meanwhile keeps its own.
                            if let Err(error) = core.save_network_state(
                                &account,
                                &state,
                                &expected,
                                &fence,
                                desired.as_deref(),
                            ) {
                                eprintln!(
                                    "[wechat-moments] credentials after a deletion not saved: {error:#}"
                                );
                            }
                        }
                        reply.map(|()| fence.clone())
                    })
                    .await
                }
            })
            .await;
        let fence = match result {
            Ok(fence) => fence,
            Err(error) => {
                if !sent.load(Ordering::Acquire) || not_sent(&error) || session_refused(&error) {
                    return Err(error);
                }
                if let Some(service) = moments_refusal(&error) {
                    eprintln!("[wechat-moments] deletion refused with service code {service}");
                    return Err(error.context(codes::MOMENTS_REJECTED));
                }
                return Err(error.context(codes::MOMENT_DELETE_UNCERTAIN));
            }
        };
        let profile_error = self
            .record_moment_deletion(account, &fence, (tid, created), own)
            .await;
        Ok(MomentDeletion {
            id: tid.to_string(),
            profile_error,
        })
    }

    /// Record that WeChat no longer has this account's post: the receipt,
    /// the feed row removed as the official client removes it, then the own
    /// album's first page read again. Returns the code of a failed write.
    async fn record_moment_deletion(
        self: &Arc<Self>,
        account: &str,
        fence: &SessionFence,
        (tid, create_time): (u64, u32),
        own: String,
    ) -> Option<String> {
        let profile_error = self
            .moment_fenced_write(account, fence, move |core, account| {
                // The receipt first: the profile write below may fail. It
                // keeps the creation time for a read after the row is gone.
                let receipt = serde_json::to_vec(&super::read::DeletionReceipt {
                    deleted_at: chrono::Utc::now().timestamp(),
                    create_time,
                })?;
                let kept =
                    core.store
                        .put_runtime(account, &super::read::deleted_key(tid), &receipt);
                let written = (|| {
                    let (location, keys) = core.profile_location_keys(account)?;
                    let options = core.write_options(account, POST_INTENT)?;
                    wechat_profile::apply_moment_deleted(&location, &keys, tid, &options)
                        .map_err(anyhow::Error::from)
                })();
                kept.and(written)
            })
            .await
            .err()
            .map(|error| code_of(&error, codes::MOMENTS_REQUEST_FAILED));
        // As the official client, read the own album's first page again.
        if let Err(error) = self
            .refresh_moments(account, MomentTimeline::Album(own), 0, None)
            .await
        {
            eprintln!("[wechat-moments] album not read after a deletion: {error:#}");
        }
        profile_error
    }
}

#[path = "moments_post_upload.rs"]
mod upload;
use upload::PreparedMedia;
#[path = "moments_post_media.rs"]
mod media;
#[cfg(test)]
#[path = "moments_post_tests.rs"]
mod tests;
