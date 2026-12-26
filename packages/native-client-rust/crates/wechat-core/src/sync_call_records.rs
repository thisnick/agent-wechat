//! Command 5 of type 50: saving a call record as the official client does.
//! What is saved and how is in `call_records.rs`.
use super::*;
use crate::call_records::{self, CallRecordXml};

/// Why a call record leaves no row. The official client drops each of these.
#[derive(Clone, Copy, Debug)]
enum NotSaved {
    /// The content isn't XML, or is neither call-record form.
    UnreadableCallRecord,
    /// The record's invite ID and room ID are both 0.
    CallRecordWithoutCall,
    /// A row with the same server ID is already saved.
    CallRecordAlreadySaved,
    /// A bubble for the same call (invite ID or room ID) was already saved
    /// since this daemon started.
    CallRecordForSavedCall,
}

impl NotSaved {
    const fn as_str(self) -> &'static str {
        match self {
            Self::UnreadableCallRecord => "unreadable_call_record",
            Self::CallRecordWithoutCall => "call_record_without_call",
            Self::CallRecordAlreadySaved => "call_record_already_saved",
            Self::CallRecordForSavedCall => "call_record_for_saved_call",
        }
    }
}

/// The row a call record is saved as.
struct CallRow<'a> {
    /// The server bubble it is saved from, remembered once it is saved.
    bubble: Option<&'a call_records::CallBubble>,
    /// The AddMsg's server ID, or the room ID an expired invitation is saved
    /// under.
    server_id: String,
    created_at: i64,
    content: String,
    video: bool,
    unread: bool,
}

impl Core {
    /// Save a call record, or finish the command without a row when the
    /// client saves nothing for it. A record in a group, which the client
    /// never receives, and a legacy invitation still ringing are skipped as
    /// handled.
    pub(super) fn apply_call_record_command(
        &self,
        step: SyncStep<'_>,
        message: &AddMessage,
    ) -> Result<()> {
        if is_group_chat_id(&message.peer) {
            return Err(message_blocker(message).into());
        }
        let now = chrono::Utc::now().timestamp();
        let parsed = std::str::from_utf8(&message.content)
            .ok()
            .and_then(call_records::parse);
        let row = match &parsed {
            None => return self.call_record_not_saved(step, NotSaved::UnreadableCallRecord),
            Some(CallRecordXml::Bubble(bubble)) => {
                if !bubble.names_call() {
                    return self.call_record_not_saved(step, NotSaved::CallRecordWithoutCall);
                }
                // A bubble is saved under its server ID; one without it is
                // skipped as handled, as every call record was before.
                let Some(sid) = message.server_message_id.as_deref() else {
                    return Err(message_blocker(message).into());
                };
                // A retry of this receipt, which started writing its own row,
                // is finished below, not skipped.
                let retry = self
                    .store
                    .runtime(step.account, &format!("{}:message-started", step.receipt))?
                    .is_some();
                if !retry && self.seen_call_bubble(step.account, bubble)? {
                    return self.call_record_not_saved(step, NotSaved::CallRecordForSavedCall);
                }
                CallRow {
                    bubble: Some(bubble),
                    server_id: sid.to_owned(),
                    created_at: bubble.created_at().unwrap_or(now),
                    content: String::from_utf8(message.content.clone())?,
                    video: bubble.video(),
                    unread: bubble.red_dot && !call_records::unread_suppressed(&message.raw),
                }
            }
            Some(CallRecordXml::LegacyInvite(invite)) => {
                let created_at = i64::from(message.created_at);
                if now.saturating_sub(created_at) < call_records::LEGACY_INVITE_EXPIRY_SECS {
                    // Fresh legacy invites are handled by the call service; keep
                    // them out of settled call-record history until expired.
                    return Err(message_blocker(message).into());
                }
                if invite.room_id == 0 {
                    return self.call_record_not_saved(step, NotSaved::CallRecordWithoutCall);
                }
                CallRow {
                    bubble: None,
                    server_id: invite.room_id.to_string(),
                    created_at,
                    content: call_records::local_record_xml(
                        invite.video(),
                        call_records::NOT_ANSWERED_WORDING,
                        0,
                    ),
                    video: invite.video(),
                    unread: !message.outgoing,
                }
            }
        };
        self.retain_control_raw(step.account, step.command, step.receipt)?;
        self.save_call_record(step, message, &row)?;
        if let Some(bubble) = row.bubble {
            self.seen_call_bubbles
                .lock()
                .map_err(|_| anyhow::anyhow!("call record memory unavailable"))?
                .remember(step.account, bubble);
        }
        Ok(())
    }

    /// Whether a bubble for the same call was already saved since start-up.
    fn seen_call_bubble(&self, account: &str, bubble: &call_records::CallBubble) -> Result<bool> {
        let seen = self
            .seen_call_bubbles
            .lock()
            .map_err(|_| anyhow::anyhow!("call record memory unavailable"))?;
        Ok(seen.seen(account, bubble))
    }

    /// Write the record's row and chat-list update, then announce it.
    fn save_call_record(
        &self,
        step: SyncStep<'_>,
        message: &AddMessage,
        row: &CallRow,
    ) -> Result<()> {
        let SyncStep {
            account,
            receipt,
            origin,
            ..
        } = step;
        let options = self.write_options(account, receipt)?;
        self.ensure_biz_message_database_for_peer(account, receipt, &message.peer)?;
        let (location, keys) = self.profile_location_keys(account)?;
        let own = self.profile_username(account)?;
        let superseded = self.prepare_supersede_unsafe_projection(
            account,
            receipt,
            (&location, &keys, &options),
            &message.peer,
            &row.server_id,
            own.as_deref(),
        )?;
        let phase = format!("{receipt}:message-started");
        let existing = wechat_profile::find_projected_message(
            &location,
            &keys,
            &message.peer,
            &row.server_id,
            &options,
        )?;
        let started = self.store.runtime(account, &phase)?.is_some();
        let source = match existing {
            Some(_) if !started => {
                return self.call_record_not_saved(step, NotSaved::CallRecordAlreadySaved)
            }
            // This receipt wrote the row and stopped before finishing.
            Some(source) => source,
            None => {
                self.store.put_runtime(account, &phase, b"1")?;
                let sort = wechat_profile::choose_message_sort_sequence(
                    &location,
                    &keys,
                    &message.peer,
                    &row.server_id,
                    row.created_at,
                    &options,
                )?;
                wechat_profile::apply_message_projection(
                    &location,
                    &keys,
                    &MessageProjection {
                        peer: message.peer.clone(),
                        sender: message.from.clone(),
                        from: message.from.clone(),
                        to: message.to.clone(),
                        server_message_id: row.server_id.clone(),
                        fields: call_row_fields(row, sort)?,
                        packed_other_fields: vec![],
                    },
                    &options,
                )?
                .source_id
            }
        };
        for name in [&message.from, &message.to] {
            wechat_profile::apply_contact_patch(
                &location,
                &keys,
                &ContactProjection {
                    username: name.clone(),
                    fields: RawFields::new(),
                },
                &options,
            )?;
        }
        wechat_profile::apply_message_session_projection(
            &location,
            &keys,
            &MessageSessionProjection {
                source: source.clone(),
                peer: message.peer.clone(),
                summary: call_records::session_summary(row.video).to_owned(),
                outgoing: message.outgoing,
                unread: row.unread && origin != "profile_import",
                sender: Some(message.from.clone()),
                sender_display: None,
                created_by_this_intent: true,
            },
            &options,
        )?;
        let id = crate::message_id(&source)?;
        if let Some(record) = superseded.as_ref() {
            self.finish_supersede_unsafe_projection(
                account,
                receipt,
                origin,
                record,
                Some(&id),
                message.outgoing,
            )?;
        }
        self.commit_message(step, message, &id)
    }

    /// Finish a call record the client saves nothing for.
    fn call_record_not_saved(&self, step: SyncStep<'_>, reason: NotSaved) -> Result<()> {
        let SyncStep {
            account,
            command,
            receipt,
            origin: _,
        } = step;
        self.retain_control_raw(account, command, receipt)?;
        self.count_sync(crate::SyncWork::ControlObserved {
            projection: crate::ControlProjection::NoLocalEffect,
            classification: reason.as_str(),
        });
        self.store.put_runtime(account, receipt, b"1")
    }
}

/// A call record's columns. The content is compressed like other non-text
/// rows; `source` is empty and stays uncompressed.
fn call_row_fields(row: &CallRow, sort: i64) -> Result<RawFields> {
    let mut fields = RawFields::new();
    for (key, value) in [
        ("local_type", i64::from(call_records::CALL_RECORD_TYPE)),
        ("sort_seq", sort),
        ("create_time", row.created_at),
        ("status", call_records::CALL_RECORD_STATUS),
        ("upload_status", 0),
        ("download_status", 0),
        ("server_seq", 0),
        ("origin_source", call_records::CALL_RECORD_ORIGIN_SOURCE),
        ("WCDB_CT_message_content", 4),
        ("WCDB_CT_source", 0),
    ] {
        fields.insert(key.into(), SqlValue::Integer(value.to_string()));
    }
    fields.insert(
        "message_content".into(),
        wechat_profile::compressed_profile_field(row.content.as_bytes())?,
    );
    fields.insert("source".into(), SqlValue::Text(String::new()));
    fields.insert("compress_content".into(), SqlValue::Text(String::new()));
    Ok(fields)
}
