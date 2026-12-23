//! Moments feed indicator (`SnsTopItem_1`) status, local mark-read, and
//! once-only `moment_feed.updated` and `moment.published` announcements.
use crate::moments::coded;
use crate::moments_types::{
    MomentFeedIndicator, MomentFeedRead, MomentFeedReadSyncState, MomentsStatus,
    MAX_MOMENT_FEED_READ_UP_TO,
};
use crate::{
    Core, MomentFeedReadEvent, MomentFeedReadOrigin, MomentFeedUpdatedEvent, MomentPublishedEvent,
    MomentPublishedOrigin,
};
use anyhow::{Context, Result};
use std::collections::BTreeSet;
use std::sync::Arc;
use wechat_protocol::moments::SnsObject;

/// Durable intent name for marking the Moments feed indicator read locally.
const FEED_READ_INTENT: &str = "moments-feed-read";
/// `<ContentObject><contentStyle>` value for Moments album cover updates, which
/// WeChat publishes via CGI 209 and are not ordinary published Moments posts.
const CONTENT_STYLE_COVER: u32 = 7;

/// Shared once-only event key suffix (stored under `event:moment-published:{tid}`)
/// used by both local publish and Moments sync so a self-authored post emits at
/// most once.
pub(crate) fn moment_published_event_key(tid: u64) -> String {
    format!("moment-published:{tid}")
}

/// Build the `moment.published` payload for an accepted local post.
pub(crate) fn local_published_event(
    operation_id: &str,
    plan_own: &str,
    plan_create_time: u32,
    object: &SnsObject,
) -> MomentPublishedEvent {
    let author = wechat_profile::stage_moment(&crate::moments_view::object_input(object), false)
        .ok()
        .map(|row| row.user_name)
        .filter(|name| !name.is_empty())
        .or_else(|| (!object.username.is_empty()).then(|| object.username.clone()))
        .unwrap_or_else(|| plan_own.to_owned());
    let author_name = (!object.nickname.is_empty()).then(|| object.nickname.clone());
    let created_at = i64::from(if object.create_time != 0 {
        object.create_time
    } else {
        plan_create_time
    });
    MomentPublishedEvent {
        moment_id: object.id.to_string(),
        author,
        author_name,
        created_at,
        origin: MomentPublishedOrigin::Local,
        operation_id: Some(operation_id.to_owned()),
    }
}

/// Self-authored Moments posts observed in a sync reply's `CmdId 45` objects,
/// excluding album cover updates (`contentStyle == 7`), deleted/unchanged
/// objects, and posts deleted in the same reply, ordered by
/// `(create_time, original_index)`.
pub(crate) fn self_published_posts(
    objects: &[SnsObject],
    own: &str,
    deleted_in_reply: &BTreeSet<u64>,
) -> Vec<(u64, MomentPublishedEvent)> {
    let mut matched: Vec<(u32, usize, u64, MomentPublishedEvent)> = Vec::new();
    for (index, object) in objects.iter().enumerate() {
        if object.id == 0
            || object.delete_flag != 0
            || object.no_change != 0
            || deleted_in_reply.contains(&object.id)
        {
            continue;
        }
        let parsed = (!object.object_desc.is_empty())
            .then(|| {
                wechat_profile::MomentPost::parse(&String::from_utf8_lossy(&object.object_desc))
                    .ok()
            })
            .flatten();
        if parsed
            .as_ref()
            .is_some_and(|post| post.content_type == CONTENT_STYLE_COVER)
        {
            continue;
        }
        let author = parsed
            .as_ref()
            .map(|post| post.username.as_str())
            .filter(|name| !name.is_empty())
            .unwrap_or(&object.username);
        if author != own {
            continue;
        }
        let author_name = (!object.nickname.is_empty()).then(|| object.nickname.clone());
        let event = MomentPublishedEvent {
            moment_id: object.id.to_string(),
            author: author.to_owned(),
            author_name,
            created_at: i64::from(object.create_time),
            origin: MomentPublishedOrigin::Remote,
            operation_id: None,
        };
        matched.push((object.create_time, index, object.id, event));
    }
    matched.sort_by_key(|(create_time, index, _, _)| (*create_time, *index));
    matched
        .into_iter()
        .map(|(_, _, tid, event)| (tid, event))
        .collect()
}

impl Core {
    /// Read local Moments feed indicator (`SnsTopItem_1`) and unread
    /// interaction notice count (`SnsMessage_tmp3`) from `sns/sns.db` without
    /// querying WeChat.
    pub async fn moments_status(self: &Arc<Self>, account: &str) -> Result<MomentsStatus> {
        self.store.account(account)?;
        let a = account.to_owned();
        self.read(account, move |core| {
            let reader = core.profile_reader_owned(&a)?;
            let feed = reader
                .moment_feed_indicator()?
                .map(|row| MomentFeedIndicator {
                    has_unread: !row.is_read,
                    latest_moment_id: row.tid.to_string(),
                    author: row.username,
                    created_at: i64::from(row.create_time),
                    last_read_at: (row.last_read_time > 0).then(|| i64::from(row.last_read_time)),
                });
            let unread_notice_count = reader.unread_moment_notice_count()?;
            Ok(MomentsStatus {
                feed,
                unread_notice_count,
            })
        })
        .await
        .map_err(coded)
    }

    /// Mark the stored Moments feed indicator (`SnsTopItem_1`) read locally in
    /// `sns/sns.db` and emit `moment_feed.read` (`origin: local`) when it
    /// transitioned from unread to read.
    ///
    /// Outbound cross-device `MomentsTimelineStatus` is not sent by this build;
    /// `remote_sync` reports `not_needed` when no indicator exists and
    /// `not_supported` when an indicator row is present.
    pub async fn mark_moments_read(
        self: &Arc<Self>,
        account: &str,
        up_to: Option<u32>,
    ) -> Result<MomentFeedRead> {
        if let Some(cutoff) = up_to {
            if cutoff == 0 || cutoff > MAX_MOMENT_FEED_READ_UP_TO {
                anyhow::bail!(wechat_error::codes::INVALID_MOMENTS_REQUEST);
            }
        }
        let store = self.store.clone();
        let account_check = account.to_owned();
        tokio::task::spawn_blocking(move || store.account(&account_check).map(|_| ()))
            .await
            .context("account worker stopped")??;
        let guard = self.lock_account(account).await?;
        let core = self.clone();
        let account = account.to_owned();
        tokio::task::spawn_blocking(move || -> Result<MomentFeedRead> {
            let _guard = guard;
            let _fence = core.session_fence(&account)?;
            let options = core.write_options(&account, FEED_READ_INTENT)?;
            let (location, keys) = core.profile_location_keys(&account)?;
            // Clamp an explicit local cutoff to the stored post's server
            // create_time so a fast client clock cannot advance last_read_time
            // into the future and hide subsequent friend posts.
            let effective_up_to = match up_to {
                Some(cutoff) => match core
                    .profile_reader_owned(&account)?
                    .moment_feed_indicator()?
                {
                    Some(indicator) if indicator.create_time > 0 => {
                        Some(cutoff.min(indicator.create_time))
                    }
                    _ => Some(cutoff),
                },
                None => None,
            };
            let applied = wechat_profile::apply_moment_feed_read(
                &location,
                &keys,
                effective_up_to,
                &options,
            )?;
            let stored_up_to = (applied.last_read_time > 0).then_some(applied.last_read_time);
            if applied.cleared {
                core.store.append_event(
                    &account,
                    &MomentFeedReadEvent {
                        origin: MomentFeedReadOrigin::Local,
                        up_to: stored_up_to,
                        cleared: true,
                    },
                )?;
            }
            let remote_sync = if stored_up_to.is_some() {
                MomentFeedReadSyncState::NotSupported
            } else {
                MomentFeedReadSyncState::NotNeeded
            };
            Ok(MomentFeedRead {
                cleared: applied.cleared,
                up_to: stored_up_to,
                remote_sync,
            })
        })
        .await
        .context("account worker stopped")?
        .map_err(coded)
    }

    /// Announce `moment_feed.updated` once per newly observed unread friend
    /// post ID (`tid`) right after `apply_moments_sync` commits `SnsTopItem_1`.
    /// Called under the account lock.
    pub(crate) fn announce_moment_feed_update(
        &self,
        account: &str,
        tid: u64,
        author_name: Option<String>,
    ) -> Result<()> {
        let Some(indicator) = self
            .profile_reader_owned(account)?
            .moment_feed_indicator()?
        else {
            return Ok(());
        };
        if indicator.tid != tid || indicator.is_read {
            return Ok(());
        }
        let key = format!("moment-feed:{tid}");
        let event = MomentFeedUpdatedEvent {
            latest_moment_id: tid.to_string(),
            author: indicator.username,
            author_name,
            created_at: i64::from(indicator.create_time),
        };
        self.store.append_event_once(account, &key, &event)?;
        Ok(())
    }

    /// Announce `moment.published` (`origin: remote`) once per self-authored
    /// post observed in Moments sync (`CmdId 45`), skipping any post that
    /// already has a local deletion receipt. Called under the account lock.
    pub(crate) fn announce_remote_moment_published(
        &self,
        account: &str,
        posts: Vec<(u64, MomentPublishedEvent)>,
    ) -> Result<()> {
        for (tid, event) in posts {
            if self.has_deletion_receipt(account, tid)? {
                continue;
            }
            let key = moment_published_event_key(tid);
            self.store.append_event_once(account, &key, &event)?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "moments_feed_status_tests.rs"]
mod tests;
