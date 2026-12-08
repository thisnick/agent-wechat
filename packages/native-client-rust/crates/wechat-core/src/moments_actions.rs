//! Moments interactions (like, unlike, comment, reply, delete comment, delete
//! own post) and Moments sync (`mmsnssync`).
use crate::account_network::AccountNetworkPermit;
use crate::moments::{coded, failed, parse_id};
use crate::moments_types::{Moment, MomentCommentInput, MomentSyncEvent, MomentSyncPage};
use crate::moments_upstream::{MomentsReply, MomentsRequest};
use crate::{moments_view, Core};
use anyhow::{bail, ensure, Context, Result};
use base64::Engine;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use wechat_error::codes;
use wechat_protocol::moments::{
    MomentActionRequest, MomentReplyTargetOwned, MomentsSyncBatch, SnsObject,
};

const INTENT: &str = "moments-write";
static ACTION_SEQUENCE: AtomicU64 = AtomicU64::new(1);

fn now_secs() -> u32 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u32::try_from(d.as_secs()).unwrap_or(u32::MAX))
        .unwrap_or(1)
        .max(1)
}

fn own_display_name(core: &Core, account: &str, own: &str) -> String {
    core.profile_reader_owned(account)
        .ok()
        .and_then(|r| r.contact(own).ok())
        .and_then(|c| {
            c.nickname
                .filter(|n| !n.trim().is_empty())
                .or_else(|| (!c.label.trim().is_empty()).then_some(c.label))
        })
        .unwrap_or_else(|| own.to_owned())
}

fn store_updated_object(
    core: &Core,
    account: &str,
    own: &str,
    object: &SnsObject,
) -> Result<Moment> {
    let fan = object.username == own
        || core
            .profile_reader_owned(account)
            .ok()
            .and_then(|r| r.contact(&object.username).ok())
            .is_some_and(|c| !c.is_group);
    let staged = wechat_profile::stage_moment(&moments_view::object_input(object), fan)?;
    let (location, keys) = core.profile_location_keys(account)?;
    let options = core.write_options(account, INTENT)?;
    wechat_profile::apply_moment(&location, &keys, &staged, &options)?;
    let stored = core
        .profile_reader_owned(account)?
        .moment(object.id)?
        .context(codes::MOMENT_NOT_FOUND)?;
    Ok(moments_view::moment(&stored, Some(own)))
}

impl Core {
    async fn resolve_post_for_action(
        self: &Arc<Self>,
        account: &str,
        id: &str,
        tid: u64,
    ) -> Result<Moment> {
        let a = account.to_owned();
        let existing = self
            .read(account, move |core| {
                let own = core.profile_username(&a)?;
                let post = core.profile_reader_owned(&a)?.moment(tid)?;
                Ok(post.map(|p| moments_view::moment(&p, own.as_deref())))
            })
            .await?;
        match existing {
            Some(m) => Ok(m),
            None => self.moment(account, id, true).await,
        }
    }

    async fn run_comment_action(
        self: &Arc<Self>,
        account: &str,
        tid: u64,
        publisher: String,
        action_type: u32,
        content: String,
        reply_to: Option<MomentReplyTargetOwned>,
    ) -> Result<Moment> {
        let updated: Option<SnsObject> = self
            .session_request(account, "moments-action", |fence| async move {
                let guard = self.lock_account(account).await?;
                let core = self.clone();
                let account_owned = account.to_owned();
                let runtime = tokio::runtime::Handle::current();
                tokio::task::spawn_blocking(move || -> Result<Option<SnsObject>> {
                    let mut permit = AccountNetworkPermit {
                        guard: Some(guard),
                        runtime,
                    };
                    crate::upstream::require_native(core.upstream.kind())?;
                    core.write_options(&account_owned, INTENT)?;
                    let mut state = core.session_state(&account_owned, &fence)?;
                    let expected = core
                        .store
                        .runtime(&account_owned, "account-state")?
                        .context(codes::AUTH_REQUIRED)?;
                    let desired = core.store.runtime(&account_owned, "desired")?;
                    core.ensure_moments_database(&account_owned, &state)?;
                    let own = state.own_username.clone();
                    let own_display_name = own_display_name(&core, &account_owned, &own);
                    let req = MomentActionRequest {
                        object_id: tid,
                        publisher,
                        own_display_name,
                        action_type,
                        content,
                        created_at: now_secs(),
                        sequence: ACTION_SEQUENCE.fetch_add(1, Ordering::Relaxed),
                        reply_to,
                    };
                    let object = permit.transfer(&core, &account_owned, || {
                        core.moments_read(&account_owned, &mut state, MomentsRequest::Action(req))
                            .and_then(MomentsReply::action_object)
                            .map_err(failed("action"))
                    })?;
                    core.save_network_state(
                        &account_owned,
                        &state,
                        &expected,
                        &fence,
                        desired.as_deref(),
                    )?;
                    if let Some(obj) = &object {
                        let _ = store_updated_object(&core, &account_owned, &own, obj)?;
                    }
                    Ok(object)
                })
                .await
                .context("account worker stopped")?
            })
            .await?;

        if let Some(obj) = updated {
            let a = account.to_owned();
            return self
                .read(account, move |core| {
                    let own = core.profile_username(&a)?;
                    let stored = core
                        .profile_reader_owned(&a)?
                        .moment(obj.id)?
                        .context(codes::MOMENT_NOT_FOUND)?;
                    Ok(moments_view::moment(&stored, own.as_deref()))
                })
                .await;
        }
        self.moment(account, &tid.to_string(), true).await
    }

    async fn run_operation(
        self: &Arc<Self>,
        account: &str,
        tid: u64,
        comment_id: Option<i32>,
    ) -> Result<Moment> {
        ensure!(comment_id != Some(0), codes::INVALID_MOMENTS_REQUEST);
        self.session_request(account, "moments-operation", |fence| async move {
            let guard = self.lock_account(account).await?;
            let core = self.clone();
            let account_owned = account.to_owned();
            let runtime = tokio::runtime::Handle::current();
            tokio::task::spawn_blocking(move || -> Result<()> {
                let mut permit = AccountNetworkPermit {
                    guard: Some(guard),
                    runtime,
                };
                crate::upstream::require_native(core.upstream.kind())?;
                core.write_options(&account_owned, INTENT)?;
                let mut state = core.session_state(&account_owned, &fence)?;
                let expected = core
                    .store
                    .runtime(&account_owned, "account-state")?
                    .context(codes::AUTH_REQUIRED)?;
                let desired = core.store.runtime(&account_owned, "desired")?;
                permit.transfer(&core, &account_owned, || {
                    core.moments_read(
                        &account_owned,
                        &mut state,
                        MomentsRequest::Operation {
                            id: tid,
                            comment_id,
                        },
                    )
                    .map_err(failed("operation"))?;
                    Ok(())
                })?;
                core.save_network_state(
                    &account_owned,
                    &state,
                    &expected,
                    &fence,
                    desired.as_deref(),
                )?;
                Ok(())
            })
            .await
            .context("account worker stopped")?
        })
        .await?;
        self.moment(account, &tid.to_string(), true).await
    }

    /// Like one Moments post (`mmsnscomment` type 1).
    pub async fn like_moment(self: &Arc<Self>, account: &str, id: &str) -> Result<Moment> {
        let tid = parse_id(id)?;
        let post = self
            .resolve_post_for_action(account, id, tid)
            .await
            .map_err(coded)?;
        self.run_comment_action(account, tid, post.author, 1, String::new(), None)
            .await
            .map_err(coded)
    }

    /// Remove the account's like on a Moments post (`mmsnsobjectop` type 5).
    pub async fn unlike_moment(self: &Arc<Self>, account: &str, id: &str) -> Result<Moment> {
        let tid = parse_id(id)?;
        self.run_operation(account, tid, None).await.map_err(coded)
    }

    /// Comment on one Moments post, or reply to an existing comment (`mmsnscomment` type 2).
    pub async fn comment_moment(
        self: &Arc<Self>,
        account: &str,
        id: &str,
        input: MomentCommentInput,
    ) -> Result<Moment> {
        let tid = parse_id(id)?;
        ensure!(
            !input.content.trim().is_empty() && input.content.len() <= 2000,
            codes::INVALID_MOMENTS_REQUEST
        );
        let mut post = self
            .resolve_post_for_action(account, id, tid)
            .await
            .map_err(coded)?;
        let reply_to = match input.reply_to_comment_id {
            Some(target_id) => {
                ensure!(target_id != 0, codes::INVALID_MOMENTS_REQUEST);
                let mut found = post
                    .comments
                    .iter()
                    .find(|c| c.id.parse::<i32>().ok() == Some(target_id))
                    .cloned();
                if found.is_none() {
                    post = self.moment(account, id, true).await.map_err(coded)?;
                    found = post
                        .comments
                        .iter()
                        .find(|c| c.id.parse::<i32>().ok() == Some(target_id))
                        .cloned();
                }
                let found = found.context(codes::INVALID_MOMENTS_REQUEST)?;
                Some(MomentReplyTargetOwned {
                    username: found.user.clone(),
                    display_name: found
                        .name
                        .as_deref()
                        .map(str::trim)
                        .filter(|n| !n.is_empty())
                        .unwrap_or(&found.user)
                        .to_owned(),
                    comment_id: target_id,
                })
            }
            None => None,
        };
        self.run_comment_action(account, tid, post.author, 2, input.content, reply_to)
            .await
            .map_err(coded)
    }

    /// Delete one own comment on a Moments post (`mmsnsobjectop` type 4).
    pub async fn delete_moment_comment(
        self: &Arc<Self>,
        account: &str,
        id: &str,
        comment_id: i32,
    ) -> Result<Moment> {
        let tid = parse_id(id)?;
        ensure!(comment_id != 0, codes::INVALID_MOMENTS_REQUEST);
        self.run_operation(account, tid, Some(comment_id))
            .await
            .map_err(coded)
    }

    /// Delete one own Moments post (`mmsnsobjectop` type 1) and remove it from `sns.db`.
    pub async fn delete_moment(self: &Arc<Self>, account: &str, id: &str) -> Result<()> {
        let tid = parse_id(id)?;
        self.session_request(account, "moments-delete", |fence| async move {
            let guard = self.lock_account(account).await?;
            let core = self.clone();
            let account_owned = account.to_owned();
            let runtime = tokio::runtime::Handle::current();
            tokio::task::spawn_blocking(move || -> Result<()> {
                let mut permit = AccountNetworkPermit {
                    guard: Some(guard),
                    runtime,
                };
                crate::upstream::require_native(core.upstream.kind())?;
                core.write_options(&account_owned, INTENT)?;
                let mut state = core.session_state(&account_owned, &fence)?;
                let expected = core
                    .store
                    .runtime(&account_owned, "account-state")?
                    .context(codes::AUTH_REQUIRED)?;
                let desired = core.store.runtime(&account_owned, "desired")?;
                core.ensure_moments_database(&account_owned, &state)?;
                let own = state.own_username.clone();
                permit.transfer(&core, &account_owned, || -> Result<()> {
                    let object = core
                        .moments_read(
                            &account_owned,
                            &mut state,
                            MomentsRequest::ObjectDetail(tid),
                        )
                        .and_then(MomentsReply::object_detail)
                        .map_err(failed("post"))?
                        .context(codes::MOMENT_NOT_FOUND)?;
                    if object.username != own {
                        bail!(codes::INVALID_MOMENTS_REQUEST);
                    }
                    core.moments_read(
                        &account_owned,
                        &mut state,
                        MomentsRequest::DeleteOwnPost(Box::new(object)),
                    )
                    .map_err(failed("delete"))?;
                    Ok(())
                })?;
                core.save_network_state(
                    &account_owned,
                    &state,
                    &expected,
                    &fence,
                    desired.as_deref(),
                )?;
                let (location, keys) = core.profile_location_keys(&account_owned)?;
                let options = core.write_options(&account_owned, INTENT)?;
                wechat_profile::delete_moment(&location, &keys, tid, &options)?;
                Ok(())
            })
            .await
            .context("account worker stopped")?
        })
        .await
        .map_err(coded)
    }

    /// Read one batch of Moments sync notifications and object updates (`mmsnssync`).
    pub async fn sync_moments(
        self: &Arc<Self>,
        account: &str,
        cursor: Option<&str>,
    ) -> Result<MomentSyncPage> {
        let key_bytes = match cursor.map(str::trim).filter(|s| !s.is_empty()) {
            Some(raw) => base64::engine::general_purpose::STANDARD
                .decode(raw)
                .map_err(|_| anyhow::Error::from(codes::INVALID_MOMENTS_REQUEST))?,
            None => Vec::new(),
        };
        self.session_request(account, "moments-sync", |fence| async move {
            let guard = self.lock_account(account).await?;
            let core = self.clone();
            let account_owned = account.to_owned();
            let runtime = tokio::runtime::Handle::current();
            tokio::task::spawn_blocking(move || -> Result<MomentSyncPage> {
                let mut permit = AccountNetworkPermit {
                    guard: Some(guard),
                    runtime,
                };
                crate::upstream::require_native(core.upstream.kind())?;
                core.write_options(&account_owned, INTENT)?;
                let mut state = core.session_state(&account_owned, &fence)?;
                let expected = core
                    .store
                    .runtime(&account_owned, "account-state")?
                    .context(codes::AUTH_REQUIRED)?;
                let desired = core.store.runtime(&account_owned, "desired")?;
                core.ensure_moments_database(&account_owned, &state)?;
                let own = state.own_username.clone();
                let batch: MomentsSyncBatch = permit.transfer(&core, &account_owned, || {
                    core.moments_read(&account_owned, &mut state, MomentsRequest::Sync(key_bytes))
                        .and_then(MomentsReply::sync_batch)
                        .map_err(failed("sync"))
                })?;
                core.save_network_state(
                    &account_owned,
                    &state,
                    &expected,
                    &fence,
                    desired.as_deref(),
                )?;
                let merged = batch.merged_key()?;
                let mut events = Vec::new();
                let mut updated_post_ids = Vec::new();
                let mut unknown_command_ids = Vec::new();
                for cmd in &batch.commands {
                    match cmd.id {
                        45 => {
                            if let Some(obj) = cmd.object()? {
                                let _ = store_updated_object(&core, &account_owned, &own, &obj)?;
                                updated_post_ids.push(obj.id.to_string());
                            }
                        }
                        46 => {
                            if let Some(group) = cmd.action_group()? {
                                events.push(MomentSyncEvent {
                                    post_id: group.object_id,
                                    from_user: group.action.from_username,
                                    from_name: group.action.from_nickname,
                                    to_user: group.action.to_username,
                                    to_name: group.action.to_nickname,
                                    kind: group.action.kind,
                                    content: group.action.content,
                                    comment_id: group.action.comment_id,
                                    reply_comment_id: group.action.reply_comment_id,
                                    created_at: group.action.created_at,
                                });
                            }
                        }
                        other => unknown_command_ids.push(other),
                    }
                }
                Ok(MomentSyncPage {
                    cursor: base64::engine::general_purpose::STANDARD.encode(&merged),
                    continuation_flags: batch.continuation_flags,
                    events,
                    updated_post_ids,
                    unknown_command_ids,
                })
            })
            .await
            .context("account worker stopped")?
        })
        .await
        .map_err(coded)
    }
}
