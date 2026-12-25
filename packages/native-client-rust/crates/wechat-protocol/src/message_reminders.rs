//! Message reminder wire codecs: `setmsgremind` (CGI 525) creates or removes one
//! reminder and `getremind` (CGI 866) lists those that haven't fired yet.
//!
//! WeChat keeps the reminders and assigns their IDs. The codecs are pure Rust
//! and do no I/O.
use crate::{
    errors::{Service, ServiceRejected},
    protobuf as p, wire, AccountState, MAX_MESSAGE_BYTES,
};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};

/// CGI number of `setmsgremind`.
pub const SET_MESSAGE_REMINDER_CGI: u16 = 525;
/// Path of `setmsgremind`.
pub const SET_MESSAGE_REMINDER_PATH: &str = "/cgi-bin/micromsg-bin/setmsgremind";
/// CGI number of `getremind`.
pub const GET_MESSAGE_REMINDERS_CGI: u16 = 866;
/// Path of `getremind`.
pub const GET_MESSAGE_REMINDERS_PATH: &str = "/cgi-bin/micromsg-bin/getremind";

/// Longest preview text, in bytes, accepted by [`encode_create_message_reminder`].
pub const MAX_REMINDER_TEXT_BYTES: usize = 4096;
/// Longest reminder ID, in bytes, accepted by [`encode_remove_message_reminder`].
pub const MAX_REMINDER_ID_BYTES: usize = 256;

const UNREADABLE: &str = "The message reminder reply could not be read";
const CREATE: u64 = 1;
const REMOVE: u64 = 2;
/// The client form in a `setmsgremind` request, as the Linux client sends it.
const DESKTOP: u64 = 2;
/// The kind of a reminder about a chat message. Other kinds are not listed.
const CHAT_MESSAGE: u32 = 1;

/// A reminder to create for one chat message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageReminderInput {
    /// Chat the message is in: the other person or the group, never the member who wrote it.
    pub chat: String,
    /// Server ID of the message.
    pub server_message_id: u64,
    /// Text the reminder shows for the message.
    pub text: String,
    /// When to remind, in seconds since the Unix epoch.
    pub remind_at: u32,
}

/// A reminder that hasn't fired yet, as WeChat lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingMessageReminder {
    /// ID WeChat gave the reminder.
    pub id: String,
    /// Chat the message is in.
    pub chat: String,
    /// Name of the chat, when WeChat sends one.
    pub chat_name: Option<String>,
    /// Server ID of the message.
    pub server_message_id: u64,
    /// Text the reminder shows for the message.
    pub text: String,
    /// When it reminds, in seconds since the Unix epoch.
    pub remind_at: u32,
    /// When it was created, in seconds since the Unix epoch.
    pub created_at: Option<u32>,
}

fn field(fields: &[p::Field], number: u32) -> Option<&p::Value> {
    let last = fields.iter().rev().find(|field| field.number == number);
    last.map(|field| &field.value)
}

fn varint(fields: &[p::Field], number: u32) -> Option<u64> {
    match field(fields, number) {
        Some(p::Value::Varint(value)) => Some(*value),
        _ => None,
    }
}

fn text(fields: &[p::Field], number: u32) -> Option<String> {
    match field(fields, number) {
        Some(p::Value::Bytes(value)) if !value.is_empty() => {
            std::str::from_utf8(value).ok().map(str::to_owned)
        }
        _ => None,
    }
}

fn set_request(state: &AccountState, operation: u64, reminder: &[Vec<u8>]) -> Result<Vec<u8>> {
    p::message(&[
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::uint(2, operation),
        p::bytes(3, &p::message(reminder)?),
        p::uint(4, DESKTOP),
    ])
}

/// Encode a `setmsgremind` request that creates a reminder. The ID is sent
/// empty: WeChat assigns it.
pub fn encode_create_message_reminder(
    state: &AccountState,
    input: &MessageReminderInput,
) -> Result<Vec<u8>> {
    ensure!(
        !input.chat.is_empty()
            && input.chat.len() <= 256
            && input.server_message_id != 0
            && input.remind_at != 0
            && !input.text.is_empty()
            && input.text.len() <= MAX_REMINDER_TEXT_BYTES,
        "Invalid message reminder"
    );
    let message = p::message(&[
        p::bytes(1, input.text.as_bytes()),
        p::bytes(3, input.chat.as_bytes()),
        p::uint(4, input.server_message_id),
    ])?;
    let reminder = [
        p::bytes(1, b""),
        p::uint(2, 1),
        p::uint(3, u64::from(input.remind_at)),
        p::uint(4, u64::from(CHAT_MESSAGE)),
        p::bytes(5, &message),
    ];
    set_request(state, CREATE, &reminder)
}

/// Decode the reply to a creation and return the new reminder's ID.
pub fn decode_create_message_reminder(raw: &[u8]) -> Result<String> {
    let fields = reply(raw)?;
    text(&fields, 2).context("The new message reminder has no ID")
}

/// Encode a `setmsgremind` request that removes the reminder with this ID.
pub fn encode_remove_message_reminder(state: &AccountState, id: &str) -> Result<Vec<u8>> {
    ensure!(
        !id.is_empty() && id.len() <= MAX_REMINDER_ID_BYTES,
        "Invalid message reminder ID"
    );
    set_request(state, REMOVE, &[p::bytes(1, id.as_bytes())])
}

/// Decode the reply to a removal.
pub fn decode_remove_message_reminder(raw: &[u8]) -> Result<()> {
    reply(raw).map(drop)
}

/// Encode a `getremind` request, which has no filter or page.
pub fn encode_get_message_reminders(state: &AccountState) -> Result<Vec<u8>> {
    p::message(&[p::bytes(
        1,
        &wire::base_request(&state.device, state.uin, 0)?,
    )])
}

/// Decode a `getremind` reply. Reminders of other kinds, and entries that name
/// no message, are left out.
pub fn decode_get_message_reminders(raw: &[u8]) -> Result<Vec<PendingMessageReminder>> {
    let mut reminders = Vec::new();
    for field in reply(raw)?.iter().filter(|field| field.number == 2) {
        let p::Value::Bytes(item) = &field.value else {
            continue;
        };
        reminders.extend(pending(&p::decode(item).context(UNREADABLE)?)?);
    }
    Ok(reminders)
}

fn pending(item: &[p::Field]) -> Result<Option<PendingMessageReminder>> {
    let small = |number| varint(item, number).and_then(|value| u32::try_from(value).ok());
    let Some(p::Value::Bytes(message)) = field(item, 5) else {
        return Ok(None);
    };
    if small(4) != Some(CHAT_MESSAGE) {
        return Ok(None);
    }
    let message = p::decode(message).context(UNREADABLE)?;
    let (Some(id), Some(chat), Some(server_message_id), Some(remind_at)) = (
        text(item, 1),
        text(&message, 3),
        varint(&message, 4).filter(|id| *id != 0),
        small(3),
    ) else {
        return Ok(None);
    };
    Ok(Some(PendingMessageReminder {
        id,
        chat,
        chat_name: text(&message, 5),
        server_message_id,
        text: text(&message, 1).unwrap_or_default(),
        remind_at,
        created_at: small(6).filter(|time| *time != 0),
    }))
}

fn reply(raw: &[u8]) -> Result<Vec<p::Field>> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "The message reminder reply is too large"
    );
    let fields = p::decode(raw).context(UNREADABLE)?;
    ServiceRejected::check(
        Service::MessageReminders,
        p::base_code(&fields).context(UNREADABLE)?,
    )?;
    Ok(fields)
}

#[cfg(test)]
#[path = "message_reminders_tests.rs"]
mod tests;
