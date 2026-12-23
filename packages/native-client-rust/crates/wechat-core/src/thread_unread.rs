//! Marking a chat unread by hand. The mark lives in the official profile's
//! session row (`wechat_profile::apply_thread_unread_mark`); nothing here
//! keeps a second copy. The profile changes first and the other devices are
//! told afterwards, once, because the server doesn't echo a mark back to the
//! session that sent it.
use crate::peer_classification::{peer_classification, PeerCategory, PeerNamespace};
use crate::runtime::SessionFence;
use crate::{blocking, Core, ThreadUpdatedEvent};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use ts_rs::TS;
use wechat_error::codes;
use wechat_profile::ProfileReader;
use wechat_protocol::{SessionMark, SessionMarkNotification};

/// What local unread-mark writes are for, as `WriteOptions` asks.
const UNREAD_MARK_INTENT: &str = "thread-unread-mark";

/// Runtime notes of the first attempt to apply another device's mark, by the
/// command's receipt. Each is removed when its command is finished.
const UNREAD_ATTEMPT: &str = "thread-unread-attempt:";

/// What a repeat needs to know about the first attempt.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UnreadAttempt {
    thread: String,
    /// The chat's read version then; a read made here moves it on.
    read_version: String,
    /// Another device has read the chat since.
    superseded: bool,
}

/// The time in the last mark notification's ID.
static LAST_MARK_TIME: AtomicI64 = AtomicI64::new(0);

/// The current time in seconds, moved on by one when it was already used: the
/// ID of a mark notification is the chat and this time, and marking a chat and
/// reading it within one second are two notifications.
fn next_mark_time() -> i64 {
    let now = wechat_store::unix_seconds();
    let last = LAST_MARK_TIME
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |last| {
            Some(now.max(last + 1))
        })
        .unwrap_or_default();
    now.max(last + 1)
}

/// What happened to the notification that tells the account's other devices about an unread mark.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ThreadUnreadSyncState {
    /// WeChat accepted the notification.
    Accepted,
    /// WeChat rejected the notification with a nonzero service code (see `serviceCode`).
    Rejected,
    /// The notification could not be sent, its reply was lost, or the session had lapsed. The chat is still marked unread
    /// here; repeating the request notifies the other devices again.
    Failed,
}

/// Result of marking a chat unread.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadUnreadMark {
    /// ID of the chat.
    pub thread_id: String,
    /// True: the chat is marked unread in the profile.
    pub marked_unread: bool,
    /// The chat's new read-state version, to send when marking it read.
    pub read_state_version: String,
    /// Outcome of telling the account's other devices.
    pub remote_sync: ThreadUnreadSyncState,
    /// WeChat's service code for the notification, or null when there was no reply.
    pub service_code: Option<i32>,
}

/// Whether the official client offers "Mark as Unread" for this chat and this
/// daemon can send it: not the folded-chat and service holders, official and
/// business accounts, customer-service chats and `@app` peers. `@weclaw` chats
/// use a transport this daemon doesn't have.
fn supports_unread_mark(reader: &ProfileReader, thread: &str) -> Result<bool> {
    if matches!(
        thread,
        "brandsessionholder"
            | "brandservicesessionholder"
            | crate::thread_summaries::FOLD_HOLDER
            | "@opencustomerservicemsg"
            | "wa_app_kefu_message"
            | "notifymessage"
            | "notification_messages"
    ) || thread.ends_with("@app")
        || crate::runtime::contact_classification::classified_account(thread)
    {
        return Ok(false);
    }
    // Contact details can be unavailable while the chat list is readable.
    let metadata = reader
        .peer_metadata(&[thread.to_owned()])
        .unwrap_or_default();
    let peer = peer_classification(thread, metadata.get(thread));
    Ok(!matches!(
        peer.category,
        PeerCategory::Business | PeerCategory::OpenimCustomerService
    ) && !matches!(
        peer.namespace,
        PeerNamespace::OpenimCustomerService | PeerNamespace::Weclaw
    ))
}

impl Core {
    /// Mark a chat unread in the profile, then tell the account's other
    /// devices once. It takes no idempotency key: repeating it leaves the same
    /// state and sends the notification again.
    ///
    /// The account stays locked until the reply, as for marking a chat read,
    /// so the other devices receive marks and reads in the order they were made.
    pub async fn mark_thread_unread(
        self: &Arc<Self>,
        account: &str,
        thread: &str,
    ) -> Result<ThreadUnreadMark> {
        if thread.is_empty() || thread.len() > 512 {
            bail!(codes::INVALID_REQUEST);
        }
        let guard = self.lock_account(account).await?;
        let (core, account, thread) = (self.clone(), account.to_owned(), thread.to_owned());
        blocking(move || {
            let _guard = guard;
            let fence = core.session_fence(&account)?;
            let reader = core.profile_reader_owned(&account)?;
            ensure!(reader.thread_exists(&thread)?, codes::NOT_FOUND);
            let state = core.account_state(&account)?;
            ensure!(
                thread != state.own_username && supports_unread_mark(&reader, &thread)?,
                codes::ORDINARY_THREAD_REQUIRED
            );
            drop(reader);
            core.settle_pending_read(&account, &thread)?;
            core.forget_newest_read(&account, &thread)?;
            let options = core.write_options(&account, UNREAD_MARK_INTENT)?;
            let (location, keys) = core.profile_location_keys(&account)?;
            let present = wechat_profile::apply_thread_unread_mark(
                &location, &keys, &thread, true, &options,
            )?;
            ensure!(present, codes::NOT_FOUND);
            // Announced even when the chat was already marked: an earlier
            // request can have stopped between the write and its event.
            core.store.append_event(
                &account,
                &ThreadUpdatedEvent {
                    origin: Some("native_mutation".into()),
                    marked_unread: Some(true),
                    ..ThreadUpdatedEvent::of(&thread)
                },
            )?;
            let (remote_sync, service_code) =
                core.send_session_mark(&account, &thread, SessionMark::Unread, &fence);
            let reader = core.profile_reader_owned(&account)?;
            Ok(ThreadUnreadMark {
                read_state_version: core.read_state_version(
                    &account,
                    &thread,
                    reader.generation(),
                )?,
                thread_id: thread,
                marked_unread: true,
                remote_sync,
                service_code,
            })
        })
        .await
    }

    /// Finish marking a chat read when it carries an unread mark but has no
    /// saved message to read through. As in the official client, the
    /// notification names no message. `last_time` is the chat's last activity;
    /// the caller holds the account lock.
    ///
    /// The other devices are told first. Without a message there is no receipt
    /// to resume from, so the mark stays until WeChat has answered: after an
    /// interruption or a lost reply the request can be repeated, and repeating
    /// the notification changes nothing on the other devices. A rejection is an
    /// answer, and the chat is then read here only.
    pub(crate) fn read_marked_empty_thread(
        &self,
        account: &str,
        thread: &str,
        expected: &str,
        last_time: i64,
    ) -> Result<Value> {
        let reader = self.profile_reader_owned(account)?;
        if self.read_state_version(account, thread, reader.generation())? != expected {
            bail!(codes::READ_STATE_CONFLICT);
        }
        drop(reader);
        let fence = self.session_fence(account)?;
        let (sync, service_code) =
            self.send_session_mark(account, thread, SessionMark::Read, &fence);
        let failed = sync == ThreadUnreadSyncState::Failed;
        let mut result = if failed {
            json!({
                "threadId": thread,
                "version": expected,
                "projection": null,
                "readScope": "thread",
            })
        } else {
            // A chat without any activity has no time; 1 is the earliest cutoff.
            self.project_thread_read(account, thread, last_time.max(1), expected)?
        };
        let state = match sync {
            ThreadUnreadSyncState::Accepted => "accepted",
            ThreadUnreadSyncState::Rejected => "rejected",
            ThreadUnreadSyncState::Failed => "needs_review",
        };
        result["phoneReceiptSent"] = json!(sync == ThreadUnreadSyncState::Accepted);
        result["phoneNotification"] = json!({
            "state": state,
            "serviceCode": service_code,
            "retryable": failed,
        });
        Ok(result)
    }

    /// Apply an unread mark another device made. A chat without a session row
    /// is left alone, as the official client does. The command receipt and the
    /// event are saved together.
    ///
    /// The profile can't commit with them, so an interrupted notice is applied
    /// again, but only while the chat has not been read since the first
    /// attempt, here or on another device: that read is newer than the mark.
    pub(crate) fn apply_remote_thread_unread(
        &self,
        account: &str,
        thread: &str,
        receipt: &str,
        origin: &str,
    ) -> Result<()> {
        self.settle_pending_read(account, thread)?;
        let key = format!("{UNREAD_ATTEMPT}{receipt}");
        let version = self.store.read_version(account, thread)?;
        match self.store.runtime(account, &key)? {
            Some(saved) => {
                let first: UnreadAttempt = serde_json::from_slice(&saved)?;
                if first.superseded || first.read_version != version {
                    self.store.put_runtime(account, receipt, b"1")?;
                    return self.store.clear_runtime(account, &key);
                }
            }
            None => {
                let attempt = UnreadAttempt {
                    thread: thread.to_owned(),
                    read_version: version,
                    superseded: false,
                };
                self.store
                    .put_runtime(account, &key, &serde_json::to_vec(&attempt)?)?;
            }
        }
        let options = self.write_options(account, receipt)?;
        let (location, keys) = self.profile_location_keys(account)?;
        let present =
            wechat_profile::apply_thread_unread_mark(&location, &keys, thread, true, &options)?;
        if present {
            self.store.append_event_once_and_put(
                account,
                &format!("remote-thread-unread:{receipt}"),
                &ThreadUpdatedEvent {
                    origin: Some(origin.to_owned()),
                    source: Some("remote_sync".into()),
                    marked_unread: Some(true),
                    ..ThreadUpdatedEvent::of(thread)
                },
                receipt,
                b"1",
            )?;
        } else {
            self.store.put_runtime(account, receipt, b"1")?;
        }
        self.store.clear_runtime(account, &key)
    }

    /// Another device has read the chat. A mark it made earlier that is still
    /// waiting to be repeated must not come back over that read, because a
    /// failed command doesn't hold up the commands after it.
    pub(crate) fn supersede_remote_marks(&self, account: &str, thread: &str) -> Result<()> {
        let attempts = self.store.runtime_prefix(account, UNREAD_ATTEMPT, 100)?;
        for (key, saved) in attempts {
            let mut attempt: UnreadAttempt = serde_json::from_slice(&saved)?;
            if attempt.thread == thread && !attempt.superseded {
                attempt.superseded = true;
                self.store
                    .put_runtime(account, &key, &serde_json::to_vec(&attempt)?)?;
            }
        }
        Ok(())
    }

    /// Send one mark. The local change is already saved, so a failure is
    /// reported in the result instead of failing the request.
    fn send_session_mark(
        &self,
        account: &str,
        thread: &str,
        mark: SessionMark,
        fence: &SessionFence,
    ) -> (ThreadUnreadSyncState, Option<i32>) {
        let outcome = self.try_session_mark(account, thread, mark, fence);
        match outcome {
            Ok(reply) if reply.accepted => {
                (ThreadUnreadSyncState::Accepted, Some(reply.service_code))
            }
            Ok(reply) => (ThreadUnreadSyncState::Rejected, Some(reply.service_code)),
            Err(error) => match wechat_protocol::ServiceRejected::find(&error) {
                // The session lapsed, which says nothing about the mark: the
                // same request can succeed once the session is renewed.
                Some(rejected) if rejected.is_session_rejected() => {
                    (ThreadUnreadSyncState::Failed, Some(rejected.code))
                }
                Some(rejected) => (ThreadUnreadSyncState::Rejected, Some(rejected.code)),
                None => (ThreadUnreadSyncState::Failed, None),
            },
        }
    }

    fn try_session_mark(
        &self,
        account: &str,
        thread: &str,
        mark: SessionMark,
        fence: &SessionFence,
    ) -> Result<wechat_protocol::SessionReadReply> {
        let mut state = self.session_state(account, fence)?;
        let expected = self
            .store
            .runtime(account, "account-state")?
            .context(codes::AUTH_REQUIRED)?;
        let desired = self.store.runtime(account, "desired")?;
        // The official client's form: the peer followed by the current time.
        let client_message_id = format!("{thread}{}", next_mark_time());
        let reply = self.account_upstream(account)?.notify_session_mark(
            &mut state,
            &SessionMarkNotification {
                peer_username: thread.to_owned(),
                mark,
                client_message_id,
            },
        )?;
        if reply.accepted {
            // The mark was delivered even if a sign-out now forbids saving the
            // refreshed session.
            let _ = self.save_network_state(account, &state, &expected, fence, desired.as_deref());
        }
        Ok(reply)
    }
}

#[cfg(test)]
#[path = "thread_unread_tests.rs"]
mod tests;
