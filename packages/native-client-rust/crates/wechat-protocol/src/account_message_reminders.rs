//! Account-owned message reminder RPCs.
use super::*;
use crate::message_reminders::{
    self as reminders, MessageReminderInput, PendingMessageReminder, GET_MESSAGE_REMINDERS_CGI,
    GET_MESSAGE_REMINDERS_PATH, SET_MESSAGE_REMINDER_CGI, SET_MESSAGE_REMINDER_PATH,
};

impl NativeClient {
    /// Create a reminder for one chat message (`setmsgremind`) and return its ID.
    /// Each call creates another reminder.
    pub async fn create_message_reminder(&self, input: &MessageReminderInput) -> Result<String> {
        let input = input.clone();
        self.account_single_rpc(
            move |state| {
                let body = reminders::encode_create_message_reminder(state, &input)
                    .map_err(|error| error.context(crate::NativeRequestNotSubmitted))?;
                let path = Cow::Borrowed(SET_MESSAGE_REMINDER_PATH);
                Ok((SET_MESSAGE_REMINDER_CGI, path, body))
            },
            |_, raw| reminders::decode_create_message_reminder(&raw),
        )
        .await
    }

    /// Remove one reminder by its ID (`setmsgremind`).
    pub async fn remove_message_reminder(&self, id: &str) -> Result<()> {
        let id = id.to_owned();
        self.account_single_rpc(
            move |state| {
                let body = reminders::encode_remove_message_reminder(state, &id)
                    .map_err(|error| error.context(crate::NativeRequestNotSubmitted))?;
                let path = Cow::Borrowed(SET_MESSAGE_REMINDER_PATH);
                Ok((SET_MESSAGE_REMINDER_CGI, path, body))
            },
            |_, raw| reminders::decode_remove_message_reminder(&raw),
        )
        .await
    }

    /// List the reminders that haven't fired yet (`getremind`).
    pub async fn message_reminders(&self) -> Result<Vec<PendingMessageReminder>> {
        self.account_single_rpc(
            move |state| {
                let body = reminders::encode_get_message_reminders(state)
                    .map_err(|error| error.context(crate::NativeRequestNotSubmitted))?;
                let path = Cow::Borrowed(GET_MESSAGE_REMINDERS_PATH);
                Ok((GET_MESSAGE_REMINDERS_CGI, path, body))
            },
            |_, raw| reminders::decode_get_message_reminders(&raw),
        )
        .await
    }
}
