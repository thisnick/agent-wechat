//! Commenting on a Moments post (CGI 213), as a job.
//!
//! A comment runs as a `moment_comment` operation. Its client ID
//! (`sns_comment:<post>_<time>_<sequence>[<target>]`, as the official Linux
//! client forms it) is kept in the job before anything is sent. A repeated
//! comment is a duplicate others see, so a caller may give an idempotency key:
//! the same key returns the same job. Without one each request is its own
//! job, and a caller that repeats it may post the comment twice. A reply to a
//! comment whose author is not a
//! friend is refused before any request, as the official client refuses it.
//! The comment is sent once: when WeChat may have it but the outcome is
//! unknown the job stops at `needs_review` and is never resent. Nothing is
//! written to the profile before WeChat accepts it; its reply's post is then
//! stored as a single post. When the reply holds no post that can be read, the
//! post is read again (CGI 210) for the new comment's ID.
use crate::account_network::AccountNetworkPermit;
use crate::moments::{coded, failed, parse_id, INTENT};
use crate::moments_reactions::{check_comment_id, find_comment, next_sequence, now, refusal};
use crate::moments_types::{MomentCommentOutcome, MomentCommentResult};
use crate::moments_upstream::{MomentsReply, MomentsRequest};
use crate::{moments_view, Core};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use wechat_error::{codes, ErrorCode};
use wechat_profile::SqlValue;
use wechat_protocol::moments::{
    comment_client_id, CommentKind, CommentRequest, ReplyTarget, SnsCommentInfo, SnsObject,
    MAX_COMMENT_BYTES,
};
use wechat_store::{MomentCommentPhase, Operation, MOMENT_COMMENT_KIND};

/// What a comment job sends, sealed in the job.
#[derive(Serialize, Deserialize)]
struct CommentPlan {
    id: u64,
    author: String,
    own: String,
    own_nickname: String,
    text: String,
    create_time: u32,
    client_id: String,
    reply: Option<PlanReply>,
    /// This account's comments on the post when the job was admitted, as
    /// (32-bit, 64-bit) IDs, to tell the new one in the reply.
    known: Vec<(i32, u64)>,
}

/// The comment a reply answers, as the post stored it.
#[derive(Serialize, Deserialize)]
struct PlanReply {
    comment_id: i32,
    comment_id2: u64,
    username: String,
    nickname: String,
    kind: u32,
    source: u32,
    create_time: u32,
}

impl CommentPlan {
    fn request(&self) -> CommentRequest {
        CommentRequest {
            id: self.id,
            author: self.author.clone(),
            own_nickname: self.own_nickname.clone(),
            kind: CommentKind::Comment,
            create_time: self.create_time,
            content: self.text.clone(),
            reply: self.reply.as_ref().map(|r| ReplyTarget {
                comment_id: r.comment_id,
                comment_id2: r.comment_id2,
                username: r.username.clone(),
                nickname: r.nickname.clone(),
                kind: r.kind,
                source: r.source,
                create_time: r.create_time,
            }),
            client_id: self.client_id.clone(),
        }
    }

    /// The new comment's API ID in the post WeChat returned: this account's
    /// comment with this text and reply target that the post did not hold
    /// when the job was admitted and that no other comment job on the post
    /// recorded (`taken`). `None` when no comment fits, or more than one: a
    /// wrong ID would let a later deletion remove another comment.
    fn new_comment(&self, object: &SnsObject, taken: &[String]) -> Option<String> {
        let mut fits = object
            .comments
            .iter()
            .filter(|c| c.username == self.own && c.content == self.text)
            .filter(|c| !self.known.contains(&(c.comment_id, c.comment_id2)))
            .filter(|c| self.answers_the_same(c))
            .map(|c| {
                if c.comment_id2 != 0 {
                    c.comment_id2.to_string()
                } else {
                    c.comment_id.to_string()
                }
            })
            .filter(|id| !taken.contains(id));
        let first = fits.next()?;
        fits.next().is_none().then_some(first)
    }

    /// Whether a comment answers the comment this one answers, or none when
    /// this one is not a reply.
    fn answers_the_same(&self, comment: &SnsCommentInfo) -> bool {
        match &self.reply {
            None => comment.reply_comment_id == 0 && comment.reply_comment_id2 == 0,
            Some(r) => {
                (r.comment_id2 != 0 && comment.reply_comment_id2 == r.comment_id2)
                    || (r.comment_id != 0 && comment.reply_comment_id == r.comment_id)
            }
        }
    }
}

/// A comment to post.
pub struct MomentCommentInput {
    /// Comment text.
    pub text: String,
    /// The ID of the comment to reply to, as the API writes it.
    pub reply_to: Option<String>,
}

/// Whether the contact is a friend: a contact row, not a group, with the
/// friend bit of its flags set.
fn is_friend(contact: &wechat_profile::Contact) -> bool {
    !contact.is_group
        && matches!(contact.raw_fields.get("flag"),
            Some(SqlValue::Integer(flag)) if flag.parse::<i64>().is_ok_and(|flag| flag & 1 != 0))
}

/// Set a result field of a comment operation.
fn set(op: &mut Operation, update: impl FnOnce(&mut MomentCommentResult)) -> Result<()> {
    let mut result: MomentCommentResult = serde_json::from_value(op.result.clone())?;
    update(&mut result);
    op.result = serde_json::to_value(result)?;
    Ok(())
}

impl Core {
    /// Comment on a post or reply to one of its comments, under an
    /// idempotency key. The same key with the same comment returns the same
    /// operation; with another comment it is `idempotency_conflict`.
    pub async fn comment_moment(
        self: &Arc<Self>,
        account: &str,
        id: &str,
        input: MomentCommentInput,
        key: Option<&str>,
    ) -> Result<Operation> {
        let id = parse_id(id)?;
        ensure!(
            !input.text.trim().is_empty() && input.text.len() <= MAX_COMMENT_BYTES,
            codes::INVALID_MOMENTS_REQUEST
        );
        if let Some(reply) = &input.reply_to {
            check_comment_id(reply)?;
        }
        self.store.account(account)?;
        // Without a key the job gets one of its own, which no request repeats.
        let generated;
        let key = match key {
            Some(key) => key,
            None => {
                generated = format!("generated:{}", uuid::Uuid::new_v4());
                generated.as_str()
            }
        };
        self.comment_moment_uncoded(account, id, input, key)
            .await
            .map_err(coded)
    }

    async fn comment_moment_uncoded(
        self: &Arc<Self>,
        account: &str,
        id: u64,
        input: MomentCommentInput,
        key: &str,
    ) -> Result<Operation> {
        let canonical = serde_json::json!({
            "momentId": id.to_string(),
            "text": input.text,
            "replyTo": input.reply_to,
        });
        let hash = format!("{:x}", Sha256::digest(serde_json::to_vec(&canonical)?));
        if let Some(stored) = self
            .store
            .moment_comment_by_key(account, key, Some(&hash))?
        {
            return self.comment_operation(account, stored.operation).await;
        }
        let post = self.live_moment_post(account, id).await?;
        let (own, own_nickname) = self.moments_self(account).await?;
        let reply = match &input.reply_to {
            Some(target) => {
                let target = find_comment(&post, target)?;
                if target.username != own
                    && !self.is_moments_friend(account, &target.username).await?
                {
                    // The official client records the refused reply as a
                    // failed comment before refusing it.
                    let reply = Some((target.comment_id, target.comment_64id));
                    let kind = wechat_profile::MOMENT_ERROR_COMMENT;
                    self.record_moment_failure_locked(account, id, kind, reply, input.text.clone())
                        .await;
                    bail!(codes::MOMENT_REPLY_NOT_ALLOWED);
                }
                Some(PlanReply {
                    comment_id: target.comment_id,
                    comment_id2: target.comment_64id,
                    username: target.username.clone(),
                    nickname: target.nickname.clone(),
                    kind: target.kind as u32,
                    source: target.source as u32,
                    create_time: target.create_time,
                })
            }
            None => None,
        };
        let create_time = now();
        let client_id = comment_client_id(
            id,
            create_time,
            next_sequence(),
            reply.as_ref().map(|r| r.comment_id),
        );
        let known = post
            .extra
            .comments
            .iter()
            .filter(|c| c.username == own)
            .map(|c| (c.comment_id, c.comment_64id))
            .collect();
        let plan = CommentPlan {
            id,
            author: post.username.clone(),
            own,
            own_nickname,
            text: input.text,
            create_time,
            client_id: client_id.clone(),
            reply,
            known,
        };
        // Everything the request needs is checked before the job exists, so
        // a job never stops after it was marked as handed to WeChat for a
        // request that could not be built.
        wechat_protocol::moments::check_comment_request(&plan.own, &plan.request())
            .map_err(|_| anyhow::anyhow!(codes::INVALID_MOMENTS_REQUEST))?;
        let op_id = uuid::Uuid::new_v4().to_string();
        let sealed = self.vault.seal(
            account,
            &format!("moment-comment:{op_id}"),
            &serde_json::to_vec(&plan)?,
        )?;
        let stamp = chrono::Utc::now().to_rfc3339();
        let result = MomentCommentResult {
            moment_id: id.to_string(),
            reply_to: input.reply_to,
            comment_id: None,
            comment: None,
            remote_outcome: MomentCommentOutcome::NotAttempted,
            code: None,
        };
        let op = Operation {
            id: op_id,
            account_id: account.to_owned(),
            kind: MOMENT_COMMENT_KIND.into(),
            state: MomentCommentPhase::Queued.operation_state().into(),
            result: serde_json::to_value(result)?,
            created_at: stamp.clone(),
            updated_at: stamp,
        };
        let (stored, fresh) = self
            .store
            .create_moment_comment(&op, key, &hash, &client_id, &sealed)?;
        if fresh {
            let core = self.clone();
            let account = account.to_owned();
            let id = stored.operation.id.clone();
            tokio::spawn(async move { core.run_moment_comment(&account, &id).await });
        }
        self.comment_operation(account, stored.operation).await
    }

    /// Whether `username` is a friend in this account's contacts.
    async fn is_moments_friend(self: &Arc<Self>, account: &str, username: &str) -> Result<bool> {
        let a = account.to_owned();
        let user = username.to_owned();
        self.read(account, move |core| {
            Ok(core
                .profile_reader_owned(&a)?
                .contact(&user)
                .ok()
                .is_some_and(|contact| is_friend(&contact)))
        })
        .await
    }

    /// The comment operation, with the new comment as the profile stores it
    /// once it succeeded.
    async fn comment_operation(
        self: &Arc<Self>,
        account: &str,
        mut op: Operation,
    ) -> Result<Operation> {
        let result: MomentCommentResult = serde_json::from_value(op.result.clone())?;
        let Some(comment_id) = result.comment_id.clone() else {
            return Ok(op);
        };
        let id = parse_id(&result.moment_id)?;
        let a = account.to_owned();
        let comment = self
            .read(account, move |core| {
                let own = core.profile_username(&a)?;
                let post = core.profile_reader_owned(&a)?.moment(id)?;
                // Only the comments are read, so the share card and the
                // offered media files are not needed.
                Ok(post.map(|post| {
                    moments_view::moment(&post, None, None, None, None, own.as_deref())
                }))
            })
            .await?
            .and_then(|moment| moment.comments.into_iter().find(|c| c.id == comment_id));
        set(&mut op, |r| r.comment = comment)?;
        Ok(op)
    }

    /// Run a queued comment job once. Failures are recorded on the job.
    async fn run_moment_comment(self: Arc<Self>, account: &str, id: &str) {
        if let Err(error) = self.send_moment_comment(account, id).await {
            let code = ErrorCode::of(&error)
                .map_or(codes::MOMENTS_REQUEST_FAILED.as_str(), |c| c.as_str());
            eprintln!("[wechat-moments] a Moments comment stopped with {code}");
            // A job still queued was never sent: it fails as not attempted.
            // One marked as handed over whose outcome was not recorded needs
            // review.
            let unknown = codes::SUBMISSION_OUTCOME_UNKNOWN.as_str();
            let _ = self.store.interrupt_moment_comment(account, id, unknown);
            if let Ok(record) = self.store.moment_comment(account, id) {
                if record.phase == MomentCommentPhase::Queued {
                    let mut op = record.operation;
                    let _ = set(&mut op, |r| r.code = Some(code.to_owned()));
                    let _ = self
                        .store
                        .finish_moment_comment(&op, MomentCommentPhase::Failed);
                }
            }
        }
    }

    async fn send_moment_comment(self: &Arc<Self>, account: &str, id: &str) -> Result<()> {
        let record = self.store.moment_comment(account, id)?;
        if record.phase != MomentCommentPhase::Queued {
            return Ok(());
        }
        let plan: CommentPlan = serde_json::from_slice(&self.vault.open_record(
            account,
            &format!("moment-comment:{id}"),
            &record.encrypted_request,
        )?)?;
        let request = plan.request();
        let read_back = self
            .session_request(account, "moment_comment", |fence| async move {
                let guard = self.lock_account(account).await?;
                let core = self.clone();
                let account = account.to_owned();
                let id = id.to_owned();
                let runtime = tokio::runtime::Handle::current();
                tokio::task::spawn_blocking(move || -> Result<bool> {
                    let mut permit = AccountNetworkPermit {
                        guard: Some(guard),
                        runtime,
                    };
                    crate::upstream::require_moments(&*core.upstream)?;
                    core.write_options(&account, INTENT)?;
                    let mut state = core.session_state(&account, &fence)?;
                    let expected = core
                        .store
                        .runtime(&account, "account-state")?
                        .context(codes::AUTH_REQUIRED)?;
                    let desired = core.store.runtime(&account, "desired")?;
                    let owner = core.ownership_generation.clone();
                    let epoch = fence.logout_epoch.as_deref();
                    if !core
                        .store
                        .begin_moment_comment(&account, &id, &expected, epoch, &owner)?
                    {
                        return Ok(true);
                    }
                    let sent = {
                        let mut reply = Err(anyhow::anyhow!(codes::SUBMISSION_OUTCOME_UNKNOWN));
                        let held = permit.transfer(&core, &account, || {
                            let request = MomentsRequest::Comment(request);
                            reply = core
                                .moments_read(&account, &mut state, request)
                                .and_then(MomentsReply::comment);
                            Ok(())
                        });
                        // The outcome is recorded in any case; the profile is
                        // written only for the session that sent the comment.
                        let same_session = held.is_ok() && {
                            let _ = core.save_network_state(
                                &account,
                                &state,
                                &expected,
                                &fence,
                                desired.as_deref(),
                            );
                            core.session_state(&account, &fence).is_ok()
                        };
                        core.settle_moment_comment(&account, &id, reply, same_session)
                            .and_then(|object| match object {
                                Some(object) if same_session => {
                                    let own = &state.own_username;
                                    core.store_moment_object(&account, own, object)?;
                                    Ok(false)
                                }
                                // Another session's comment is not read back.
                                object => Ok(same_session && object.is_none()),
                            })
                    };
                    if sent.is_err() {
                        // Unless its outcome was recorded, a comment marked as
                        // handed over needs review; it is never sent again.
                        let unknown = codes::SUBMISSION_OUTCOME_UNKNOWN.as_str();
                        let _ = core.store.interrupt_moment_comment(&account, &id, unknown);
                    }
                    sent
                })
                .await
                .context("account worker stopped")?
            })
            .await?;
        if read_back {
            self.read_back_new_comment(account, id, &plan).await;
        }
        Ok(())
    }

    /// The comment IDs other comment jobs on the plan's post recorded.
    fn recorded_comment_ids(
        &self,
        account: &str,
        id: &str,
        plan: &CommentPlan,
    ) -> Result<Vec<String>> {
        self.store
            .recorded_moment_comment_ids(account, &plan.id.to_string(), id)
    }

    /// After WeChat accepted a comment whose reply held no post that could be
    /// read, read the post again with the single-post request, store it and
    /// take the new comment's ID from it: this account's newest comment with
    /// the text that the post did not hold before. Nothing is done for a job
    /// that did not succeed or already has its ID; a failed read leaves the
    /// job succeeded without one.
    async fn read_back_new_comment(self: &Arc<Self>, account: &str, id: &str, plan: &CommentPlan) {
        let Ok(record) = self.store.moment_comment(account, id) else {
            return;
        };
        let has_id = serde_json::from_value::<MomentCommentResult>(record.operation.result.clone())
            .is_ok_and(|r| r.comment_id.is_some());
        if record.phase != MomentCommentPhase::Succeeded || has_id {
            return;
        }
        let read = async {
            let post = plan.id;
            let object = self
                .moments_exchange(
                    account,
                    move |core, account, state, _| {
                        core.moments_read(account, state, MomentsRequest::ObjectDetail(post))
                            .and_then(MomentsReply::object_detail)
                            .map_err(failed("reaction"))
                    },
                    |core, account, state, object: Option<SnsObject>| {
                        if let Some(object) = &object {
                            let own = &state.own_username;
                            core.store_moment_object(account, own, object.clone())?;
                        }
                        Ok(object)
                    },
                )
                .await?;
            let Some(object) = object else {
                return Ok(());
            };
            let taken = self.recorded_comment_ids(account, id, plan)?;
            let comment = plan.new_comment(&object, &taken);
            if comment.is_some() {
                let mut op = record.operation;
                set(&mut op, |r| r.comment_id = comment)?;
                self.store
                    .finish_moment_comment(&op, MomentCommentPhase::Succeeded)?;
            }
            anyhow::Ok(())
        };
        if let Err(error) = read.await {
            let code = ErrorCode::of(&error)
                .map_or(codes::MOMENTS_REQUEST_FAILED.as_str(), |c| c.as_str());
            eprintln!("[wechat-moments] reading a commented post again failed with {code}");
        }
    }

    /// Record what WeChat answered a sent comment: accepted with the new
    /// comment's ID, refused, or unknown (`needs_review`, never resent). An
    /// unknown outcome's error is returned so the session can be renewed. A
    /// refusal is also recorded in the profile, for the `same_session` only.
    fn settle_moment_comment(
        &self,
        account: &str,
        id: &str,
        reply: Result<Option<SnsObject>>,
        same_session: bool,
    ) -> Result<Option<SnsObject>> {
        let record = self.store.moment_comment(account, id)?;
        let mut op = record.operation;
        let plan: CommentPlan = serde_json::from_slice(&self.vault.open_record(
            account,
            &format!("moment-comment:{id}"),
            &record.encrypted_request,
        )?)?;
        match reply {
            Ok(object) => {
                // WeChat accepted it: a failed lookup leaves the ID unset
                // rather than the outcome unknown.
                let comment = match self.recorded_comment_ids(account, id, &plan) {
                    Ok(taken) => object.as_ref().and_then(|o| plan.new_comment(o, &taken)),
                    Err(_) => None,
                };
                set(&mut op, |r| {
                    r.remote_outcome = MomentCommentOutcome::Accepted;
                    r.comment_id = comment;
                })?;
                self.store
                    .finish_moment_comment(&op, MomentCommentPhase::Succeeded)?;
                Ok(object)
            }
            Err(error) if refusal(&error).is_some() => {
                let code = refusal(&error);
                eprintln!("[wechat-moments] comment rejected with service code {code:?}");
                set(&mut op, |r| {
                    r.remote_outcome = MomentCommentOutcome::Rejected;
                    r.code = Some(codes::MOMENTS_REJECTED.as_str().to_owned());
                })?;
                self.store
                    .finish_moment_comment(&op, MomentCommentPhase::Failed)?;
                // Recorded as the official client records a failed comment.
                let kind = wechat_profile::moment_error_type(true, code);
                let reply = plan.reply.as_ref().map(|r| (r.comment_id, r.comment_id2));
                if same_session {
                    self.record_moment_failure(account, plan.id, kind, reply, &plan.text);
                }
                Ok(None)
            }
            Err(error) => {
                set(&mut op, |r| {
                    r.remote_outcome = MomentCommentOutcome::Unknown;
                    r.code = Some(codes::SUBMISSION_OUTCOME_UNKNOWN.as_str().to_owned());
                })?;
                self.store
                    .finish_moment_comment(&op, MomentCommentPhase::NeedsReview)?;
                Err(error)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(reply: Option<i32>) -> CommentPlan {
        CommentPlan {
            id: 1,
            author: "wxid_author".into(),
            own: "wxid_self".into(),
            own_nickname: "Self".into(),
            text: "hello".into(),
            create_time: 1,
            client_id: "sns_comment:1_1_0".into(),
            reply: reply.map(|comment_id| PlanReply {
                comment_id,
                comment_id2: 0,
                username: "wxid_friend".into(),
                nickname: String::new(),
                kind: 2,
                source: 0,
                create_time: 1,
            }),
            known: vec![(41, 0)],
        }
    }

    fn comment(id: i32, reply: i32) -> SnsCommentInfo {
        SnsCommentInfo {
            username: "wxid_self".into(),
            content: "hello".into(),
            comment_id: id,
            reply_comment_id: reply,
            ..Default::default()
        }
    }

    fn post(comments: Vec<SnsCommentInfo>) -> SnsObject {
        SnsObject {
            id: 1,
            comments,
            ..Default::default()
        }
    }

    #[test]
    fn the_new_comment_is_the_only_one_that_fits() {
        let plain = plan(None);
        // Comment 41 was there before and 42 is another job's.
        let taken = vec!["42".to_owned()];
        let object = post(vec![comment(41, 0), comment(42, 0), comment(43, 0)]);
        assert_eq!(plain.new_comment(&object, &taken).as_deref(), Some("43"));
        // Two comments with the same text that fit: neither is taken.
        let two = post(vec![comment(43, 0), comment(44, 0)]);
        assert_eq!(plain.new_comment(&two, &[]), None);
        // The reply target must match: a reply for a plain comment, and the
        // other way round, does not fit.
        let mixed = post(vec![comment(44, 9), comment(45, 0)]);
        assert_eq!(plain.new_comment(&mixed, &[]).as_deref(), Some("45"));
        assert_eq!(
            plan(Some(9)).new_comment(&mixed, &[]).as_deref(),
            Some("44")
        );
        assert_eq!(plan(Some(8)).new_comment(&mixed, &[]), None);
    }
}
