//! Announcing a saved message and settling the command that saved it.
//! When nothing else has to happen between them, the `message.committed`
//! event and the command's receipt are written in one transaction (#979),
//! so a receipt never exists without its event.
use super::*;

use crate::{MessageChange, MessageCommittedEvent, MessageDirection, MessageUpdatedEvent};

/// The data of a saved message's `message.committed` event.
fn committed(id: &str, message: &AddMessage, origin: &str) -> MessageCommittedEvent {
    MessageCommittedEvent {
        direction: MessageDirection::of(message.outgoing),
        message_id: id.to_owned(),
        origin: origin.to_owned(),
        thread_id: message.peer.clone(),
    }
}

/// The data of a saved message's `message.updated` event.
fn updated(
    id: &str,
    message: &AddMessage,
    origin: &str,
    change: Option<MessageChange>,
) -> MessageUpdatedEvent {
    MessageUpdatedEvent {
        change,
        direction: MessageDirection::of(message.outgoing),
        message_id: id.to_owned(),
        origin: origin.to_owned(),
        thread_id: message.peer.clone(),
    }
}

/// How an upload notice changed, announced by `announce_change`.
#[derive(Clone, Copy, Debug)]
pub(super) enum UploadChange {
    /// The notice became the file it announced.
    Completed,
    /// The notice was deleted.
    Removed,
}

impl UploadChange {
    /// The `change` the event reports.
    fn change(self) -> MessageChange {
        match self {
            Self::Completed => MessageChange::FileUploadCompleted,
            Self::Removed => MessageChange::FileUploadRemoved,
        }
    }

    /// The event's once-only key for this change of message `id`.
    fn key(self, id: &str) -> String {
        match self {
            Self::Completed => format!("upload-completed:{id}"),
            Self::Removed => format!("upload-removed:{id}"),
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
        let data = committed(id, message, step.origin);
        let (account, receipt) = (step.account, step.receipt);
        let store = &self.store;
        store.append_event_once_and_put(account, &key, &data, receipt, b"1")?;
        Ok(())
    }

    /// Announces that a saved message changed and writes the command's
    /// receipt, in one transaction.
    pub(super) fn announce_change(
        &self,
        step: SyncStep<'_>,
        message: &AddMessage,
        id: &str,
        change: UploadChange,
    ) -> Result<()> {
        let data = updated(id, message, step.origin, Some(change.change()));
        let key = change.key(id);
        let (account, receipt) = (step.account, step.receipt);
        self.store
            .append_event_once_and_put(account, &key, &data, receipt, b"1")?;
        Ok(())
    }

    /// Announces that a message changed, once, without writing the
    /// command's receipt; the command goes on to save another message.
    pub(super) fn announce_change_once(
        &self,
        step: SyncStep<'_>,
        message: &AddMessage,
        id: &str,
        change: UploadChange,
    ) -> Result<()> {
        let data = updated(id, message, step.origin, Some(change.change()));
        let key = change.key(id);
        self.store.append_event_once(step.account, &key, &data)?;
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
            let key = format!("message:{id}");
            let data = committed(id, message, origin);
            self.store.append_event_once(account, &key, &data)?;
            if voice_updated {
                let version = crate::media::digest(&message.content);
                let key = format!("voice-updated:{id}:{version}");
                // A streaming note can be updated before it ends, or ended by
                // a cancel; only a complete one is announced as finished.
                let change = voice_finished(&message.content, &message.peer)
                    .then_some(MessageChange::VoiceNoteFinished);
                let data = updated(id, message, origin, change);
                self.store.append_event_once(account, &key, &data)?;
            }
        }
        if let Some(payment) = payment {
            let own = &state.own_username;
            self.record_payment_message(account, message, sender, payment, own, receipt, origin)?;
        }
        self.store.put_runtime(account, receipt, b"1")
    }
}

/// Whether an incoming voice note is complete: neither still being recorded
/// (`endflag` 0) nor cancelled.
fn voice_finished(content: &[u8], peer: &str) -> bool {
    std::str::from_utf8(content)
        .ok()
        .and_then(|text| crate::media::voice::parse_voice_xml(text, Some(peer)))
        .is_some_and(|voice| voice.end_flag != Some(0) && voice.cancel_flag != Some(1))
}

#[cfg(test)]
mod tests {
    use super::voice_finished;

    #[test]
    fn only_a_complete_voice_note_is_finished() {
        let note =
            |attrs: &str| format!("<msg><voicemsg voiceformat='4' length='6000' {attrs}/></msg>");
        // A later chunk of a note still being recorded, and a cancelled one,
        // update the row but have not finished.
        assert!(!voice_finished(note("endflag='0'").as_bytes(), "peer"));
        assert!(!voice_finished(
            note("endflag='1' cancelflag='1'").as_bytes(),
            "peer"
        ));
        assert!(voice_finished(note("endflag='1'").as_bytes(), "peer"));
        assert!(voice_finished(note("").as_bytes(), "peer"));
        assert!(!voice_finished(b"not a voice note", "peer"));
    }
}
