//! The result of WeChat's safety check of a message, which arrives as a
//! type-10002 `<sysmsg type="secmsg">`. The official Linux client saves it
//! with the message in `packed_info_data` field 8, and holds a check whose
//! message hasn't arrived yet in memory only (forgotten on restart).
use super::*;
use crate::quotes::{child, leaf};
use crate::runtime::message_results::MessageSecurityCheck;
use crate::{MessageChange, MessageDirection, MessageUpdatedEvent};
use std::collections::{BTreeMap, VecDeque};
use wechat_profile::{MessageSecurity, ProfileError};

const SYSMSG_TYPE: &str = "secmsg";
const MAX_XML_BYTES: usize = 64 * 1024;
/// Most distinct messages held in memory while waiting for their row.
const MAX_WAITING_MESSAGES: usize = 1024;

type WaitingKey = (String, String, String);

/// Merge `change` into `base` field-by-field (matching official `MergeMessageSecInfo`):
/// present fields overwrite, absent fields stay untouched.
fn merge_security(base: &mut MessageSecurity, change: &MessageSecurity) {
    if let Some(value) = change.bubble_type {
        base.bubble_type = Some(value);
    }
    if let Some(value) = change.preview_type {
        base.preview_type = Some(value);
    }
    if let Some(value) = change.fr_type {
        base.fr_type = Some(value);
    }
    if let Some(value) = change.risk_file_flag {
        base.risk_file_flag = Some(value);
    }
    if let Some(value) = &change.risk_file_md5_list {
        base.risk_file_md5_list = Some(value.clone());
    }
    if let Some(value) = &change.risk_warning_url {
        base.risk_warning_url = Some(value.clone());
    }
    if let Some(value) = change.fold_reduce {
        base.fold_reduce = Some(value);
    }
    if let Some(value) = change.block_range {
        base.block_range = Some(value);
    }
    if let Some(value) = change.unread_media_expired {
        base.unread_media_expired = Some(value);
    }
}

/// Bounded in-memory map for safety checks that arrived before their message.
/// Matches the official Linux and Android clients: nothing is persisted to the
/// sidecar and waiting checks are dropped on restart or account reset.
/// Multiple early checks for the same message merge field-wise in arrival order.
#[derive(Default)]
pub(crate) struct WaitingMessageSecurity {
    entries: BTreeMap<WaitingKey, MessageSecurity>,
    order: VecDeque<WaitingKey>,
}

impl WaitingMessageSecurity {
    fn push(&mut self, account: &str, thread: &str, server_id: &str, security: &MessageSecurity) {
        let key = (account.to_owned(), thread.to_owned(), server_id.to_owned());
        if let Some(existing) = self.entries.get_mut(&key) {
            merge_security(existing, security);
            return;
        }
        while self.entries.len() >= MAX_WAITING_MESSAGES {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            self.entries.remove(&oldest);
        }
        self.order.push_back(key.clone());
        self.entries.insert(key, security.clone());
    }

    fn peek(&self, account: &str, thread: &str, server_id: &str) -> Option<MessageSecurity> {
        if self.entries.is_empty() {
            return None;
        }
        let key = (account.to_owned(), thread.to_owned(), server_id.to_owned());
        self.entries.get(&key).cloned()
    }

    fn remove(&mut self, account: &str, thread: &str, server_id: &str) {
        if self.entries.is_empty() {
            return;
        }
        let key = (account.to_owned(), thread.to_owned(), server_id.to_owned());
        if self.entries.remove(&key).is_some() {
            if let Some(pos) = self.order.iter().position(|queued| queued == &key) {
                self.order.remove(pos);
            }
        }
    }

    pub(crate) fn clear_account(&mut self, account: &str) {
        if self.entries.is_empty() {
            return;
        }
        self.entries.retain(|(owner, _, _), _| owner != account);
        self.order.retain(|(owner, _, _)| owner != account);
    }

    #[cfg(test)]
    fn contains(&self, account: &str, thread: &str, server_id: &str) -> bool {
        self.entries
            .contains_key(&(account.to_owned(), thread.to_owned(), server_id.to_owned()))
    }
}

/// A received result and the message it is about.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct SecurityControl {
    thread: String,
    server_id: String,
    security: MessageSecurity,
}

/// Resolve the target chat for `<secmsg>`: fall back to `peer` only when
/// `<session>` is absent or a single empty namespace-free leaf; reject
/// duplicate, namespaced, nested, invalid or cross-chat `<session>` elements.
fn target_thread(control: roxmltree::Node<'_, '_>, peer: &str) -> Option<String> {
    let mut sessions = control
        .children()
        .filter(|node| node.is_element() && node.tag_name().name() == "session");
    let Some(first) = sessions.next() else {
        identity(peer).ok()?;
        return Some(peer.to_owned());
    };
    if sessions.next().is_some() || first.tag_name().namespace().is_some() {
        return None;
    }
    let raw = leaf(first)?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        identity(peer).ok()?;
        return Some(peer.to_owned());
    }
    identity(trimmed).ok()?;
    (trimmed == peer).then(|| trimmed.to_owned())
}

fn parse(xml: &str, peer: &str) -> Option<SecurityControl> {
    if !xml.contains(SYSMSG_TYPE) {
        return None;
    }
    let xml = crate::readonly_summaries::strip_xml_prolog(xml);
    let doc = crate::readonly_summaries::parse_xml_bounded(xml, MAX_XML_BYTES)?;
    let root = doc.root_element();
    if root.tag_name().name() != "sysmsg"
        || root.tag_name().namespace().is_some()
        || root.attribute("type") != Some(SYSMSG_TYPE)
    {
        return None;
    }
    let control = child(root, SYSMSG_TYPE)?;
    let thread = target_thread(control, peer)?;
    let server_id: u64 = child(control, "newmsgid")
        .and_then(leaf)?
        .trim()
        .parse()
        .ok()?;
    let node = child(control, "sec_msg_node")?;
    let text = |name| child(node, name).and_then(leaf);
    // Match the official Linux parser: an omitted element stays absent (keeping
    // any previously stored value), while a present empty element such as
    // `<fr-type></fr-type>` parses as 0.
    let number = |name| {
        let raw = text(name)?;
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            Some(0)
        } else {
            trimmed.parse::<i32>().ok()
        }
    };
    let mut security = MessageSecurity::default();
    security.bubble_type = number("bubble-type");
    security.preview_type = number("preview-type");
    security.fr_type = number("fr-type");
    security.risk_file_flag = number("risk-file-flag");
    security.risk_file_md5_list = text("risk-file-md5-list");
    security.risk_warning_url = text("risk-warning-url");
    security.fold_reduce = number("fold-reduce");
    security.block_range = number("block-range");
    security.unread_media_expired = number("unread-media-expired");
    (server_id != 0 && security != MessageSecurity::default()).then(|| SecurityControl {
        thread,
        server_id: server_id.to_string(),
        security,
    })
}

/// The safety check result in a received control, for a message of the chat
/// it arrived in.
pub(super) fn incoming(message: &AddMessage) -> Option<SecurityControl> {
    parse(crate::system_notices::control_xml(message)?, &message.peer)
}

/// `None` for a saved row that can't take a result: its column can't be read,
/// or the message ID isn't unique. Trying again wouldn't help, and an error
/// would hold every later command.
fn usable<T>(result: std::result::Result<T, ProfileError>) -> Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(ProfileError::InvalidMetadata | ProfileError::ResourceLimit) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn stage_key(receipt: &str) -> String {
    format!("security-checked-stage:{receipt}")
}

impl Core {
    fn waiting_security_memory(&self) -> std::sync::MutexGuard<'_, WaitingMessageSecurity> {
        self.waiting_message_security
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Save a received result with its message, or keep it in memory until the
    /// message arrives, and finish the command.
    pub(super) fn apply_message_security(
        &self,
        step: SyncStep<'_>,
        control: &SecurityControl,
        own: &str,
    ) -> Result<()> {
        let SyncStep {
            account,
            command,
            receipt,
            origin,
        } = step;
        self.retain_control_raw(account, command, receipt)?;
        let (location, keys) = self.profile_location_keys(account)?;
        let options = self.write_options(account, receipt)?;
        let (thread, server_id) = (&control.thread, &control.server_id);
        let found = usable(wechat_profile::find_projected_message(
            &location, &keys, thread, server_id, &options,
        ))?;
        let Some(Some(source)) = found else {
            if matches!(found, Some(None)) {
                self.waiting_security_memory()
                    .push(account, thread, server_id, &control.security);
            }
            return self.store.put_runtime(account, receipt, b"1");
        };
        let stage = stage_key(receipt);
        let staged = self.store.runtime(account, &stage)?.is_some();
        let before_msg = self
            .profile_reader_owned(account)?
            .message(&source, Some(own))?;
        let eligible = before_msg.message_type < i64::from(crate::system_notices::STORED_TYPE);
        let before_sec = before_msg.saved_security();
        let mut after_sec = before_sec.clone().unwrap_or_default();
        merge_security(&mut after_sec, &control.security);
        let has_saved_security = before_sec.is_some();
        let before_shown = before_sec.and_then(MessageSecurityCheck::shown);
        let after_shown = MessageSecurityCheck::shown(after_sec);
        let visible_change = eligible && before_shown != after_shown;
        if visible_change && !staged {
            self.store.put_runtime(account, &stage, b"1")?;
        }
        let saved = usable(wechat_profile::apply_message_security(
            &location,
            &keys,
            thread,
            &source,
            &control.security,
            &options,
        ))?;
        let replay_announce =
            staged && eligible && has_saved_security && before_shown == after_shown;
        let should_announce = match saved {
            Some(true) => visible_change || staged,
            Some(false) => replay_announce,
            None => false,
        };
        let id = crate::message_id(&source)?;
        if should_announce && !self.commit_is_pending(account, &id, thread, server_id)? {
            let event = MessageUpdatedEvent {
                change: Some(MessageChange::SecurityChecked),
                direction: MessageDirection::of(before_msg.outgoing.unwrap_or(false)),
                message_id: id,
                origin: origin.to_owned(),
                thread_id: thread.clone(),
            };
            let key = format!("security-checked:{receipt}");
            self.store
                .append_event_once_and_put(account, &key, &event, receipt, b"1")?;
        } else {
            self.store.put_runtime(account, receipt, b"1")?;
        }
        if staged || visible_change {
            self.store.clear_runtime(account, &stage)?;
        }
        Ok(())
    }

    /// Whether a streaming type-34 voice message still hasn't emitted `message.committed`,
    /// including the brief window after `settle_after` before the sweep settles it.
    fn streaming_voice_holds_commit(&self, account: &str, message_id: &str) -> Result<bool> {
        let Some(raw) = self
            .store
            .runtime(account, &streaming_voice_key(message_id))?
        else {
            return Ok(false);
        };
        let Ok(pending) = serde_json::from_slice::<PendingStreamingVoice>(&raw) else {
            return Ok(false);
        };
        Ok(!pending.settled)
    }

    /// Whether a saved message's `message.committed` still waits for a
    /// forwarded history's content or the end of a voice note.
    fn commit_is_pending(
        &self,
        account: &str,
        id: &str,
        thread: &str,
        server_id: &str,
    ) -> Result<bool> {
        Ok(self.streaming_voice_holds_commit(account, id)?
            || self.expansion_holds_commit(account, thread, server_id)?)
    }

    /// Drop any waiting checks for a message that arrived already recalled.
    pub(super) fn discard_waiting_security(&self, account: &str, thread: &str, server_id: &str) {
        self.waiting_security_memory()
            .remove(account, thread, server_id);
    }

    /// Re-queue a safety check already saved on a temporary projected row before
    /// deleting that row (via real-sync replacement or undo) so the canonical row
    /// receives it when real sync writes it.
    pub(crate) fn preserve_waiting_security(
        &self,
        account: &str,
        thread: &str,
        server_id: &str,
        security: &MessageSecurity,
    ) {
        self.waiting_security_memory()
            .push(account, thread, server_id, security);
    }

    /// Save the results that arrived before this message, if any did. Call it
    /// before the message is announced, so that no other event is needed.
    pub(super) fn apply_waiting_security(
        &self,
        account: &str,
        thread: &str,
        server_id: &str,
        source: &SourceMessageId,
        receipt: &str,
    ) -> Result<()> {
        let Some(waiting) = self
            .waiting_security_memory()
            .peek(account, thread, server_id)
        else {
            return Ok(());
        };
        let (location, keys) = self.profile_location_keys(account)?;
        let options = self.write_options(account, receipt)?;
        usable(wechat_profile::apply_message_security(
            &location, &keys, thread, source, &waiting, &options,
        ))?;
        self.waiting_security_memory()
            .remove(account, thread, server_id);
        Ok(())
    }
}

#[cfg(test)]
#[path = "sync_message_security_tests.rs"]
mod tests;
