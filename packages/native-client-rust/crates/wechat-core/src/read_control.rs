//! Strictly recognized cross-device read controls; other controls stay opaque.
use super::*;

pub(super) use wechat_protocol::read_control::{
    parse_remote_moment_feed_read, parse_remote_moment_notices_read,
    parse_remote_thread_entry_read, parse_remote_thread_exit_read, parse_remote_thread_read,
    parse_remote_thread_unread, RemoteMomentFeedRead, RemoteMomentNoticesRead, RemoteThreadRead,
};

#[derive(Clone, Copy)]
pub(super) enum PartialThreadRead {
    Entry,
    Exit,
}

impl PartialThreadRead {
    fn marker_prefix(self) -> &'static str {
        match self {
            Self::Entry => "partial-thread-entry-read",
            // Preserve existing exit receipts across upgrades.
            Self::Exit => "partial-thread-exit-read",
        }
    }

    fn origin(self) -> &'static str {
        match self {
            Self::Entry => "remote_entry_read",
            Self::Exit => "remote_exit_read",
        }
    }
}

impl Core {
    /// Whether an entry control (opcode 2) is complete once its unread clear
    /// was evaluated, and why: `excluded_session_entry` for a built-in peer
    /// the official entry worker ignores, `ordinary_session_entry` for a group
    /// or unclassified peer whose clear was applied or found no session.
    pub(super) fn entry_read_completes(
        &self,
        account: &str,
        read: &RemoteThreadRead,
        receipt: &str,
    ) -> Result<Option<&'static str>> {
        let marker = format!("{}:{receipt}", PartialThreadRead::Entry.marker_prefix());
        let Some(value) = self.store.runtime(account, &marker)? else {
            return Ok(None);
        };
        let outcome: Value = serde_json::from_slice(&value)?;
        let outcome = outcome["outcome"].as_str().unwrap_or_default();
        Ok(match super::sync_projection::peer_kind(&read.thread) {
            "excluded"
                if super::sync_projection::ENTRY_EXCLUDED_PEERS.contains(&read.thread.as_str())
                    && outcome == "excluded_peer" =>
            {
                Some("excluded_session_entry")
            }
            "group" | "ordinary" if matches!(outcome, "applied" | "missing_session") => {
                Some("ordinary_session_entry")
            }
            _ => None,
        })
    }
    /// Apply the supported read component once, even while the complete entry/exit
    /// control remains blocked. Evaluated no-ops are durable too: a later local
    /// session change must not make an older blocked control apply anew.
    pub(super) fn apply_partial_thread_read(
        &self,
        account: &str,
        read: &RemoteThreadRead,
        receipt: &str,
        kind: PartialThreadRead,
    ) -> Result<()> {
        let partial = format!("{}:{receipt}", kind.marker_prefix());
        if self.store.runtime(account, &partial)?.is_some() {
            return Ok(());
        }
        let options = self.write_options(account, &partial)?;
        let (location, keys) = self.profile_location_keys(account)?;
        self.supersede_remote_marks(account, &read.thread)?;
        // The official profile and sidecar cannot commit atomically. Admit one
        // attempt before touching the profile; an interrupted or failed attempt
        // remains uncertain instead of clearing newer local state on recovery.
        self.store.put_runtime(
            account,
            &partial,
            &serde_json::to_vec(&json!({"outcome":"needs_review","completeControl":false}))?,
        )?;
        // Reuse the conservative exit-read writer for both partial effects:
        // existing visible ordinary sessions only; never create or unhide one.
        let result = wechat_profile::mark_read_thread_exit(
            &location,
            &keys,
            &read.thread,
            read.through_time,
            &options,
        )?;
        if result.outcome == wechat_profile::ThreadExitReadOutcome::Applied {
            self.store.append_event_once(
                account,
                &partial,
                &wechat_store::ThreadReadStateEvent {
                    complete_control: Some(false),
                    message_ids: None,
                    origin: Some(kind.origin().to_owned()),
                    projection: Some(result.projection.as_ref().map(crate::read_effect)),
                    read_scope: Some("thread".into()),
                    through_time: Some(read.through_time),
                    thread_id: read.thread.clone(),
                    version: None,
                },
            )?;
        }
        self.store
            .put_runtime(account, &partial, &serde_json::to_vec(&result)?)?;
        Ok(())
    }

    /// Apply a cross-device `MomentsUnreadMsgStatus` control (AddMsg type 51,
    /// opcode 7) to `sns/sns.db`, emit `moment_notice.read` once per receipt,
    /// and record the command receipt in the same sidecar transaction.
    ///
    /// Returns `Ok(false)` when the optional `sns/sns.db` refuses the write
    /// (unsupported table layout/trigger, resource limit, or key/open failure)
    /// so the caller skips the control cleanly instead of holding the NewSync
    /// message cursor.
    pub(super) fn apply_remote_moment_notices_read(
        &self,
        account: &str,
        read: &RemoteMomentNoticesRead,
        receipt: &str,
    ) -> Result<bool> {
        let options = self.write_options(account, receipt)?;
        let (location, keys) = self.profile_location_keys(account)?;
        let applied =
            match wechat_profile::apply_moment_notices_read(&location, &keys, read.up_to, &options)
            {
                Ok(applied) => applied,
                Err(error) if sns_read_control_refused(&error) => return Ok(false),
                Err(error) => return Err(error.into()),
            };
        self.store.append_event_once_and_put(
            account,
            &format!("remote-moment-notices-read:{receipt}"),
            &crate::MomentNoticeReadEvent {
                origin: crate::MomentNoticeReadOrigin::Remote,
                up_to: read.up_to,
                updated: applied.updated,
            },
            receipt,
            b"1",
        )?;
        Ok(true)
    }

    /// Apply a cross-device `MomentsTimelineStatus` control (AddMsg type 51,
    /// opcode 9) to `sns/sns.db` (`SnsTopItem_1`), emit `moment_feed.read`
    /// once per receipt, and record the command receipt in the same sidecar
    /// transaction.
    ///
    /// Returns `Ok(false)` when optional `sns/sns.db` refuses the write so the
    /// caller skips the control cleanly instead of holding the NewSync cursor.
    pub(super) fn apply_remote_moment_feed_read(
        &self,
        account: &str,
        read: &RemoteMomentFeedRead,
        receipt: &str,
    ) -> Result<bool> {
        let options = self.write_options(account, receipt)?;
        let (location, keys) = self.profile_location_keys(account)?;
        let applied = match wechat_profile::apply_moment_feed_read(
            &location,
            &keys,
            Some(read.up_to),
            &options,
        ) {
            Ok(applied) => applied,
            Err(error) if sns_read_control_refused(&error) => return Ok(false),
            Err(error) => return Err(error.into()),
        };
        self.store.append_event_once_and_put(
            account,
            &format!("remote-moment-feed-read:{receipt}"),
            &crate::MomentFeedReadEvent {
                origin: crate::MomentFeedReadOrigin::Remote,
                up_to: Some(read.up_to),
                cleared: applied.cleared,
            },
            receipt,
            b"1",
        )?;
        Ok(true)
    }
}

/// Whether a profile failure on optional `sns/sns.db` should cause an incoming
/// Moments notice read control to be skipped instead of holding the account's
/// NewSync batch and message cursor.
fn sns_read_control_refused(error: &wechat_profile::ProfileError) -> bool {
    matches!(
        error,
        wechat_profile::ProfileError::UnsupportedSchema(_)
            | wechat_profile::ProfileError::ResourceLimit
            | wechat_profile::ProfileError::KeyUnavailable(_)
            | wechat_profile::ProfileError::KeyMismatch(_)
            | wechat_profile::ProfileError::DatabaseOpen(_)
    )
}
