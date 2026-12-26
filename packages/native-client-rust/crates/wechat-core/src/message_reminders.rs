//! Reminders about chat messages, as the official client's Reminder menu sets
//! them (CGI 525 and 866).
//!
//! WeChat keeps the pending reminders and the official client stores none of
//! them, so nothing here writes to the profile or a sidecar: the list is asked
//! for each time. When one is due, WeChat posts a notification card to the
//! built-in reminders chat (`gh_245d55d57927`, or `notifymessage` /
//! `notification_messages` in official profiles), which arrives through the
//! normal sync.
use super::*;
use crate::downloads;
use anyhow::ensure;
use wechat_protocol::message_reminders::{
    MessageReminderInput, PendingMessageReminder, MAX_REMINDER_ID_BYTES,
};

/// A reminder to set for a message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MessageReminderRequest {
    /// ID of the message to be reminded of.
    pub message_id: String,
    /// When to remind, as an RFC 3339 time more than five minutes ahead.
    pub remind_at: String,
}

/// A reminder about a chat message that hasn't fired yet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MessageReminder {
    /// ID WeChat gave the reminder.
    pub id: String,
    /// ID of the chat the message is in.
    pub thread_id: String,
    /// Name of the chat, or null when WeChat didn't send one.
    pub thread_name: Option<String>,
    /// The message's `serverId`.
    pub server_id: String,
    /// The line of text the reminder shows for the message.
    pub text: String,
    /// When it reminds, as an RFC 3339 time.
    pub remind_at: String,
    /// When it was set, as an RFC 3339 time. Null for one that was just added.
    pub created_at: Option<String>,
}

/// The reminders that haven't fired yet, soonest first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS, schemars::JsonSchema)]
pub struct MessageReminderList {
    /// Reminders set on this account from any device.
    pub items: Vec<MessageReminder>,
}

/// A removed reminder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS, schemars::JsonSchema)]
pub struct MessageReminderRemoval {
    /// ID of the reminder that was removed.
    pub id: String,
}

/// The message types the official Linux client offers a reminder for, besides
/// application messages.
const REMINDABLE_TYPES: [i64; 8] = [
    downloads::MSG_TYPE_TEXT,
    downloads::MSG_TYPE_IMAGE,
    downloads::MSG_TYPE_VOICE,
    downloads::MSG_TYPE_CONTACT_CARD,
    downloads::MSG_TYPE_VIDEO,
    downloads::MSG_TYPE_STICKER,
    downloads::MSG_TYPE_LOCATION,
    downloads::MSG_TYPE_WECOM_CONTACT_CARD,
];

/// Chats whose messages the official Linux client offers no reminder for.
const EXCLUDED_CHATS: [&str; 15] = [
    "blogapp",
    "brandservicesessionholder",
    "brandsessionholder",
    "floatbottle",
    "fmessage",
    "masssendapp",
    "medianote",
    "newsapp",
    "notification_messages",
    "notifymessage",
    "@opencustomerservicemsg",
    "qmessage",
    "qqmail",
    "tmessage",
    "weibo",
];

fn excluded_chat(chat: &str) -> bool {
    EXCLUDED_CHATS.contains(&chat)
        || chat.contains("@kefu.openim")
        || chat.contains("@weclaw")
        || ["@qy_u", "@qy_g", "@app"]
            .iter()
            .any(|end| chat.ends_with(end))
}

/// The official client offers no time that is five minutes away or less.
fn remind_time(at: &str, now: i64) -> Result<u32> {
    let at = chrono::DateTime::parse_from_rfc3339(at)
        .map_err(|_| codes::INVALID_REMINDER_TIME)?
        .timestamp();
    ensure!(at > now + 300, codes::INVALID_REMINDER_TIME);
    u32::try_from(at).map_err(|_| codes::INVALID_REMINDER_TIME.into())
}

/// Whether a message is one the official client offers a reminder for.
fn remindable(message: &wechat_profile::Message) -> bool {
    match message.message_type {
        crate::app_subtypes::MESSAGE_TYPE => {
            // A chat history can be too long for the general reader.
            let subtype = crate::quotes::message_app(message)
                .map(|app| app.subtype)
                .or_else(|| crate::quotes::forwarded_message(message).map(|read| read.subtype));
            subtype.is_some_and(|subtype| {
                crate::app_subtypes::REMINDABLE.contains(&subtype)
                    || crate::app_subtypes::REMINDABLE_UNNAMED.contains(&subtype)
                    || (subtype == crate::app_subtypes::TRANSFER && message.outgoing == Some(false))
            })
        }
        kind => REMINDABLE_TYPES.contains(&kind),
    }
}

fn rfc3339(seconds: u32) -> String {
    chrono::DateTime::from_timestamp(i64::from(seconds), 0)
        .unwrap_or_default()
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

impl From<PendingMessageReminder> for MessageReminder {
    fn from(pending: PendingMessageReminder) -> Self {
        Self {
            id: pending.id,
            thread_id: pending.chat,
            thread_name: pending.chat_name,
            server_id: pending.server_message_id.to_string(),
            text: pending.text,
            remind_at: rfc3339(pending.remind_at),
            created_at: pending.created_at.map(rfc3339),
        }
    }
}

/// Give a refusal by the reminder service its own code. A sign-in problem
/// keeps the one it has.
fn refused(error: anyhow::Error) -> anyhow::Error {
    match wechat_protocol::ServiceRejected::find(&error) {
        Some(rejected)
            if rejected.service == wechat_protocol::Service::MessageReminders
                && !wechat_protocol::is_session_rejected(&error) =>
        {
            error.context(codes::REMINDER_REFUSED)
        }
        _ => error,
    }
}

/// Setting a reminder twice makes two, so a failure after the request was sent
/// says that its outcome is unknown. A refusal and a sign-in problem are answers.
fn uncertain(error: anyhow::Error) -> anyhow::Error {
    let answered = wechat_protocol::ServiceRejected::find(&error).is_some()
        || wechat_protocol::is_session_rejected(&error);
    if answered || super::favorites::not_sent(&error) {
        error
    } else {
        error.context(codes::REMINDER_UNCERTAIN)
    }
}

/// WeChat made the change whatever happens to the saved credentials; a session
/// that changed meanwhile keeps its own.
fn note_unsaved(saved: Result<()>) {
    if let Err(error) = saved {
        eprintln!("[wechat-reminders] credentials after a change not saved: {error:#}");
    }
}

impl Core {
    /// Set a reminder for a saved message. Each call sets another one.
    pub async fn add_message_reminder(
        self: &Arc<Self>,
        account: &str,
        request: &MessageReminderRequest,
    ) -> Result<MessageReminder> {
        crate::source_message_id(&request.message_id)?;
        let remind_at = remind_time(&request.remind_at, chrono::Utc::now().timestamp())?;
        let message_id = request.message_id.clone();
        let (input, id, saved) = self
            .reminder_request(
                account,
                false,
                move |core, account, state| {
                    core.reminder_input(account, &message_id, remind_at, &state.own_username)
                },
                |upstream, state, input| upstream.create_message_reminder(state, input),
            )
            .await?;
        note_unsaved(saved);
        Ok(MessageReminder {
            id,
            thread_id: input.chat,
            thread_name: None,
            server_id: input.server_message_id.to_string(),
            text: input.text,
            remind_at: rfc3339(remind_at),
            created_at: None,
        })
    }

    /// Ask WeChat for the reminders that haven't fired yet, soonest first.
    pub async fn message_reminders(self: &Arc<Self>, account: &str) -> Result<MessageReminderList> {
        let ((), mut pending, saved) = self
            .reminder_request(
                account,
                true,
                |_, _, _| Ok(()),
                |upstream, state, ()| upstream.message_reminders(state),
            )
            .await?;
        saved?;
        pending.sort_by(|a, b| (a.remind_at, &a.id).cmp(&(b.remind_at, &b.id)));
        Ok(MessageReminderList {
            items: pending.into_iter().map(Into::into).collect(),
        })
    }

    /// Remove one reminder by the ID WeChat gave it.
    pub async fn remove_message_reminder(
        self: &Arc<Self>,
        account: &str,
        id: &str,
    ) -> Result<MessageReminderRemoval> {
        ensure!(
            !id.is_empty()
                && id.len() <= MAX_REMINDER_ID_BYTES
                && id.bytes().all(|byte| byte.is_ascii_graphic()),
            codes::INVALID_REMINDER_ID
        );
        let id = id.to_owned();
        let (id, (), saved) = self
            .reminder_request(
                account,
                true,
                move |_, _, _| Ok(id),
                |upstream, state, id| upstream.remove_message_reminder(state, id),
            )
            .await?;
        note_unsaved(saved);
        Ok(MessageReminderRemoval { id })
    }

    /// The reminder WeChat gets for a saved message.
    fn reminder_input(
        &self,
        account: &str,
        message_id: &str,
        remind_at: u32,
        own_username: &str,
    ) -> Result<MessageReminderInput> {
        let own = Some(own_username);
        let reader = self.profile_reader_owned(account)?;
        let message = Self::saved_message(&reader, message_id, own)?;
        let shown = self.normalize_recalled(account, message.clone(), own, &reader)?;
        let server_message_id = message
            .server_message_id
            .as_deref()
            .and_then(|id| id.parse::<u64>().ok())
            .filter(|id| *id != 0);
        match (message.peer.as_deref(), server_message_id) {
            (Some(chat), Some(server_message_id))
                if remindable(&message) && !excluded_chat(chat) && !shown["recall"].is_object() =>
            {
                Ok(MessageReminderInput {
                    chat: chat.to_owned(),
                    server_message_id,
                    text: crate::thread_summaries::preview_text(&shown),
                    remind_at,
                })
            }
            _ => bail!(codes::REMINDER_MESSAGE_UNSUPPORTED),
        }
    }

    /// Prepare one request from the profile, then send it once with the account
    /// lock released. An error after sending leaves its outcome unknown, which is
    /// `reminder_uncertain` unless the request is `repeatable`: sending it again
    /// does no harm. The last
    /// part of the result says whether the session the request was sent on
    /// was still the account's when WeChat answered.
    async fn reminder_request<I, T>(
        self: &Arc<Self>,
        account: &str,
        repeatable: bool,
        prepare: impl FnOnce(&Core, &str, &AccountState) -> Result<I> + Send + 'static,
        send: impl FnOnce(&dyn crate::upstream::Upstream, &mut AccountState, &I) -> Result<T>
            + Send
            + 'static,
    ) -> Result<(I, T, Result<()>)>
    where
        I: Send + 'static,
        T: Send + 'static,
    {
        if self.stopping.load(Ordering::Acquire) {
            bail!(codes::SERVICE_STOPPING);
        }
        if self.account_status(account)?["authenticated"] != true {
            bail!(codes::AUTH_REQUIRED);
        }
        self.session_request(account, "message_reminder", |fence| async move {
            let guard = self.lock_account(account).await?;
            let (core, account) = (self.clone(), account.to_owned());
            blocking(move || {
                let desired = core.store.runtime(&account, "desired")?;
                if core.account_status(&account)?["authenticated"] != true {
                    bail!(codes::AUTH_REQUIRED);
                }
                let mut state = core.session_state(&account, &fence)?;
                let input = prepare(&core, &account, &state)?;
                let expected = core
                    .store
                    .runtime(&account, "account-state")?
                    .context(codes::AUTH_REQUIRED)?;
                let mut permit = crate::account_network::AccountNetworkPermit {
                    guard: Some(guard),
                    runtime: tokio::runtime::Handle::current(),
                };
                let reply = permit
                    .transfer(&core, &account, || {
                        let upstream = core.account_upstream(&account).map_err(|error| {
                            error.context(wechat_protocol::NativeRequestNotSubmitted)
                        })?;
                        send(upstream.as_ref(), &mut state, &input)
                    })
                    .map_err(|error| {
                        let error = core.interrupted_request_error(
                            &account,
                            &fence,
                            desired.as_deref(),
                            repeatable,
                            refused(error),
                        );
                        if repeatable {
                            error
                        } else {
                            uncertain(error)
                        }
                    })?;
                let saved = core.save_network_state(
                    &account,
                    &state,
                    &expected,
                    &fence,
                    desired.as_deref(),
                );
                Ok((input, reply, saved))
            })
            .await
        })
        .await
    }
}

#[cfg(test)]
#[path = "message_reminders_tests.rs"]
mod tests;
