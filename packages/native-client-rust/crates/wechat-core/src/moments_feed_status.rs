//! Moments feed indicator (`SnsTopItem_1`) status, local mark-read, and
//! once-only `moment_feed.updated` announcements.
use crate::moments::coded;
use crate::moments_types::{
    MomentFeedIndicator, MomentFeedRead, MomentFeedReadSyncState, MomentsStatus,
    MAX_MOMENT_FEED_READ_UP_TO,
};
use crate::{Core, MomentFeedReadEvent, MomentFeedReadOrigin, MomentFeedUpdatedEvent};
use anyhow::{Context, Result};
use std::sync::Arc;

/// Durable intent name for marking the Moments feed indicator read locally.
const FEED_READ_INTENT: &str = "moments-feed-read";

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
}

#[cfg(test)]
#[path = "moments_feed_status_tests.rs"]
mod tests;
