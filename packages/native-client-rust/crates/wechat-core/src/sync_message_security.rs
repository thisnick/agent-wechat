//! The result of WeChat's safety check of a message, which arrives after the
//! message as a type-10002 `<sysmsg type="secmsg">`. The official Linux
//! 4.1.13.29 client saves it with the message, and keeps a result whose
//! message hasn't arrived until it does.
use super::*;
use crate::quotes::{child, leaf};
use crate::{MessageChange, MessageCommittedEvent, MessageDirection, MessageUpdatedEvent};
use wechat_profile::{MessageSecurity, ProfileError};

const SYSMSG_TYPE: &str = "secmsg";
const MAX_XML_BYTES: usize = 64 * 1024;
/// The most results kept for one message that hasn't arrived.
const MAX_WAITING: usize = 8;

/// A received result and the message it is about.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct SecurityControl {
    thread: String,
    server_id: String,
    security: MessageSecurity,
}

fn parse(xml: &str) -> Option<SecurityControl> {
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
    let thread = child(control, "session").and_then(leaf)?.trim().to_owned();
    identity(&thread).ok()?;
    let server_id: u64 = child(control, "newmsgid")
        .and_then(leaf)?
        .trim()
        .parse()
        .ok()?;
    let node = child(control, "sec_msg_node")?;
    let text = |name| child(node, name).and_then(leaf);
    let number = |name| text(name).and_then(|value| value.trim().parse::<u32>().ok());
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
    parse(crate::system_notices::control_xml(message)?)
        .filter(|control| control.thread == message.peer)
}

/// Where the results that arrived before their message wait for it.
fn waiting_key(thread: &str, server_id: &str) -> String {
    let thread = crate::media::digest(thread.as_bytes());
    format!("message-security:{thread}:{server_id}")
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

impl Core {
    /// Save a received result with its message, or keep it until the message
    /// arrives, and finish the command.
    pub(super) fn apply_message_security(
        &self,
        step: SyncStep<'_>,
        message: &AddMessage,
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
        let mut announced = None;
        match found {
            Some(Some(source)) => {
                let security = &control.security;
                let saved = usable(wechat_profile::apply_message_security(
                    &location, &keys, &source, security, &options,
                ))?;
                if saved == Some(true) {
                    announced = Some(source);
                }
            }
            Some(None) => self.keep_waiting_security(account, message, control)?,
            None => {}
        }
        let Some(source) = announced else {
            return self.store.put_runtime(account, receipt, b"1");
        };
        let id = crate::message_id(&source)?;
        if self.commit_is_pending(account, &id, thread, server_id)? {
            // The message is announced later, with its result.
            return self.store.put_runtime(account, receipt, b"1");
        }
        let saved = self.profile_reader(account)?.message(&source, Some(own))?;
        let event = MessageUpdatedEvent {
            change: Some(MessageChange::SecurityChecked),
            direction: MessageDirection::of(saved.outgoing.unwrap_or(false)),
            message_id: id,
            origin: origin.to_owned(),
            thread_id: thread.clone(),
        };
        let key = format!("security-checked:{receipt}");
        self.store
            .append_event_once_and_put(account, &key, &event, receipt, b"1")?;
        Ok(())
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
        Ok(self.streaming_voice_active(account, id)?
            || self.expansion_holds_commit(account, thread, server_id)?)
    }

    /// Keep a result for a message that hasn't arrived, after those already
    /// kept for it. A command applied again after a crash adds nothing.
    fn keep_waiting_security(
        &self,
        account: &str,
        message: &AddMessage,
        control: &SecurityControl,
    ) -> Result<()> {
        let Some(xml) = crate::system_notices::control_xml(message) else {
            return Ok(());
        };
        let key = waiting_key(&control.thread, &control.server_id);
        let mut waiting = self.waiting_security(account, &key)?.unwrap_or_default();
        if waiting.last().is_some_and(|kept| kept == xml) {
            return Ok(());
        }
        if waiting.len() == MAX_WAITING {
            waiting.remove(0);
        }
        waiting.push(xml.to_owned());
        let sealed = self
            .vault
            .seal(account, &key, &serde_json::to_vec(&waiting)?)?;
        self.store.put_runtime(account, &key, &sealed)
    }

    fn waiting_security(&self, account: &str, key: &str) -> Result<Option<Vec<String>>> {
        let Some(sealed) = self.store.runtime(account, key)? else {
            return Ok(None);
        };
        let content = self.vault.open_record(account, key, &sealed)?;
        Ok(Some(serde_json::from_slice(&content)?))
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
        let key = waiting_key(thread, server_id);
        let Some(waiting) = self.waiting_security(account, &key)? else {
            return Ok(());
        };
        let (location, keys) = self.profile_location_keys(account)?;
        let options = self.write_options(account, receipt)?;
        for control in waiting.iter().filter_map(|xml| parse(xml)) {
            let security = &control.security;
            usable(wechat_profile::apply_message_security(
                &location, &keys, source, security, &options,
            ))?;
        }
        self.store.clear_runtime(account, &key)
    }

    /// Announce the saved row of a message sent from here, with any result
    /// that arrived before the row, and write the receipt.
    pub(in crate::runtime) fn announce_local_send(
        &self,
        account: &str,
        thread: &str,
        server_id: &str,
        source: &SourceMessageId,
        receipt: &str,
    ) -> Result<()> {
        self.apply_waiting_security(account, thread, server_id, source, receipt)?;
        let id = crate::message_id(source)?;
        let key = format!("message:{id}");
        let event = MessageCommittedEvent {
            direction: MessageDirection::Outgoing,
            message_id: id,
            origin: "local_send".into(),
            thread_id: thread.to_owned(),
        };
        self.store.append_event_once(account, &key, &event)?;
        self.store.put_runtime(account, receipt, b"1")
    }
}

#[cfg(test)]
#[path = "sync_message_security_tests.rs"]
mod tests;
