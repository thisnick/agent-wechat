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
use crate::authentication_required;
use crate::moments_post_types::{
    MomentContent, MomentDeletion, MomentPostRequest, MomentVisibility,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicBool, Ordering};
use wechat_profile::{MomentPrivacy, MomentPublished};
use wechat_protocol::moments::{
    post_client_id, ObjectOp, PostContent, PostObject, PostRequest, PostVisibility,
    MAX_POST_AUDIENCE, MAX_POST_MENTIONS, MAX_POST_TEXT_BYTES,
};
use wechat_store::{
    MomentPostFence, MomentPostJob, MomentPostOutcome, MomentPostPhase, MomentPostResult,
    Operation, StoredMomentPost, MOMENT_POST_KIND,
};

/// The durable intent named for the profile writes after a post or a
/// deletion.
const POST_INTENT: &str = "moments-post";

/// The receipt kept once WeChat accepts the deletion of this account's own
/// post: WeChat refuses a later lookup of the post, and the official profile
/// keeps no row a lookup by ID finds, so reads answer `moment_not_found` from
/// it without asking.
fn deleted_key(id: u64) -> String {
    format!("moment-deleted:{id}")
}

/// What a post job runs from, sealed in the sidecar.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PostPlan {
    request: MomentPostRequest,
    /// This account's WeChat ID when the job was admitted.
    own: String,
    /// The post's creation time, also the client ID's time.
    create_time: u32,
    client_id: String,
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

fn post_content(request: &MomentPostRequest) -> PostContent {
    match &request.content {
        MomentContent::Text { .. } => PostContent::Text,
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
                content: post_content(&self.request),
            },
            client_id: self.client_id.clone(),
            visibility: post_visibility(self.request.visibility.as_ref()),
            mentions: self.request.mentions.clone(),
        }
    }

    fn published(&self, tid: u64) -> MomentPublished {
        let content = post_content(&self.request);
        MomentPublished {
            tid,
            content_style: content.content_style(),
            ui_type: content.ui_type(),
            create_time: self.create_time,
            client_id: self.client_id.clone(),
            text: self.request.content.text().to_owned(),
            media: vec![],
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

/// The session refused the request before WeChat acted on it.
fn session_refused(error: &anyhow::Error) -> bool {
    authentication_required(error) || codes::SESSION_SUPERSEDED.is_in(error)
}

/// A refusal from the Moments service itself, with its code.
fn moments_refusal(error: &anyhow::Error) -> Option<i32> {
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

/// How a job that stopped with `error` ends, from the phase it reached.
fn ended(
    error: &anyhow::Error,
    phase: MomentPostPhase,
    mut result: MomentPostResult,
) -> MomentPostResult {
    if phase == MomentPostPhase::Pending || not_sent(error) {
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
    } else {
        eprintln!("[wechat-moments] post outcome unknown: {error:#}");
        result.phase = MomentPostPhase::NeedsReview;
        result.remote_outcome = MomentPostOutcome::Unknown;
        result.code = Some(codes::MOMENT_POST_UNCERTAIN.as_str().to_owned());
    }
    result
}

impl Core {
    /// Publish a post as a job under `key` and return the job. The same key
    /// and body return the job admitted first, whatever state it reached.
    pub async fn post_moment(
        self: &Arc<Self>,
        account: &str,
        key: &str,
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
        let (core, owned, key) = (self.clone(), account.to_owned(), key.to_owned());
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
                    let _ = core.settle_moment_post(&account, &id, &error).await;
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
        let create_time = wechat_protocol::wire::unix_time()?;
        let client_id = post_client_id(create_time, &post_content(&request));
        let plan = PostPlan {
            request,
            own,
            create_time,
            client_id: client_id.clone(),
        };
        let id = uuid::Uuid::new_v4().to_string();
        let stamp = chrono::Utc::now().to_rfc3339();
        let op = Operation {
            id: id.clone(),
            account_id: account.to_owned(),
            kind: MOMENT_POST_KIND.into(),
            state: MomentPostPhase::Pending.state().name().into(),
            result: serde_json::to_value(MomentPostResult::default())?,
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
        let (core, owned, job) = (self.clone(), account.to_owned(), id.to_owned());
        let (record, plan) = work(move || {
            let record = core.store.moment_post(&owned, &job)?;
            let plan = core.moment_post_plan(&owned, &record)?;
            Ok((record, plan))
        })
        .await?;
        if record.phase != MomentPostPhase::Pending {
            return Ok(());
        }
        let sent = self.send_moment_post(account, id, plan.request()).await;
        let (core, owned, job) = (self.clone(), account.to_owned(), id.to_owned());
        let record = work(move || core.store.moment_post(&owned, &job)).await?;
        let object = match sent {
            Ok(object) => object,
            Err(error) => {
                let result = ended(&error, record.phase, record.result);
                let (core, owned, job) = (self.clone(), account.to_owned(), id.to_owned());
                work(move || core.store.finish_moment_post(&owned, &job, &result)).await?;
                return Ok(());
            }
        };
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
        if let Some(error) = self.after_moment_posted(account, &plan, &object).await {
            result.profile_error = Some(error);
            let (core, owned, job) = (self.clone(), account.to_owned(), id.to_owned());
            work(move || core.store.finish_moment_post(&owned, &job, &result)).await?;
        }
        Ok(())
    }

    /// End a job that stopped on an unexpected error, from the phase it
    /// reached.
    async fn settle_moment_post(
        self: &Arc<Self>,
        account: &str,
        id: &str,
        error: &anyhow::Error,
    ) -> Result<()> {
        let message = anyhow::anyhow!("{error:#}");
        let (core, owned, job) = (self.clone(), account.to_owned(), id.to_owned());
        work(move || {
            let record = core.store.moment_post(&owned, &job)?;
            if record.phase.finished() {
                return Ok(());
            }
            let phase = if record.in_flight || record.phase == MomentPostPhase::Posting {
                MomentPostPhase::Posting
            } else {
                MomentPostPhase::Pending
            };
            let result = ended(&message, phase, record.result);
            core.store.finish_moment_post(&owned, &job, &result)?;
            Ok(())
        })
        .await
    }

    /// Send the post request once, with the account lock released while it
    /// is out and the job marked in flight, under the account's authorization,
    /// right before it is handed over.
    async fn send_moment_post(
        self: &Arc<Self>,
        account: &str,
        id: &str,
        request: PostRequest,
    ) -> Result<SnsObject> {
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
                    crate::upstream::require_native(core.upstream.kind())?;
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
                        core.store.begin_moment_post_step(
                            &account,
                            &id,
                            MomentPostPhase::Posting,
                            &fenced
                        )?,
                        codes::INVALID_MOMENT_POST_TRANSITION
                    );
                    let reply = permit.transfer(&core, &account, || {
                        Ok(core
                            .moments_read(
                                &account,
                                &mut state,
                                MomentsRequest::Post(Box::new(request)),
                            )
                            .and_then(MomentsReply::posted))
                    })?;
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
                                "[wechat-moments] credentials after a post not saved: {error:#}"
                            );
                        }
                    }
                    reply
                })
                .await
            }
        })
        .await
    }

    /// The official client's writes after a post is accepted: the feed's
    /// first page read again, then the `<publish_data>` row. Returns the
    /// first failure's code; the post stands either way.
    async fn after_moment_posted(
        self: &Arc<Self>,
        account: &str,
        plan: &PostPlan,
        object: &SnsObject,
    ) -> Option<String> {
        let mut failure = None;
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
        let (core, owned, published) =
            (self.clone(), account.to_owned(), plan.published(object.id));
        let kept = work(move || {
            let (location, keys) = core.profile_location_keys(&owned)?;
            let options = core.write_options(&owned, POST_INTENT)?;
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

    /// Whether WeChat accepted this account's deletion of the post.
    pub(crate) async fn moment_deleted(self: &Arc<Self>, account: &str, id: u64) -> Result<bool> {
        let owned = account.to_owned();
        self.read(account, move |core| {
            Ok(core.store.runtime(&owned, &deleted_key(id))?.is_some())
        })
        .await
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
        let post = self.moment_post(account, tid, false).await?;
        let (core, owned) = (self.clone(), account.to_owned());
        let own = work(move || Ok(core.account_state(&owned)?.own_username.clone())).await?;
        ensure!(post.username == own, codes::MOMENT_NOT_OWN);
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
                        crate::upstream::require_native(core.upstream.kind())?;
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
                                MomentsRequest::ObjectOp(tid, ObjectOp::Delete),
                            )
                            .and_then(MomentsReply::object_op_done)
                        });
                        if reply.is_ok() {
                            core.save_network_state(
                                &account,
                                &state,
                                &expected,
                                &fence,
                                desired.as_deref(),
                            )?;
                        }
                        reply
                    })
                    .await
                }
            })
            .await;
        if let Err(error) = result {
            if !sent.load(Ordering::Acquire) || not_sent(&error) || session_refused(&error) {
                return Err(error);
            }
            if let Some(service) = moments_refusal(&error) {
                eprintln!("[wechat-moments] deletion refused with service code {service}");
                return Err(error.context(codes::MOMENTS_REJECTED));
            }
            return Err(error.context(codes::MOMENT_DELETE_UNCERTAIN));
        }
        let (core, owned) = (self.clone(), account.to_owned());
        let profile_error = work(move || {
            // The receipt first: the profile write below may fail.
            let stamp = chrono::Utc::now().timestamp().to_string();
            let kept = core
                .store
                .put_runtime(&owned, &deleted_key(tid), stamp.as_bytes());
            let written = (|| {
                let (location, keys) = core.profile_location_keys(&owned)?;
                let options = core.write_options(&owned, POST_INTENT)?;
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
        Ok(MomentDeletion {
            id: tid.to_string(),
            profile_error,
        })
    }
}

#[cfg(test)]
#[path = "moments_post_tests.rs"]
mod tests;
