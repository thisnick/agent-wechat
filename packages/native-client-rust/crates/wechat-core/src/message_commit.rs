//! Announcing a saved message and settling the command that saved it.
//! When nothing else has to happen between them, the `message.committed`
//! event and the command's receipt are written in one transaction (#979),
//! so a receipt never exists without its event.
use super::*;

/// The data of a saved message's `message.committed` and `message.updated`
/// events.
fn event_data(id: &str, message: &AddMessage, origin: &str) -> Value {
    let direction = if message.outgoing {
        "outgoing"
    } else {
        "incoming"
    };
    json!({"messageId":id,"threadId":message.peer,"origin":origin,"direction":direction})
}

/// Why a saved message changed, sent as `change` in its `message.updated` event.
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum MessageChange {
    /// An upload notice became the file it announced; the message ID stays.
    FileUploadCompleted,
    /// An upload notice was deleted because its file was already saved or was
    /// recalled first. The message no longer exists.
    FileUploadRemoved,
}

impl MessageChange {
    /// The event's once-only key for this change of one message.
    fn event_key(self, id: &str) -> String {
        match self {
            Self::FileUploadCompleted => format!("upload-completed:{id}"),
            Self::FileUploadRemoved => format!("upload-removed:{id}"),
        }
    }
}

/// How `settle_message` announces a saved message.
pub(super) struct Announcement<'a> {
    pub(super) id: &'a str,
    /// `message.committed` waits for later work: a big XML expansion or the
    /// end of a streaming voice message.
    pub(super) deferred: bool,
    /// A streaming voice message's update is announced as well.
    pub(super) voice_updated: bool,
}

impl Core {
    /// Announces the message once and writes the command's receipt, in one
    /// transaction.
    pub(super) fn commit_message(
        &self,
        step: SyncStep<'_>,
        message: &AddMessage,
        id: &str,
    ) -> Result<()> {
        let key = format!("message:{id}");
        let data = event_data(id, message, step.origin);
        let kind = "message.committed";
        let (account, receipt) = (step.account, step.receipt);
        let store = &self.store;
        store.append_event_once_and_put(account, &key, kind, &data, receipt, b"1")?;
        Ok(())
    }

    /// Announces that a saved message changed and writes the command's
    /// receipt, in one transaction.
    pub(super) fn announce_change(
        &self,
        step: SyncStep<'_>,
        message: &AddMessage,
        id: &str,
        change: MessageChange,
    ) -> Result<()> {
        let mut data = event_data(id, message, step.origin);
        data["change"] = serde_json::to_value(change)?;
        let key = change.event_key(id);
        let (account, receipt) = (step.account, step.receipt);
        self.store.append_event_once_and_put(
            account,
            &key,
            "message.updated",
            &data,
            receipt,
            b"1",
        )?;
        Ok(())
    }

    /// Announces that a message changed, once, without writing the
    /// command's receipt; the command goes on to save another message.
    pub(super) fn announce_change_once(
        &self,
        step: SyncStep<'_>,
        message: &AddMessage,
        id: &str,
        change: MessageChange,
    ) -> Result<()> {
        let mut data = event_data(id, message, step.origin);
        data["change"] = serde_json::to_value(change)?;
        let key = change.event_key(id);
        self.store
            .append_event_once(step.account, &key, "message.updated", &data)?;
        Ok(())
    }

    /// Announces a saved message, records the payment it carries and writes
    /// the command's receipt last.
    pub(super) fn announce_and_settle(
        &self,
        step: SyncStep<'_>,
        incoming: MessageStep<'_>,
        announcement: Announcement<'_>,
    ) -> Result<()> {
        let SyncStep {
            account,
            receipt,
            origin,
            ..
        } = step;
        let MessageStep {
            message,
            sender,
            body,
            state,
            ..
        } = incoming;
        let Announcement {
            id,
            deferred,
            voice_updated,
        } = announcement;
        let payment = Self::payment_in(message, body);
        if !deferred && !voice_updated && payment.is_none() {
            return self.commit_message(step, message, id);
        }
        // Otherwise each write keeps its own transaction, in this order: the
        // events, the payment record with its own events, then the receipt.
        if !deferred {
            let data = event_data(id, message, origin);
            let key = format!("message:{id}");
            self.store
                .append_event_once(account, &key, "message.committed", &data)?;
            if voice_updated {
                let version = crate::media::digest(&message.content);
                let key = format!("voice-updated:{id}:{version}");
                self.store
                    .append_event_once(account, &key, "message.updated", &data)?;
            }
        }
        if let Some(payment) = payment {
            let own = &state.own_username;
            self.record_payment_message(account, message, sender, payment, own, receipt, origin)?;
        }
        self.store.put_runtime(account, receipt, b"1")
    }
}
