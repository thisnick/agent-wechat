//! The upload-notice rule on receive, as the official Linux client 4.1.13.26
//! applies it (`FilterOrReplaceFileBoxMessage`). See `upload_notices.rs` for
//! the message forms and what is remembered.
//!
//! - A notice is dropped when a file in the same sync batch names it, or when
//!   its file was already saved in this process. Otherwise it is saved as usual.
//! - A file that names a notice saved in the same chat overwrites the notice's
//!   row in place: same message ID, time, position and unread state. The daemon
//!   announces it with `message.updated` and `change: "file_upload_completed"`.
//! - A file whose notice isn't saved is saved as usual, and the notice is
//!   remembered so that it is dropped if it comes later.
//! - A file that names a row that isn't a notice is dropped, as officially,
//!   through the skip path that keeps its raw bytes.
//! - When the file is already saved, or was recalled before it arrived, the
//!   notice's row is deleted, announced with `message.updated` and
//!   `change: "file_upload_removed"`, and the file takes the ordinary path,
//!   which keeps one row for it: the saved file, or the recall notice.
//! - A notice that a file replaced or removed, or whose file came first, is
//!   remembered, so the same notice delivered again in this process is
//!   dropped; its row no longer holds its server ID to catch the duplicate.
//!
//! One guard goes beyond the official client: only a file from the notice's
//! own sender replaces, removes or drops it. Otherwise both are kept.
use super::*;
use crate::app_subtypes::MESSAGE_TYPE;
use crate::upload_notices::{named_notice, upload_role, UploadRole};
use wechat_profile::FileUploadCompletion;

/// What the upload-notice rule did with an incoming message.
pub(super) enum UploadStep {
    /// Nothing more: save the message as usual.
    Continue,
    /// The command is finished and its receipt is written.
    Finished,
}

/// Why the rule finished a command without saving its message.
const NOTICE_SUPERSEDED: &str = "file_upload_notice_superseded";
const TARGET_NOT_NOTICE: &str = "file_upload_target_not_notice";

/// A runtime marker written before a replacement, so a replay of the same
/// receipt finishes it after the notice's row already holds the file.
fn replacement_marker(receipt: &str) -> String {
    format!("{receipt}:upload-completed")
}

impl Core {
    /// The upload-notice memory. It holds plain sets, so a panic elsewhere
    /// leaves nothing half-written that a poisoned lock would protect.
    fn upload_memory(
        &self,
    ) -> std::sync::MutexGuard<'_, crate::upload_notices::UploadNoticeMemory> {
        self.upload_notices
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Note which notices the files in a sync batch name, before it is applied.
    pub(crate) fn begin_upload_batch(&self, account: &str, commands: &[SyncCommand], own: &str) {
        let needle = b"overwrite_newmsgid";
        let named = commands
            .iter()
            .filter(|command| {
                command.id == 5
                    && command
                        .payload
                        .windows(needle.len())
                        .any(|part| part == needle)
            })
            .filter_map(|command| {
                let message =
                    wechat_protocol::wire::decode_add_message(&command.payload, own).ok()?;
                (i64::from(message.message_type) == MESSAGE_TYPE).then_some(())?;
                let (sender, body) = envelope(&message).ok()?;
                Some((message.peer.clone(), named_notice(body)?, sender))
            })
            .collect();
        self.upload_memory().begin_batch(account, named);
    }

    /// Forget the account's batch once it is applied.
    pub(crate) fn end_upload_batch(&self, account: &str) {
        self.upload_memory().end_batch(account);
    }

    /// Apply the upload-notice rule to an incoming message before it is saved.
    pub(super) fn reconcile_upload(
        &self,
        step: SyncStep<'_>,
        target: ProfileTarget<'_>,
        incoming: MessageStep<'_>,
        recalled: bool,
        download_media: bool,
        superseded: Option<&crate::runtime::unsafe_projections::UnsafeProjectionRecord>,
    ) -> Result<UploadStep> {
        let MessageStep {
            message,
            sender,
            body,
            sid,
            ..
        } = incoming;
        if i64::from(message.message_type) != MESSAGE_TYPE {
            return Ok(UploadStep::Continue);
        }
        let Ok(server) = sid.parse::<u64>() else {
            return Ok(UploadStep::Continue);
        };
        match upload_role(body) {
            Some(UploadRole::Notice) => {
                self.reconcile_notice(step, message, sender, server, superseded)
            }
            Some(UploadRole::File { subtype, notice }) if notice != server => {
                let file = UploadFile {
                    subtype,
                    notice,
                    recalled,
                    download_media,
                };
                self.reconcile_file(step, target, incoming, file, superseded)
            }
            _ => Ok(UploadStep::Continue),
        }
    }

    /// Drop a notice whose file from the same sender is in this batch, or
    /// was already saved, or already replaced or removed it.
    fn reconcile_notice(
        &self,
        step: SyncStep<'_>,
        message: &AddMessage,
        sender: &str,
        server: u64,
        superseded: Option<&crate::runtime::unsafe_projections::UnsafeProjectionRecord>,
    ) -> Result<UploadStep> {
        let notice_superseded = {
            let memory = self.upload_memory();
            memory.named_in_batch(step.account, &message.peer, server, sender)
                || memory.is_handled(step.account, &message.peer, server, sender)
        };
        if !notice_superseded {
            return Ok(UploadStep::Continue);
        }
        if let Some(record) = superseded {
            self.finish_supersede_unsafe_projection(
                step.account,
                step.receipt,
                step.origin,
                record,
                None,
                message.outgoing,
            )?;
        }
        self.skip_upload_command(step, message, NOTICE_SUPERSEDED)?;
        Ok(UploadStep::Finished)
    }

    /// Finish a command the rule drops, keeping its raw bytes.
    fn skip_upload_command(
        &self,
        step: SyncStep<'_>,
        message: &AddMessage,
        reason: &'static str,
    ) -> Result<()> {
        let blocked = ProjectionBlocked {
            command_id: step.command.id,
            message_type: Some(message.message_type),
            classification: "message",
            operation_ids: vec![],
            system_kind: None,
            peer_kind: None,
            reason,
        };
        let SyncStep {
            account,
            command,
            receipt,
            origin,
        } = step;
        self.skip_unsupported_command(account, command, receipt, origin, &blocked)
    }

    /// Replace, keep or drop a file that names a notice.
    fn reconcile_file(
        &self,
        step: SyncStep<'_>,
        target: ProfileTarget<'_>,
        incoming: MessageStep<'_>,
        file: UploadFile,
        superseded: Option<&crate::runtime::unsafe_projections::UnsafeProjectionRecord>,
    ) -> Result<UploadStep> {
        let ProfileTarget {
            location,
            keys,
            options,
        } = target;
        let MessageStep {
            message,
            sender,
            sid,
            state,
            ..
        } = incoming;
        let peer = &message.peer;
        let notice_id = file.notice.to_string();
        if let Some(projected_sender) =
            self.active_unsafe_projection_sender(step.account, peer, &notice_id)?
        {
            if projected_sender != sender {
                // Only the notice's own sender can replace or clear a projected
                // row at `notice_id`; keep the other sender's projection intact
                // and let this real uploaded file continue to save normally.
                // Still remember the handled notice for this sender (when the
                // file row is not yet saved) so a late real notice from this
                // sender in a later batch is dropped instead of saved beside
                // the finished file.
                let file_row =
                    wechat_profile::find_projected_message(location, keys, peer, sid, options)?;
                if file_row.is_none() {
                    self.remember_handled_notice(step.account, peer, file.notice, sender);
                }
                return Ok(UploadStep::Continue);
            }
            if let Some(notice_superseded) = self.prepare_supersede_unsafe_projection(
                step.account,
                step.receipt,
                (location, keys, options),
                peer,
                &notice_id,
                Some(&state.own_username),
            )? {
                // Same-sender unsafe local projection occupied the upload
                // notice's server ID; clear it and emit `message.updated` for
                // the removed row before `TARGET_NOT_NOTICE` so the real file
                // saves cleanly and open UI chats drop the stale row.
                self.finish_supersede_unsafe_projection(
                    step.account,
                    step.receipt,
                    step.origin,
                    &notice_superseded,
                    None,
                    message.outgoing,
                )?;
            }
        }
        let notice_row =
            wechat_profile::find_projected_message(location, keys, peer, &notice_id, options)?;
        let file_row = wechat_profile::find_projected_message(location, keys, peer, sid, options)?;
        let Some(notice_row) = notice_row else {
            if file_row.is_some()
                && self
                    .store
                    .runtime(step.account, &replacement_marker(step.receipt))?
                    .is_some()
            {
                // A replay after this receipt replaced the notice.
                self.complete_upload(step, target, incoming, &file, superseded)?;
                return Ok(UploadStep::Finished);
            }
            if file_row.is_none() {
                self.remember_handled_notice(step.account, peer, file.notice, sender);
            }
            return Ok(UploadStep::Continue);
        };
        let stored = self
            .profile_reader(step.account)?
            .message(&notice_row, Some(&state.own_username))?;
        let is_notice = stored.message_type == MESSAGE_TYPE
            && stored
                .local_type
                .parse::<u64>()
                .ok()
                .and_then(|value| i32::try_from(value >> 32).ok())
                .is_some_and(crate::upload_notices::is_upload_notice);
        if !is_notice {
            if file_row.is_some() {
                return Ok(UploadStep::Continue);
            }
            if let Some(record) = superseded {
                self.finish_supersede_unsafe_projection(
                    step.account,
                    step.receipt,
                    step.origin,
                    record,
                    None,
                    message.outgoing,
                )?;
            }
            self.skip_upload_command(step, message, TARGET_NOT_NOTICE)?;
            return Ok(UploadStep::Finished);
        }
        if stored.sender.as_deref().is_some_and(|s| s != sender) {
            // Only the notice's own sender can replace it.
            return Ok(UploadStep::Continue);
        }
        if file_row.is_some() || file.recalled {
            self.remove_notice(step, target, incoming, &file)?;
            return Ok(UploadStep::Continue);
        }
        self.store
            .put_runtime(step.account, &replacement_marker(step.receipt), b"1")?;
        self.complete_upload(step, target, incoming, &file, superseded)?;
        Ok(UploadStep::Finished)
    }

    fn remember_handled_notice(&self, account: &str, peer: &str, notice: u64, sender: &str) {
        self.upload_memory()
            .remember_handled(account, peer, notice, sender);
    }

    /// Delete the notice when its file is already saved, or was recalled
    /// before it arrived, and announce that the notice's message is gone.
    fn remove_notice(
        &self,
        step: SyncStep<'_>,
        target: ProfileTarget<'_>,
        incoming: MessageStep<'_>,
        file: &UploadFile,
    ) -> Result<()> {
        let ProfileTarget {
            location,
            keys,
            options,
        } = target;
        let MessageStep {
            message, sender, ..
        } = incoming;
        let peer = &message.peer;
        let removed = wechat_profile::apply_file_upload_notice_removal(
            location,
            keys,
            peer,
            &file.notice.to_string(),
            options,
        )?;
        self.remember_handled_notice(step.account, peer, file.notice, sender);
        let Some(removed) = removed else {
            return Ok(());
        };
        let id = crate::message_id(&removed)?;
        let change = message_commit::UploadChange::Removed;
        self.announce_change_once(step, message, &id, change)
    }

    /// Overwrite the notice with the file, then queue its download and
    /// announce the change with the command's receipt.
    fn complete_upload(
        &self,
        step: SyncStep<'_>,
        target: ProfileTarget<'_>,
        incoming: MessageStep<'_>,
        file: &UploadFile,
        superseded: Option<&crate::runtime::unsafe_projections::UnsafeProjectionRecord>,
    ) -> Result<()> {
        let ProfileTarget {
            location,
            keys,
            options,
        } = target;
        let MessageStep {
            message,
            sender,
            sid,
            ..
        } = incoming;
        let input = FileUploadCompletion {
            peer: message.peer.clone(),
            notice_server_id: file.notice.to_string(),
            file_server_id: sid.to_owned(),
            file_subtype: u32::try_from(file.subtype)?,
            content: std::str::from_utf8(&message.content)?.to_owned(),
            source: String::from_utf8(message.msgsource.clone().unwrap_or_default())?,
        };
        let source = wechat_profile::apply_file_upload_completion(location, keys, &input, options)?
            .context(codes::MESSAGE_IDENTITY_CONFLICT)?;
        self.apply_waiting_security(step.account, &message.peer, sid, &source, step.receipt)?;
        let id = crate::message_id(&source)?;
        let server = sid.parse::<u64>()?;
        let mut memory = self.upload_memory();
        memory.remember_handled(step.account, &message.peer, file.notice, sender);
        memory.remember_redirect(
            step.account,
            &message.peer,
            file.notice,
            server,
            chrono::Utc::now().timestamp(),
        );
        drop(memory);
        if file.download_media && step.origin != "profile_import" {
            self.queue_received_media(step.account, &id)?;
        }
        if let Some(record) = superseded {
            self.finish_supersede_unsafe_projection(
                step.account,
                step.receipt,
                step.origin,
                record,
                Some(&id),
                message.outgoing,
            )?;
        }
        self.announce_change(step, message, &id, message_commit::UploadChange::Completed)
    }

    /// A recall aimed at a notice the file replaced in the last 300 seconds
    /// is applied to the file as well, as the official client redirects it.
    pub(super) fn redirect_upload_recall(
        &self,
        step: SyncStep<'_>,
        recall: &crate::recalls::IncomingRecall,
    ) -> Result<()> {
        let Ok(notice) = recall.server.parse::<u64>() else {
            return Ok(());
        };
        let file = self.upload_memory().redirect(
            step.account,
            &recall.thread,
            notice,
            chrono::Utc::now().timestamp(),
        );
        let Some(file) = file else {
            return Ok(());
        };
        // Its own intent: the sealed command names the notice, not the file.
        self.apply_confirmed_recall_with_notice(
            step.account,
            &recall.thread,
            &file.to_string(),
            recall.recalled_at,
            recall.replacement_text.as_deref(),
            step.origin,
            &format!("{}:upload-recall", step.receipt),
        )?;
        Ok(())
    }
}

/// A file that names a notice, and how its command is applied.
struct UploadFile {
    subtype: i32,
    notice: u64,
    /// A recall for the file arrived before it.
    recalled: bool,
    download_media: bool,
}

#[cfg(test)]
#[path = "sync_upload_notices_tests.rs"]
mod tests;
