//! Liking, unliking and deleting a comment on a Moments post, as the official
//! Linux client does: nothing is written before the request; a like's reply
//! carries the post, which is stored as a single post; an unlike or comment
//! deletion carries none, so the like or comment is removed from the stored
//! post. A post that is not stored is read first: its author is needed.
//!
//! Each request is sent once. The official client resends a failed like up
//! to three times; here a failure is returned with its code and the caller
//! may repeat, which leaves the same state.
use crate::account_network::AccountNetworkPermit;
use crate::moments::{coded, failed, parse_id, INTENT};
use crate::moments_types::Moment;
use crate::moments_upstream::{MomentsReply, MomentsRequest};
use crate::{moments_view, Core, SessionFence};
use anyhow::{bail, Context, Result};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use wechat_error::codes;
use wechat_profile::{MomentEdit, MomentInteraction, MomentPost, MomentTimeline};
use wechat_protocol::moments::{CommentKind, CommentRequest, ObjectOp, SnsObject};
use wechat_protocol::AccountState;

/// The sequence in like and comment client IDs. The official client counts
/// from zero in each process, as this does.
static SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// The next client ID sequence number.
pub(crate) fn next_sequence() -> u64 {
    SEQUENCE.fetch_add(1, Ordering::Relaxed)
}

/// The current Unix time in seconds. The official client uses its
/// server-adjusted clock; this uses the local one.
pub(crate) fn now() -> u32 {
    u32::try_from(wechat_store::unix_seconds()).unwrap_or(u32::MAX)
}

/// The decimal ID the API gives a stored comment: its 64-bit ID when set,
/// otherwise its 32-bit one.
pub(crate) fn comment_key(comment: &MomentInteraction) -> String {
    if comment.comment_64id != 0 {
        comment.comment_64id.to_string()
    } else {
        comment.comment_id.to_string()
    }
}

/// Check a comment ID as the API writes it: decimal, signed for a 32-bit ID.
pub(crate) fn check_comment_id(id: &str) -> Result<()> {
    let digits = id.strip_prefix('-').unwrap_or(id);
    anyhow::ensure!(
        !digits.is_empty() && digits.len() <= 20 && digits.bytes().all(|b| b.is_ascii_digit()),
        codes::INVALID_MOMENTS_REQUEST
    );
    Ok(())
}

/// The stored comment with the API's decimal ID `id`.
pub(crate) fn find_comment<'a>(post: &'a MomentPost, id: &str) -> Result<&'a MomentInteraction> {
    post.extra
        .comments
        .iter()
        .find(|c| !c.deleted && comment_key(c) == id)
        .context(codes::MOMENT_COMMENT_NOT_FOUND)
}

/// The Moments service's code when WeChat definitely refused a request.
pub(crate) fn refusal(error: &anyhow::Error) -> Option<i32> {
    error
        .downcast_ref::<wechat_protocol::ServiceRejected>()
        .filter(|r| matches!(r.service, wechat_protocol::Service::Moments))
        .map(|r| r.code)
}

impl Core {
    /// Record a like or comment that definitely failed in the profile's
    /// `SnsErrorMessage`, as the official client does, with the stored post as
    /// its snapshot. The caller holds the account lock and checked that the
    /// session is still the one that sent it. Never called for an unknown
    /// outcome. A failure to record is logged, never returned.
    pub(crate) fn record_moment_failure(
        &self,
        account: &str,
        id: u64,
        error_type: u32,
        reply: Option<(i32, u64)>,
        text: &str,
    ) {
        if self
            .write_moment_failure(account, id, error_type, reply, text)
            .is_err()
        {
            eprintln!(
                "[wechat-moments] a failed like or comment could not be recorded in the profile"
            );
        }
    }

    fn write_moment_failure(
        &self,
        account: &str,
        id: u64,
        error_type: u32,
        reply: Option<(i32, u64)>,
        text: &str,
    ) -> Result<()> {
        let snapshot = self
            .profile_reader_owned(account)?
            .moment_content(id)?
            .unwrap_or_default();
        let row =
            wechat_profile::stage_moment_error(error_type, now(), id, &snapshot, reply, text)?;
        let (location, keys) = self.profile_location_keys(account)?;
        let options = self.write_options(account, INTENT)?;
        wechat_profile::apply_moment_error(&location, &keys, &row, &options)?;
        Ok(())
    }

    /// [`Self::record_moment_failure`] under the account lock, unless the
    /// account signed out.
    pub(crate) async fn record_moment_failure_locked(
        self: &Arc<Self>,
        account: &str,
        id: u64,
        error_type: u32,
        reply: Option<(i32, u64)>,
        text: String,
    ) {
        let Ok(guard) = self.lock_account(account).await else {
            return;
        };
        let core = self.clone();
        let account = account.to_owned();
        let _ = tokio::task::spawn_blocking(move || {
            let _guard = guard;
            if core.account_state(&account).is_ok() {
                core.record_moment_failure(&account, id, error_type, reply, &text);
            }
        })
        .await;
    }

    /// This account's WeChat ID and display name, from its own contact row
    /// (its WeChat ID when it has none).
    pub(crate) async fn moments_self(self: &Arc<Self>, account: &str) -> Result<(String, String)> {
        let a = account.to_owned();
        self.read(account, move |core| {
            let own = core.profile_username(&a)?.context(codes::AUTH_REQUIRED)?;
            let nickname = core
                .profile_reader_owned(&a)
                .ok()
                .and_then(|reader| reader.contact(&own).ok())
                .and_then(|contact| contact.nickname)
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| own.clone());
            Ok((own, nickname))
        })
        .await
    }

    /// Run `send`'s requests on one session, then `store` what they gave
    /// while the account is still held. Nothing is stored for a session that
    /// signed out or changed while the requests were out.
    pub(crate) async fn moments_exchange<R: Send + 'static, T: Send + 'static>(
        self: &Arc<Self>,
        account: &str,
        send: impl FnOnce(&Core, &str, &mut AccountState, &SessionFence) -> Result<R> + Send + 'static,
        store: impl FnOnce(&Core, &str, &AccountState, R) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        self.session_request(account, "moments", |fence| async move {
            let guard = self.lock_account(account).await?;
            let core = self.clone();
            let account = account.to_owned();
            let runtime = tokio::runtime::Handle::current();
            tokio::task::spawn_blocking(move || -> Result<T> {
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
                // Without the account held again, nothing is saved.
                let reply = permit.transfer(&core, &account, || {
                    Ok(send(&core, &account, &mut state, &fence))
                })?;
                // Keep what the request changed in the account state, also
                // after a failure.
                core.save_network_state(&account, &state, &expected, &fence, desired.as_deref())?;
                store(&core, &account, &state, reply?)
            })
            .await
            .context("account worker stopped")?
        })
        .await
    }

    /// Store the post a like or comment reply, or a read after it, carried, as
    /// a single post. The caller holds the account.
    pub(crate) fn store_moment_object(
        &self,
        account: &str,
        own: &str,
        object: SnsObject,
    ) -> Result<()> {
        let page = crate::moments::FetchedPage::post(Some(object));
        self.store_moments(account, own, &MomentTimeline::Feed, 0, true, page)?;
        Ok(())
    }

    /// Send an unlike or a comment deletion once and, when WeChat accepted
    /// it, remove the like or comment from the stored post.
    async fn remove_from_moment(
        self: &Arc<Self>,
        account: &str,
        id: u64,
        op: ObjectOp,
        edit: MomentEdit,
    ) -> Result<()> {
        self.moments_exchange(
            account,
            move |core, account, state, _| {
                core.moments_read(account, state, MomentsRequest::ObjectOp(id, op))
                    .and_then(MomentsReply::object_op)
                    .map_err(failed("reaction"))
            },
            move |core, account, _, ()| core.edit_stored_moment(account, id, &edit),
        )
        .await
    }

    /// Remove a like or comment from the stored post. The caller holds the
    /// account.
    fn edit_stored_moment(&self, account: &str, id: u64, edit: &MomentEdit) -> Result<()> {
        let Some(content) = self.profile_reader_owned(account)?.moment_content(id)? else {
            return Ok(());
        };
        // Nothing to remove (already gone): the row stays as it is.
        let Some(row) = wechat_profile::stage_moment_edit(&content, edit)? else {
            return Ok(());
        };
        if row.tid != id {
            bail!(codes::MOMENTS_REPLY_INVALID);
        }
        let (location, keys) = self.profile_location_keys(account)?;
        let options = self.write_options(account, INTENT)?;
        wechat_profile::apply_moment(&location, &keys, &row, &options)?;
        Ok(())
    }

    /// The stored post as the API returns it, with its share card.
    pub(crate) async fn stored_moment_payload(
        self: &Arc<Self>,
        account: &str,
        id: u64,
    ) -> Result<Moment> {
        let post = self.live_moment_post(account, id).await?;
        let a = account.to_owned();
        self.read(account, move |core| {
            let own = core.profile_username(&a)?;
            let reader = core.profile_reader_owned(&a)?;
            let cards = moments_view::cards(&reader, [(id, &post)])?;
            let channels = moments_view::channels_posts(&reader, [(id, &post)])?;
            let places = moments_view::place_ids(&reader, [(id, &post)])?;
            let files = moments_view::media_files(&reader, [(id, &post)])?;
            let mut moment = moments_view::moment(
                &post,
                cards.get(&id),
                channels.get(&id),
                files.get(&id),
                places.get(&id).map(String::as_str),
                own.as_deref(),
            );
            moment.pinned = moments_view::pinned(&reader, own.as_deref(), &[id])?.contains(&id);
            Ok(moment)
        })
        .await
    }

    /// Like a post. The like is sent whatever the stored post holds, as the
    /// official client sends it when tapped: the Moments sync does not bring
    /// this account's likes on other posts up to date, and a repeated like
    /// leaves the same state.
    pub async fn like_moment(self: &Arc<Self>, account: &str, id: &str) -> Result<Moment> {
        let id = parse_id(id)?;
        self.store.account(account)?;
        async {
            let post = self.live_moment_post(account, id).await?;
            let (_, nickname) = self.moments_self(account).await?;
            let create_time = now();
            let request = CommentRequest {
                id,
                author: post.username.clone(),
                own_nickname: nickname,
                kind: CommentKind::Like,
                create_time,
                content: String::new(),
                reply: None,
                client_id: wechat_protocol::moments::comment_client_id(
                    id,
                    create_time,
                    next_sequence(),
                    None,
                ),
            };
            let stored = self
                .moments_exchange(
                    account,
                    move |core, account, state, _| {
                        let reply = core
                            .moments_read(account, state, MomentsRequest::Comment(request))
                            .and_then(MomentsReply::comment)
                            .map_err(failed("reaction"));
                        match reply {
                            // Kept, to be recorded once the session is checked.
                            Err(error) if refusal(&error).is_some() => Ok(Err(error)),
                            reply => reply.map(Ok),
                        }
                    },
                    move |core, account, state, reply| match reply {
                        Ok(Some(object)) => {
                            core.store_moment_object(account, &state.own_username, object)?;
                            Ok(true)
                        }
                        Ok(None) => Ok(false),
                        Err(error) => {
                            // Only a definite refusal is recorded, as a
                            // failed like.
                            let kind = wechat_profile::moment_error_type(false, refusal(&error));
                            core.record_moment_failure(account, id, kind, None, "");
                            Err(error)
                        }
                    },
                )
                .await?;
            if !stored {
                self.refresh_moments(account, MomentTimeline::Feed, 0, Some(id))
                    .await?;
            }
            self.stored_moment_payload(account, id).await
        }
        .await
        .map_err(coded)
    }

    /// Take this account's like back. It is sent whatever the stored post
    /// holds, as a like is. The like flag stays as it is: the official client
    /// leaves it set.
    pub async fn unlike_moment(self: &Arc<Self>, account: &str, id: &str) -> Result<Moment> {
        let id = parse_id(id)?;
        self.store.account(account)?;
        async {
            self.live_moment_post(account, id).await?;
            let (own, _) = self.moments_self(account).await?;
            self.remove_from_moment(account, id, ObjectOp::Unlike, MomentEdit::RemoveLike(own))
                .await?;
            self.stored_moment_payload(account, id).await
        }
        .await
        .map_err(coded)
    }

    /// Delete one of this account's comments, named by the decimal ID the API
    /// gives it. WeChat is sent its 32-bit ID, as the official client sends.
    pub async fn delete_moment_comment(
        self: &Arc<Self>,
        account: &str,
        id: &str,
        comment: &str,
    ) -> Result<Moment> {
        let id = parse_id(id)?;
        check_comment_id(comment)?;
        self.store.account(account)?;
        async {
            let post = self.live_moment_post(account, id).await?;
            let (own, _) = self.moments_self(account).await?;
            let target = find_comment(&post, comment)?;
            if target.username != own {
                bail!(codes::MOMENT_COMMENT_NOT_OWN);
            }
            // The request names a comment by its 32-bit ID only.
            if target.comment_id == 0 {
                bail!(codes::MOMENT_COMMENT_NOT_DELETABLE);
            }
            let (comment_id, comment_64id) = (target.comment_id, target.comment_64id);
            let edit = MomentEdit::RemoveComment {
                comment_id,
                comment_64id,
            };
            let op = ObjectOp::DeleteComment { comment_id };
            self.remove_from_moment(account, id, op, edit).await?;
            self.stored_moment_payload(account, id).await
        }
        .await
        .map_err(coded)
    }
}

#[cfg(test)]
#[path = "moments_reactions_tests.rs"]
mod tests;
