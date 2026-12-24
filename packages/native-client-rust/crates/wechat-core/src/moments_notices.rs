//! Moments notices: the likes, comments, replies and mentions on this
//! account's posts and comments that the Moments sync stored in the
//! profile's `SnsMessage_tmp3`, read from there as the official client lists
//! them, newest first. Unread counts are read, not stored.
//!
//! The event log announces them: `moment_notice.committed` carries a notice
//! the Moments sync stored, as the list shows it, and
//! `moment_notice.removed` a notice a deleted comment took off the list. Both
//! are appended after the `sns.db` write commits, once per notice, keyed by a
//! digest of the notice's content (`notice_identity`), never by its row
//! ID, so applying a staged reply again after a restart appends only what is
//! missing.
use crate::account_network::AccountNetworkPermit;
use crate::moments::coded;
use crate::moments_types::{
    MomentNotice, MomentNoticeKind, MomentNoticePage, MomentNoticeReadSyncState,
    MomentNoticeRemoved, MomentNoticeReplyTo, MomentNoticesRead,
};
use crate::Core;
use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use wechat_error::codes;
use wechat_profile::{
    MomentNoticeRecord, MomentSyncWrite, MOMENT_ACTION_COMMENT, MOMENT_ACTION_LIKE,
    MOMENT_ACTION_MENTION,
};

/// Durable intent name for marking Moments notices read locally.
const NOTICES_READ_INTENT: &str = "moments-notices-read";

/// Whether a Moments sync write names notices: a notice row, or a deleted
/// comment's notices.
fn names_notices(write: &MomentSyncWrite) -> bool {
    matches!(
        write,
        MomentSyncWrite::Notice(_) | MomentSyncWrite::RetractComment { .. }
    )
}

const DEFAULT_LIMIT: usize = 20;
const MAX_LIMIT: usize = 100;

/// One page request of Moments notices, checked.
pub struct MomentNoticeQuery {
    before: Option<i64>,
    limit: usize,
    unread: bool,
}

impl MomentNoticeQuery {
    /// Check a page request: `before` a notice ID (the previous page's
    /// `next`), `limit` from 1 to 100 (20 when absent), and with `unread`
    /// only unread notices.
    pub fn new(before: Option<&str>, limit: Option<usize>, unread: bool) -> Result<Self> {
        let before = before
            .map(|value| {
                (value.len() <= 19 && value.bytes().all(|b| b.is_ascii_digit()))
                    .then(|| value.parse::<i64>().ok())
                    .flatten()
                    .filter(|id| *id > 0)
                    .ok_or_else(|| anyhow::anyhow!(codes::INVALID_MOMENTS_REQUEST))
            })
            .transpose()?;
        let limit = limit.unwrap_or(DEFAULT_LIMIT);
        ensure!(
            (1..=MAX_LIMIT).contains(&limit),
            codes::INVALID_MOMENTS_REQUEST
        );
        Ok(Self {
            before,
            limit,
            unread,
        })
    }
}

fn non_empty(value: &str) -> Option<String> {
    (!value.is_empty()).then(|| value.to_owned())
}

/// The API ID of a comment: its 64-bit ID when set, otherwise its 32-bit one,
/// or `None` when neither is set.
fn comment_id(id32: i32, id64: u64) -> Option<String> {
    match (id64, id32) {
        (0, 0) => None,
        (0, id) => Some(id.to_string()),
        (id, _) => Some(id.to_string()),
    }
}

/// What makes a stored notice the same notice, hashed: its post, type,
/// time, author, comment IDs and text, which a deleted comment leaves as
/// they were. Not its row ID, which starts again at 1 if `sns.db` is ever
/// created anew, so a receipt kept for a notice could otherwise silence a
/// later one.
fn notice_identity(record: &MomentNoticeRecord) -> String {
    let identity = serde_json::json!([
        record.feed_id,
        record.kind,
        record.create_time,
        record.from_username,
        record.comment_id,
        record.comment64_id,
        record.content,
    ]);
    format!("{:x}", Sha256::digest(identity.to_string().as_bytes()))
}

/// Build the API payload of a stored notice.
pub(crate) fn notice(record: &MomentNoticeRecord) -> MomentNotice {
    let kind = match record.kind {
        MOMENT_ACTION_LIKE => MomentNoticeKind::Like,
        MOMENT_ACTION_COMMENT if record.is_reply() => MomentNoticeKind::Reply,
        MOMENT_ACTION_COMMENT => MomentNoticeKind::Comment,
        MOMENT_ACTION_MENTION => MomentNoticeKind::Mention,
        _ => MomentNoticeKind::Other,
    };
    // A reply names the comment it answers by the action's reply IDs or by
    // the answered comment's own IDs; what it does not name stays null.
    let reply_to = (kind == MomentNoticeKind::Reply).then(|| {
        let (id, id2) = record.replied_comment();
        MomentNoticeReplyTo {
            id: comment_id(id, id2),
            user: non_empty(&record.reference_username),
        }
    });
    MomentNotice {
        id: record.local_id.to_string(),
        kind,
        moment_id: record.feed_id.to_string(),
        from: record.from_username.clone(),
        from_name: non_empty(&record.from_nickname),
        text: record.content.clone(),
        comment_id: (kind != MomentNoticeKind::Like)
            .then(|| comment_id(record.comment_id, record.comment64_id))
            .flatten(),
        reply_to,
        at: i64::from(record.create_time),
        unread: record.is_unread,
        related_to_me: record.is_relative_me,
    }
}

impl Core {
    /// Append an event for each notice Moments sync `writes` name, as the
    /// profile now holds it: a stored notice as `moment_notice.committed`, a
    /// notice a deleted comment marked as `moment_notice.removed`. Each is
    /// keyed by a digest of the notice's content, so naming the same notices
    /// again appends nothing twice. Called under the account lock, right
    /// after the writes commit.
    pub(crate) fn announce_moment_notices(
        &self,
        account: &str,
        writes: &[MomentSyncWrite],
    ) -> Result<()> {
        if !writes.iter().any(names_notices) {
            return Ok(());
        }
        let found = self
            .profile_reader_owned(account)?
            .moment_sync_notices(writes)?;
        for record in &found.listed {
            let notice = notice(record);
            let key = format!("moment-notice:{}", notice_identity(record));
            self.store.append_event_once(account, &key, &notice)?;
        }
        for record in &found.removed {
            let removed = MomentNoticeRemoved {
                id: record.local_id.to_string(),
                moment_id: record.feed_id.to_string(),
                comment_id: notice(record).comment_id,
            };
            let key = format!("moment-notice-removed:{}", notice_identity(record));
            self.store.append_event_once(account, &key, &removed)?;
        }
        Ok(())
    }

    /// [`Self::announce_moment_notices`] for writes that were not applied,
    /// under the account lock: what an earlier apply stored before a stop,
    /// whose event was not appended yet, is announced; nothing is written.
    pub(crate) async fn announce_stored_moment_notices(
        self: &Arc<Self>,
        account: &str,
        writes: Vec<MomentSyncWrite>,
    ) -> Result<()> {
        if !writes.iter().any(names_notices) {
            return Ok(());
        }
        let guard = self.lock_account(account).await?;
        let core = self.clone();
        let account = account.to_owned();
        tokio::task::spawn_blocking(move || {
            let _guard = guard;
            core.refuse_signed_out(&account)?;
            core.announce_moment_notices(&account, &writes)
        })
        .await
        .context("account worker stopped")?
    }

    /// One page of Moments notices from the profile, newest first.
    pub async fn moment_notices(
        self: &Arc<Self>,
        account: &str,
        query: MomentNoticeQuery,
    ) -> Result<MomentNoticePage> {
        // An unknown account keeps the store's own error.
        self.store.account(account)?;
        let a = account.to_owned();
        self.read(account, move |core| {
            let rows = core.profile_reader_owned(&a)?.moment_notices(
                query.before,
                query.limit,
                query.unread,
            )?;
            let next = (rows.len() == query.limit)
                .then(|| rows.last().map(|r| r.local_id.to_string()))
                .flatten();
            Ok(MomentNoticePage {
                items: rows.iter().map(notice).collect(),
                next,
            })
        })
        .await
        .map_err(coded)
    }

    /// Mark all stored Moments notices read in `sns/sns.db`, emit
    /// `moment_notice.read` when unread notices were updated, and when any
    /// notice with a positive `create_time` exists send cross-device
    /// `statusnotify` opcode 7 (`MomentsUnreadMsgStatus`).
    ///
    /// Matches the official Linux 4.1.13.26 client by sending the opcode-7
    /// notification whenever `MAX(create_time) > 0`, even when `updated == 0`:
    /// it reuses the deterministic `ClientMsgId` (`MomentsUnreadMsgStatus:<max>`)
    /// and lets callers retry remote sync after a prior `failed` or `rejected`
    /// delivery once local rows are already marked read.
    pub async fn mark_moment_notices_read(
        self: &Arc<Self>,
        account: &str,
    ) -> Result<MomentNoticesRead> {
        let store = self.store.clone();
        let account_check = account.to_owned();
        tokio::task::spawn_blocking(move || store.account(&account_check).map(|_| ()))
            .await
            .context("account worker stopped")??;
        let guard = self.lock_account(account).await?;
        let core = self.clone();
        let account = account.to_owned();
        let runtime = tokio::runtime::Handle::current();
        tokio::task::spawn_blocking(move || -> Result<MomentNoticesRead> {
            let mut permit = AccountNetworkPermit {
                guard: Some(guard),
                runtime,
            };
            let fence = core.session_fence(&account)?;
            let options = core.write_options(&account, NOTICES_READ_INTENT)?;
            let (location, keys) = core.profile_location_keys(&account)?;
            let applied =
                wechat_profile::apply_moment_notices_read(&location, &keys, None, &options)?;
            let up_to = (applied.max_create_time > 0).then_some(applied.max_create_time);
            if applied.updated > 0 {
                core.store.append_event(
                    &account,
                    &crate::MomentNoticeReadEvent {
                        origin: crate::MomentNoticeReadOrigin::Local,
                        up_to,
                        updated: applied.updated,
                    },
                )?;
            }
            let Some(max_create_time) = up_to else {
                return Ok(MomentNoticesRead {
                    updated: applied.updated,
                    up_to: None,
                    remote_sync: MomentNoticeReadSyncState::NotNeeded,
                    service_code: None,
                });
            };
            let notification = wechat_protocol::MomentNoticesReadNotification {
                max_create_time,
                client_message_id: format!("MomentsUnreadMsgStatus:{max_create_time}"),
            };
            let mut state = core.session_state(&account, &fence)?;
            let expected = core
                .store
                .runtime(&account, "account-state")?
                .context(codes::AUTH_REQUIRED)?;
            let desired = core.store.runtime(&account, "desired")?;
            let outcome = match core.account_upstream(&account) {
                Ok(native) => permit.transfer(&core, &account, || {
                    native.notify_moment_notices_read(&mut state, &notification)
                }),
                Err(error) => Err(error),
            };
            let (remote_sync, service_code) = match outcome {
                Ok(reply) => {
                    if reply.accepted {
                        let _ = core.save_network_state(
                            &account,
                            &state,
                            &expected,
                            &fence,
                            desired.as_deref(),
                        );
                        (MomentNoticeReadSyncState::Accepted, Some(reply.service_code))
                    } else {
                        (MomentNoticeReadSyncState::Rejected, Some(reply.service_code))
                    }
                }
                Err(error) => {
                    if let Some(rejected) = wechat_protocol::ServiceRejected::find(&error) {
                        eprintln!(
                            "[wechat-moments] notices read notification rejected with service code {}",
                            rejected.code
                        );
                        (MomentNoticeReadSyncState::Rejected, Some(rejected.code))
                    } else {
                        let code = wechat_error::ErrorCode::of(&error)
                            .map_or(codes::MOMENTS_REQUEST_FAILED.as_str(), |c| c.as_str());
                        eprintln!(
                            "[wechat-moments] notices read notification failed with {code}"
                        );
                        (MomentNoticeReadSyncState::Failed, None)
                    }
                }
            };
            Ok(MomentNoticesRead {
                updated: applied.updated,
                up_to,
                remote_sync,
                service_code,
            })
        })
        .await
        .context("account worker stopped")?
        .map_err(coded)
    }
}

#[cfg(test)]
#[path = "moments_notices_tests.rs"]
mod read_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn record(kind: u32) -> MomentNoticeRecord {
        MomentNoticeRecord {
            local_id: 7,
            create_time: 100,
            kind,
            feed_id: u64::MAX,
            is_unread: true,
            from_username: "wxid_friend".into(),
            from_nickname: "Friend".into(),
            content: "hi".into(),
            comment_id: 12,
            ..Default::default()
        }
    }

    #[test]
    fn a_notice_is_identified_by_its_content_not_its_row_id() {
        let comment = record(MOMENT_ACTION_COMMENT);
        // The same notice under another row ID, as after `sns.db` was created
        // anew, or read again after a deleted comment marked it, is the same.
        let mut moved = comment.clone();
        moved.local_id = 1;
        moved.is_unread = false;
        assert_eq!(notice_identity(&moved), notice_identity(&comment));
        // Another notice that reuses the row ID is not.
        let mut other = comment.clone();
        other.comment_id = 13;
        assert_ne!(notice_identity(&other), notice_identity(&comment));
        let like = record(MOMENT_ACTION_LIKE);
        assert_ne!(notice_identity(&like), notice_identity(&comment));
        assert_eq!(notice_identity(&comment).len(), 64);
    }

    #[test]
    fn notices_take_their_kind_from_the_stored_type_and_reference() {
        let like = notice(&record(MOMENT_ACTION_LIKE));
        assert_eq!(like.kind, MomentNoticeKind::Like);
        assert_eq!(like.comment_id, None);
        assert_eq!(like.moment_id, u64::MAX.to_string());
        let comment = notice(&record(MOMENT_ACTION_COMMENT));
        assert_eq!(comment.kind, MomentNoticeKind::Comment);
        assert_eq!(comment.comment_id.as_deref(), Some("12"));
        assert!(comment.reply_to.is_none());
        // An answered-comment action that names nothing leaves a comment.
        let mut empty = record(MOMENT_ACTION_COMMENT);
        empty.has_reference = true;
        let empty = notice(&empty);
        assert_eq!(empty.kind, MomentNoticeKind::Comment);
        assert!(empty.reply_to.is_none());
        let mut reply = record(MOMENT_ACTION_COMMENT);
        reply.has_reference = true;
        reply.reply_comment_id = 3;
        reply.reference_username = "wxid_self".into();
        let reply = notice(&reply);
        assert_eq!(reply.kind, MomentNoticeKind::Reply);
        let target = reply.reply_to.unwrap();
        assert_eq!(
            (target.id.as_deref(), target.user.as_deref()),
            (Some("3"), Some("wxid_self"))
        );
        // Without reply IDs, the answered comment's own ID names it.
        let mut by_reference = record(MOMENT_ACTION_COMMENT);
        by_reference.has_reference = true;
        by_reference.reference_comment_id = 73;
        by_reference.reference_username = "wxid_self".into();
        let target = notice(&by_reference).reply_to.unwrap();
        assert_eq!(target.id.as_deref(), Some("73"));
        // A reply naming only its author has no target ID.
        let mut user_only = record(MOMENT_ACTION_COMMENT);
        user_only.has_reference = true;
        user_only.reference_username = "wxid_self".into();
        let target = notice(&user_only).reply_to.unwrap();
        assert_eq!(
            (target.id, target.user.as_deref()),
            (None, Some("wxid_self"))
        );
        assert_eq!(
            notice(&record(MOMENT_ACTION_MENTION)).kind,
            MomentNoticeKind::Mention
        );
        assert_eq!(notice(&record(8)).kind, MomentNoticeKind::Other);
    }

    #[test]
    fn page_requests_are_checked() {
        for (before, limit) in [
            (Some("x"), None),
            (Some("0"), None),
            (None, Some(0)),
            (None, Some(101)),
        ] {
            assert!(MomentNoticeQuery::new(before, limit, false).is_err());
        }
        assert!(MomentNoticeQuery::new(Some("9"), Some(100), true).is_ok());
    }
}
