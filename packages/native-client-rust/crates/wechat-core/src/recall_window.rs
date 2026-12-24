//! Which own messages can be recalled, and for how long after sending.
//!
//! WeChat's reply does not enforce either: it answers a recall of an old
//! message with status 0, like any other, and tells nobody. The official client
//! stops offering Recall instead, so a message past its time is refused here,
//! before anything is stored or sent.
//!
//! The limits are the official client's defaults. WeChat's servers can send that
//! client other values; this build does not read them.
//!
//! The age is this computer's time minus the message's create time. The
//! official client corrects its clock with the time WeChat sends; this build has
//! no such estimate. A clock that runs ahead shortens the time a message can be
//! recalled. One that runs behind lengthens it, and a message that seems to come
//! from the future is refused.
use crate::app_subtypes::{FILE, FILE_VARIANT, MESSAGE_TYPE, RED_PACKET, TRANSFER};
use std::fmt;
use wechat_error::codes;
use wechat_profile::{Message, SqlValue};

/// The message type of a call record.
const CALL_RECORD: i64 = 50;
/// System notices have this type or a higher one.
const SYSTEM_NOTICE: i64 = 10_000;
/// `status` of a file whose upload was canceled, and of one that stopped. Only
/// the official client writes these.
const STOPPED_UPLOAD: [i64; 2] = [9, 10];
/// How far ahead of this computer's clock a new message's create time may be.
/// The official client ignores a clock difference up to this size.
const CLOCK_TOLERANCE_SECONDS: i64 = 10;

/// How long a message can be recalled after it was sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecallLimit {
    /// Every message that is not a file.
    TwoMinutes,
    /// A file of any size.
    ThreeHours,
    /// A file whose upload was canceled or stopped after WeChat gave it an ID.
    FiveDays,
}

impl RecallLimit {
    /// The last age, in seconds, at which the message can be recalled.
    const fn seconds(self) -> i64 {
        match self {
            Self::TwoMinutes => 120,
            Self::ThreeHours => 10_800,
            Self::FiveDays => 431_999,
        }
    }

    /// The limit as the API names it.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TwoMinutes => "within_2_minutes",
            Self::ThreeHours => "within_3_hours",
            Self::FiveDays => "within_5_days",
        }
    }
}

/// A recall refused because the message is past its limit. Displays as
/// `recall_window_expired`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecallExpired {
    limit: RecallLimit,
}

impl RecallExpired {
    /// A message is past `limit`.
    pub const fn new(limit: RecallLimit) -> Self {
        Self { limit }
    }

    /// The limit the message is past.
    pub const fn limit(&self) -> RecallLimit {
        self.limit
    }

    /// Find a [`RecallExpired`] cause anywhere in `error`'s chain.
    pub fn find(error: &anyhow::Error) -> Option<&Self> {
        error.chain().find_map(|cause| cause.downcast_ref())
    }
}

impl fmt::Display for RecallExpired {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(codes::RECALL_WINDOW_EXPIRED.as_str())
    }
}

impl std::error::Error for RecallExpired {}

/// An application message's subtype: the high half of its stored type, or the
/// message's own XML where a row has only the plain type.
fn subtype(message: &Message) -> Option<i32> {
    if message.message_type != MESSAGE_TYPE {
        return None;
    }
    let stored = message.local_type.parse::<u64>().ok()? >> 32;
    match i32::try_from(stored).ok()? {
        0 => crate::quotes::message_app(message).map(|app| app.subtype),
        subtype => Some(subtype),
    }
}

/// Whether messages of this kind can be recalled at all.
pub(crate) fn recallable_kind(message: &Message) -> bool {
    (1..SYSTEM_NOTICE).contains(&message.message_type)
        && message.message_type != CALL_RECORD
        && !matches!(subtype(message), Some(TRANSFER | RED_PACKET))
}

/// Built-in accounts, official accounts, Mini Program customer service and
/// enterprise sub-chats, as far as their IDs show it.
fn excluded_id(chat: &str) -> bool {
    ["@app", "@qy_u", "@qy_g"]
        .iter()
        .any(|end| chat.ends_with(end))
        || chat.contains("@weclaw")
        || chat.starts_with("gh_")
        || crate::peer_classification::system_peer(chat)
}

/// Whether a message sent to this chat can be recalled.
pub(crate) fn recallable_chat(reader: &wechat_profile::ProfileReader, chat: &str) -> bool {
    if excluded_id(chat) {
        return false;
    }
    if crate::pats::is_group(chat) {
        return true;
    }
    // Some official accounts have ordinary-looking names; the contact row tells.
    let metadata = reader.peer_metadata(&[chat.to_owned()]).unwrap_or_default();
    crate::peer_classification::peer_classification(chat, metadata.get(chat)).category
        != crate::peer_classification::PeerCategory::Business
}

fn limit(message: &Message) -> RecallLimit {
    if !matches!(subtype(message), Some(FILE | FILE_VARIANT)) {
        return RecallLimit::TwoMinutes;
    }
    match message.raw_fields.get("status") {
        Some(SqlValue::Integer(status))
            if status
                .parse()
                .is_ok_and(|status| STOPPED_UPLOAD.contains(&status)) =>
        {
            RecallLimit::FiveDays
        }
        _ => RecallLimit::ThreeHours,
    }
}

/// Refuse an own message that is too old to recall at `now` (Unix seconds).
pub(crate) fn check(message: &Message, now: i64) -> Result<(), RecallExpired> {
    let limit = limit(message);
    let age = now.saturating_sub(message.create_time);
    if (-CLOCK_TOLERANCE_SECONDS..=limit.seconds()).contains(&age) {
        return Ok(());
    }
    Err(RecallExpired::new(limit))
}

#[cfg(test)]
#[path = "recall_window_tests.rs"]
mod tests;
