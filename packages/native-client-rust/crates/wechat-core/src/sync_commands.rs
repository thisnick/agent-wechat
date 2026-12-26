//! The steps of applying one sync command to the official profile and the
//! sidecar. `apply_sync_command_once` in `sync_projection.rs` chooses the
//! steps; each one keeps the reads, writes, events and receipts in the order
//! the official client's handling requires.
use super::*;
use crate::media::voice::VoiceXmlMeta;
use wechat_profile::{KeyFile, ProfileLocation, SourceMessageId, WriteOptions};
use wechat_protocol::ContactRecord;
use wechat_store::RecallMarker;

#[path = "sync_call_records.rs"]
mod call_records;
#[path = "chatroom_deletion.rs"]
mod chatroom_deletion;
#[path = "sync_media_groups.rs"]
mod media_groups;
#[path = "message_commit.rs"]
mod message_commit;
#[path = "sync_message_security.rs"]
mod message_security;
pub(crate) use message_security::WaitingMessageSecurity;
#[path = "sync_own_profile.rs"]
mod own_profile;
#[path = "sync_upload_notices.rs"]
mod upload_reconcile;

/// The command being applied, its receipt and where it came from.
#[derive(Clone, Copy)]
pub(super) struct SyncStep<'a> {
    pub(super) account: &'a str,
    pub(super) command: &'a SyncCommand,
    pub(super) receipt: &'a str,
    pub(super) origin: &'a str,
}

/// The official profile a command is written to, under this receipt's intent.
#[derive(Clone, Copy)]
pub(super) struct ProfileTarget<'a> {
    pub(super) location: &'a ProfileLocation,
    pub(super) keys: &'a KeyFile,
    pub(super) options: &'a WriteOptions,
}

/// A message command's decoded parts.
#[derive(Clone, Copy)]
struct MessageStep<'a> {
    message: &'a AddMessage,
    sender: &'a str,
    body: &'a [u8],
    sid: &'a str,
    voice: &'a Option<VoiceXmlMeta>,
    state: &'a AccountState,
    /// The group of photos and videos the message is a member of.
    group: Option<&'a wechat_profile::MediaGroup>,
    /// The original wire creation time before media-group normalization.
    wire_created_at: i64,
}

/// What the message's saved row has to match, and this receipt's
/// voice-update phase.
#[derive(Clone, Copy)]
struct ExpectedRow<'a> {
    local_type: &'a str,
    big_xml: bool,
    voice_phase: &'a str,
    voice_updated_by_intent: bool,
}

/// How an incoming message relates to the row the profile already holds.
#[derive(Default)]
struct ExistingRow {
    already_expanded: bool,
    voice_stream_updated: bool,
    already_finalized_voice: bool,
}

/// The message's row in the profile, found or just written.
struct StoredRow {
    source: SourceMessageId,
    created_by_intent: bool,
    incoming_big_xml: bool,
    existing: ExistingRow,
}

impl Core {
    /// Announce an accepted local send once (with any safety check that arrived
    /// before the row) and record its projection receipt.
    pub(super) fn announce_local_send(
        &self,
        account: &str,
        destination: &str,
        server_id: &str,
        source: &SourceMessageId,
        receipt: &str,
    ) -> Result<()> {
        self.apply_waiting_security(account, destination, server_id, source, receipt)?;
        let id = crate::message_id(source)?;
        let event = crate::MessageCommittedEvent {
            direction: crate::MessageDirection::Outgoing,
            message_id: id.clone(),
            origin: "local_send".into(),
            thread_id: destination.to_owned(),
        };
        self.store
            .append_event_once(account, &format!("message:{id}"), &event)?;
        self.store.put_runtime(account, receipt, b"1")?;
        Ok(())
    }

    /// Command 4: a contact was deleted.
    pub(super) fn apply_contact_deletion(&self, step: SyncStep<'_>) -> Result<()> {
        let SyncStep {
            account,
            command,
            receipt,
            origin,
        } = step;
        // Official Linux DelContact handling leaves missing rows untouched,
        // marks active `@chatroom` rows as left (no-op if already left), and
        // clears membership/category on ordinary existing contacts.
        self.account_state(account)?;
        let username = wechat_protocol::contact_fields::decode_deleted_contact(&command.payload)?;
        let applied = if username.ends_with("@chatroom") {
            self.apply_received_chatroom_removal(step, &username)?
        } else {
            self.apply_received_contact_removal(account, &username, receipt, origin)?
        };
        if applied {
            return Ok(());
        }
        if !contact_absent(&self.profile_reader(account)?, &username)? {
            let mut blocked = command_blocker(command);
            blocked.reason = "unsupported_existing_contact_deletion";
            return Err(blocked.into());
        }
        self.retain_control_raw(account, command, receipt)?;
        self.count_sync(crate::SyncWork::ControlObserved {
            projection: crate::ControlProjection::NoChange,
            classification: "delete_contact_absent",
        });
        self.store.put_runtime(account, receipt, b"1")?;
        Ok(())
    }

    /// Command 5: apply the control forms of a message command. Returns the
    /// message when it is to be saved as a message row, or `None` when the
    /// command is finished.
    pub(super) fn apply_message_controls(
        &self,
        step: SyncStep<'_>,
        state: &AccountState,
    ) -> Result<Option<AddMessage>> {
        let SyncStep {
            account,
            command,
            receipt,
            origin,
        } = step;
        let mut message =
            wechat_protocol::wire::decode_add_message(&command.payload, &state.own_username)?;
        if self.apply_received_friend(account, &message, receipt)? {
            return Ok(None);
        }
        if crate::sticker_control::supported_sticker_control(&message, &state.own_username) {
            // Acknowledged now; the reconciliation job scheduled after
            // each sync reads the retained marker and refreshes stickers
            // in the background instead of holding this batch.
            self.retain_control_raw(account, command, receipt)?;
            self.retain_sticker_refresh(account, receipt)?;
            self.store.put_runtime(account, receipt, b"1")?;
            return Ok(None);
        }
        if let Some(recall) = crate::recalls::incoming_recall(&message, &state.own_username)? {
            self.retain_control_raw(account, command, receipt)?;
            self.apply_confirmed_recall_with_notice(
                account,
                &recall.thread,
                &recall.server,
                recall.recalled_at,
                recall.replacement_text.as_deref(),
                origin,
                receipt,
            )?;
            self.redirect_upload_recall(step, &recall)?;
            self.store.put_runtime(account, receipt, b"1")?;
            return Ok(None);
        }
        // A pat becomes a client-built 49/62 row; the sysmsg itself isn't stored.
        if let Some(pat) = crate::pats::incoming_pat(&message, &state.own_username) {
            self.retain_control_raw(account, command, receipt)?;
            self.apply_incoming_pat(account, receipt, origin, &message, &pat)?;
            return Ok(None);
        }
        if self.apply_remote_read_controls(step, state, &message)? {
            return Ok(None);
        }
        if let Some(control) = crate::runtime::status_control::parse_no_local_effect_status(
            &message,
            &state.own_username,
        ) {
            self.retain_control_raw(account, command, receipt)?;
            self.count_sync(crate::SyncWork::ControlObserved {
                projection: crate::ControlProjection::NoLocalEffect,
                classification: control.classification(),
            });
            self.store.put_runtime(account, receipt, b"1")?;
            return Ok(None);
        }
        if let Some(control) = crate::runtime::system_control::parse_no_local_effect_system(
            &message,
            &state.own_username,
        ) {
            self.retain_control_raw(account, command, receipt)?;
            self.count_sync(crate::SyncWork::ControlObserved {
                projection: crate::ControlProjection::NoLocalEffect,
                classification: control.classification(),
            });
            self.store.put_runtime(account, receipt, b"1")?;
            return Ok(None);
        }
        if let Some(control) = crate::payments::parse_control(&message) {
            self.retain_control_raw(account, command, receipt)?;
            match self.apply_payment_control(
                account,
                &message,
                control,
                &state.own_username,
                receipt,
                origin,
            )? {
                crate::payments::PaymentOutcome::Done => {
                    self.store.put_runtime(account, receipt, b"1")?;
                    return Ok(None);
                }
                crate::payments::PaymentOutcome::Notice(content) => {
                    // Saved below like a system notice, under the control's
                    // own message identity.
                    message.message_type = 10000;
                    message.content = content.into_bytes();
                }
                crate::payments::PaymentOutcome::Unsupported => {}
            }
        }
        if let Some(control) = message_security::incoming(&message) {
            self.apply_message_security(step, &control, &state.own_username)?;
            return Ok(None);
        }
        let pin_notice = crate::group_pin_notices::incoming(&message);
        let pinned = pin_notice.is_some();
        if let Some(notice) = pin_notice.or_else(|| crate::template_notices::incoming(&message)) {
            self.retain_control_raw(account, command, receipt)?;
            if pinned {
                // WeChat doesn't say which pin changed, so the group's pins
                // are fetched again.
                self.queue_group_detail_refresh(account, &message.peer, receipt, origin)?;
            }
            if let (Some(sid), Some(_)) = (
                message.server_message_id.as_deref(),
                message.server_sequence,
            ) {
                self.clear_unsafe_projection_for_sync_lookup(
                    account,
                    receipt,
                    &message.peer,
                    sid,
                    None,
                )?;
            }
            if self.notice_already_saved(account, &message, receipt)? {
                self.store.put_runtime(account, receipt, b"1")?;
                return Ok(None);
            }
            // Saved below like a system notice, under the control's own message
            // identity. One without an identity can't be saved, so it is
            // skipped below like an unsupported control.
            if message.server_message_id.is_some() && message.server_sequence.is_some() {
                message.message_type = crate::system_notices::STORED_TYPE;
                message.content = notice.into_bytes();
            }
        }
        if message.message_type == crate::call_records::CALL_RECORD_TYPE {
            self.apply_call_record_command(step, &message)?;
            return Ok(None);
        }
        if ![1, 3, 34, 42, 43, 47, 48, 49, 66, 67, 10000].contains(&message.message_type) {
            // Skipped as handled; see `SKIPPED_BLOCKERS`.
            return Err(message_blocker(&message).into());
        }
        Ok(Some(message))
    }

    /// Thread-read, unread-mark, session-entry and session-exit controls. Returns whether
    /// the command is finished.
    fn apply_remote_read_controls(
        &self,
        step: SyncStep<'_>,
        state: &AccountState,
        message: &AddMessage,
    ) -> Result<bool> {
        let SyncStep {
            account,
            command,
            receipt,
            origin,
        } = step;
        if let Some(unread) =
            crate::runtime::read_control::parse_remote_thread_unread(message, &state.own_username)
        {
            self.retain_control_raw(account, command, receipt)?;
            self.apply_remote_thread_unread(account, &unread.thread, receipt, origin)?;
            return Ok(true);
        }
        if let Some(read) =
            crate::runtime::read_control::parse_remote_thread_read(message, &state.own_username)
        {
            let options = self.write_options(account, receipt)?;
            let (location, keys) = self.profile_location_keys(account)?;
            self.retain_control_raw(account, command, receipt)?;
            self.supersede_remote_marks(account, &read.thread)?;
            let projection = wechat_profile::mark_read_thread(
                &location,
                &keys,
                &read.thread,
                read.through_time,
                &options,
            )?;
            self.store.append_event_once(
                account,
                &format!("remote-thread-read:{receipt}"),
                &wechat_store::ThreadReadStateEvent {
                    complete_control: None,
                    message_ids: None,
                    origin: Some("remote_read".into()),
                    projection: Some(Some(crate::read_effect(&projection))),
                    read_scope: Some("thread".into()),
                    through_time: Some(read.through_time),
                    thread_id: read.thread.clone(),
                    version: None,
                },
            )?;
            self.store.put_runtime(account, receipt, b"1")?;
            return Ok(true);
        }
        if let Some(read) = crate::runtime::read_control::parse_remote_moment_notices_read(
            message,
            &state.own_username,
        ) {
            self.retain_control_raw(account, command, receipt)?;
            if !self.apply_remote_moment_notices_read(account, &read, receipt)? {
                return Err(message_blocker(message).into());
            }
            return Ok(true);
        }
        if let Some(read) = crate::runtime::read_control::parse_remote_moment_feed_read(
            message,
            &state.own_username,
        ) {
            self.retain_control_raw(account, command, receipt)?;
            if !self.apply_remote_moment_feed_read(account, &read, receipt)? {
                return Err(message_blocker(message).into());
            }
            return Ok(true);
        }
        if let Some(read) = crate::runtime::read_control::parse_remote_thread_entry_read(
            message,
            &state.own_username,
        ) {
            self.retain_control_raw(account, command, receipt)?;
            self.apply_partial_thread_read(
                account,
                &read,
                receipt,
                crate::runtime::read_control::PartialThreadRead::Entry,
            )?;
            // Linux 4.1.13.26: the entry worker returns for its built-in
            // exclusions before doing anything, and for a group or a peer
            // the shipped classifier leaves unclassified it only clears
            // unread through the notification time. Classified peers can
            // create a session row, and `notifymessage`-style aggregates
            // and hidden sessions get an unread clear this writer skips,
            // so those stay blocked.
            if let Some(classification) = self.entry_read_completes(account, &read, receipt)? {
                self.count_sync(crate::SyncWork::ControlObserved {
                    projection: crate::ControlProjection::NoFurtherEffect,
                    classification,
                });
                self.store.put_runtime(account, receipt, b"1")?;
                return Ok(true);
            }
        }
        if let Some(read) = crate::runtime::read_control::parse_remote_thread_exit_read(
            message,
            &state.own_username,
        ) {
            self.retain_control_raw(account, command, receipt)?;
            self.apply_partial_thread_read(
                account,
                &read,
                receipt,
                crate::runtime::read_control::PartialThreadRead::Exit,
            )?;
            // Session exit has additional observer and auto-dismiss
            // behavior. Retain the full command as blocked below, even
            // after its independently journaled unread component is done.
        }
        Ok(false)
    }

    /// Commands 2 and 17: a contact or group record. Linux rebuilds the
    /// contact's whole row from it (see `contact_record`).
    pub(super) fn apply_contact_command(
        &self,
        step: SyncStep<'_>,
        target: ProfileTarget<'_>,
    ) -> Result<()> {
        let SyncStep {
            account,
            command,
            receipt,
            origin,
        } = step;
        let contact = wechat_protocol::wire::decode_contact_record(&command.payload)?;
        let fields_applied = format!("contact-fields:{receipt}");
        if self.store.runtime(account, &fields_applied)?.is_none() {
            // Read the record before marking anything uncertain, so a record
            // this build can't read is skipped without touching the
            // contact's state.
            let controls_readable =
                wechat_protocol::contact_fields::contact_field_controls(&contact.raw).is_ok();
            let projection = if controls_readable {
                match self.contact_projection_or_skip(step, target, &contact)? {
                    Some(projection) => Some(projection),
                    None => return Ok(()),
                }
            } else {
                None
            };
            self.invalidate_contact_pinning(account, &contact, receipt)?;
            if self.contact_pin_superseded(account, &contact, receipt)? {
                // A newer revision of this contact exists, so this
                // record's values may be stale. Don't apply them or hold
                // the batch: acknowledge it and look the contact up in
                // the background for its current state.
                return self.acknowledge_contact_with_lookup(
                    account,
                    command,
                    receipt,
                    origin,
                    &contact.username,
                    "contact_pin_projection_superseded",
                );
            }
            self.invalidate_contact_privacy(account, &contact, receipt)?;
            self.invalidate_contact_notifications(account, &contact, receipt)?;
            let Some(projection) = projection else {
                // Field controls this build can't read leave it unknown
                // which saved values the record keeps, so none of it is
                // applied. Its uncertain state stays marked above; a
                // lookup supplies the contact's current values in the
                // background instead of holding the batch. A group still
                // gets its refresh.
                if contact.username.ends_with("@chatroom") {
                    self.queue_incoming_group(account, &contact, receipt, origin)?;
                }
                return self.acknowledge_contact_with_lookup(
                    account,
                    command,
                    receipt,
                    origin,
                    &contact.username,
                    "contact_update_control_unreadable",
                );
            };
            self.apply_contact_fields(step, target, &contact, &projection, &fields_applied)?;
        }
        // A queued group refresh writes the group's details by itself
        // when it succeeds (`refresh_incoming_groups`); this command
        // doesn't wait for it, and a refresh that gave up doesn't hold it.
        if contact.username.ends_with("@chatroom") {
            self.queue_incoming_group(account, &contact, receipt, origin)?;
        }
        self.store.put_runtime(account, receipt, b"1")?;
        Ok(())
    }

    /// The row a record gives. A record the official parser couldn't read
    /// either (a malformed nested message) is skipped as handled instead,
    /// with its raw bytes kept, so the batch isn't held; a group still gets
    /// its refresh. Returns `None` then, which finishes the command.
    fn contact_projection_or_skip(
        &self,
        step: SyncStep<'_>,
        target: ProfileTarget<'_>,
        contact: &ContactRecord,
    ) -> Result<Option<wechat_profile::ContactRecordProjection>> {
        let SyncStep {
            account,
            command,
            receipt,
            origin,
        } = step;
        match self.contact_record_projection(
            account,
            (target.location, target.keys, target.options),
            contact,
            crate::runtime::contact_record::RecordPath::Contacts,
        ) {
            Ok(projection) => Ok(Some(projection)),
            Err(error) if codes::INVALID_CONTACT_RECORD.is_in(&error) => {
                if contact.username.ends_with("@chatroom") {
                    self.queue_incoming_group(account, contact, receipt, origin)?;
                }
                let mut blocked = command_blocker(command);
                blocked.classification = "contact_update";
                blocked.reason = "contact_record_unreadable";
                self.skip_unsupported_command(account, command, receipt, origin, &blocked)?;
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    /// Replace a contact's row with a record's, after applying the pin
    /// change it makes, then settle its uncertain state and announce it.
    fn apply_contact_fields(
        &self,
        step: SyncStep<'_>,
        target: ProfileTarget<'_>,
        contact: &ContactRecord,
        projection: &wechat_profile::ContactRecordProjection,
        fields_applied: &str,
    ) -> Result<()> {
        let SyncStep {
            account,
            receipt,
            origin,
            ..
        } = step;
        let ProfileTarget {
            location,
            keys,
            options,
        } = target;
        let flag = crate::runtime::contact_record::written_flag(projection);
        // Inspect the saved flag and update the chat's ordering before the
        // row's replacement can erase evidence that pin state transitioned.
        let pin = flag.map(|flag| flag & 0x800 != 0);
        let pin_applied = format!("contact-pin:{receipt}");
        let pin_phase = self.store.runtime(account, &pin_applied)?;
        let mut pin_changed = pin.is_some() && pin_phase.as_deref() == Some(b"changed");
        if let (Some(pinned), None) = (pin, pin_phase) {
            if let Some(projection) = wechat_profile::apply_contact_pin_patch(
                location,
                keys,
                &contact.username,
                pinned,
                false,
                self.contact_pin_time(account, receipt, None)?,
                options,
            )? {
                pin_changed = projection.changed;
                self.store.put_runtime(
                    account,
                    &pin_applied,
                    if pin_changed {
                        b"changed"
                    } else {
                        b"unchanged"
                    },
                )?;
            }
        }
        self.save_contact_record(account, (location, keys, options), contact, projection)?;
        self.settle_contact_privacy_projection(account, &contact.username, receipt)?;
        if let Some(flag) = flag {
            self.settle_contact_relationship(account, &contact.username, flag & 1 != 0, receipt)?;
        }
        self.settle_contact_notifications(account, &contact.username, receipt)?;
        self.settle_contact_pinning(account, &contact.username, receipt)?;
        if pin_changed {
            self.store.append_event_once(
                account,
                &format!("contact-pin-event:{receipt}"),
                &crate::ThreadUpdatedEvent {
                    origin: Some(origin.to_owned()),
                    pinned: pin,
                    source: Some("remote_sync".into()),
                    ..crate::ThreadUpdatedEvent::of(&contact.username)
                },
            )?;
        }
        if contact.username.ends_with("@chatroom") {
            // Explicit native contact metadata establishes catalog presence.
            // Missing owner/roster fields remain NULL/preserved; a group seen
            // only in an AddMsg does not create this catalog row.
            wechat_profile::apply_group_patch(
                location,
                keys,
                &wechat_profile::GroupProjection {
                    username: contact.username.clone(),
                    fields: RawFields::new(),
                    detail_fields: None,
                    members: vec![],
                    complete_roster: false,
                },
                options,
            )?;
        }
        self.store.append_event_once(
            account,
            &format!("contact:{receipt}"),
            &crate::ContactUpdatedEvent {
                origin: Some(origin.to_owned()),
                source: Some(crate::ContactChangeSource::RemoteSync),
                ..crate::ContactUpdatedEvent::of(&contact.username)
            },
        )?;
        if contact.username.ends_with("@chatroom") {
            self.mark_group_revision(account, &contact.username, receipt)?;
            self.store.append_event_once(
                account,
                &format!("group-fields:{receipt}"),
                &crate::GroupUpdatedEvent {
                    origin: Some(origin.to_owned()),
                    ..crate::GroupUpdatedEvent::of(
                        &contact.username,
                        "remote_sync",
                        wechat_store::ProfileProjection::Partial,
                    )
                },
            )?;
        }
        self.store.put_runtime(account, fields_applied, b"1")?;
        Ok(())
    }

    /// Prepare unsafe-projection replacement before an incoming message writes or checks
    /// existing profile rows.
    fn prepare_message_unsafe_supersede(
        &self,
        step: SyncStep<'_>,
        target: ProfileTarget<'_>,
        message: &AddMessage,
        sid: &str,
        has_recall: bool,
        own_username: &str,
    ) -> Result<Option<crate::runtime::unsafe_projections::UnsafeProjectionRecord>> {
        if message.content.len() <= 4 * 1024 * 1024
            && (has_recall || message.server_sequence.is_some())
        {
            self.prepare_supersede_unsafe_projection(
                step.account,
                step.receipt,
                (target.location, target.keys, target.options),
                &message.peer,
                sid,
                Some(own_username),
            )
        } else {
            Ok(None)
        }
    }

    /// Apply a recall marker directly when the message is already stored in the profile.
    fn finish_recalled_existing_message(
        &self,
        step: SyncStep<'_>,
        target: ProfileTarget<'_>,
        message: &AddMessage,
        sid: &str,
        recall: Option<&RecallMarker>,
        superseded: Option<&crate::runtime::unsafe_projections::UnsafeProjectionRecord>,
    ) -> Result<bool> {
        let Some(marker) = recall.filter(|marker| !marker.awaits_sync_command()) else {
            return Ok(false);
        };
        let Some(existing_id) = wechat_profile::find_projected_message(
            target.location,
            target.keys,
            &message.peer,
            sid,
            target.options,
        )?
        else {
            return Ok(false);
        };
        self.project_recall_marker(step.account, marker, step.receipt)?;
        if let Some(record) = superseded {
            let id = crate::message_id(&existing_id)?;
            self.finish_supersede_unsafe_projection(
                step.account,
                step.receipt,
                step.origin,
                record,
                Some(&id),
                message.outgoing,
            )?;
        }
        self.store.put_runtime(step.account, step.receipt, b"1")?;
        Ok(true)
    }

    /// Command 5: save a message row and everything that follows from it.
    pub(super) fn apply_message_command(
        &self,
        step: SyncStep<'_>,
        target: ProfileTarget<'_>,
        state: &AccountState,
        mut message: AddMessage,
        download_media: bool,
    ) -> Result<()> {
        let SyncStep { account, .. } = step;
        let ProfileTarget {
            location,
            keys,
            options,
        } = target;
        let (sender, body_offset) = {
            let (sender, body) = envelope(&message)?;
            (sender, message.content.len() - body.len())
        };
        if !sender.is_empty() {
            identity(&sender)?;
        }
        let sid = message
            .server_message_id
            .as_deref()
            .context(codes::MISSING_MESSAGE_SERVER_IDENTITY)?;
        let recall = self.store.recall_marker(account, &message.peer, sid)?;
        let superseded = self.prepare_message_unsafe_supersede(
            step,
            target,
            &message,
            sid,
            recall.is_some(),
            &state.own_username,
        )?;
        if self.finish_recalled_existing_message(
            step,
            target,
            &message,
            sid,
            recall.as_ref(),
            superseded.as_ref(),
        )? {
            return Ok(());
        }
        let incoming_voice = if message.message_type == 34 {
            std::str::from_utf8(&message.content)
                .ok()
                .and_then(|text| crate::media::voice::parse_voice_xml(text, Some(&message.peer)))
        } else {
            None
        };
        let wire_created_at = i64::from(message.created_at);
        let upload_step = MessageStep {
            message: &message,
            sender: &sender,
            body: &message.content[body_offset..],
            sid,
            voice: &incoming_voice,
            state,
            group: None,
            wire_created_at,
        };
        if let upload_reconcile::UploadStep::Finished = self.reconcile_upload(
            step,
            target,
            upload_step,
            recall.is_some(),
            download_media,
            superseded.as_ref(),
        )? {
            return Ok(());
        }
        // Validate identities, size and sequence before mutating MessageGroupTimeInfo.
        if message.content.len() > 4 * 1024 * 1024 {
            bail!(codes::MESSAGE_CONTENT_TOO_LARGE);
        }
        if message.server_sequence.is_none() {
            bail!(codes::MISSING_VERIFIED_MESSAGE_SEQUENCE);
        }
        for name in [&message.peer, &message.from, &message.to] {
            identity(name)?;
        }
        if !sender.is_empty() {
            identity(&sender)?;
        }
        let member = self.place_group_member(step, target, &mut message, &sender, state)?;
        let body = &message.content[body_offset..];
        let sid = message
            .server_message_id
            .as_deref()
            .context(codes::MISSING_MESSAGE_SERVER_IDENTITY)?;
        let incoming = MessageStep {
            message: &message,
            sender: &sender,
            body,
            sid,
            voice: &incoming_voice,
            state,
            group: member.as_ref().map(|member| &member.group),
            wire_created_at,
        };
        let planned_sort = if let Some(member) = &member {
            member.placement.sort_seq
        } else if let Some(sort) = self.plan_message_sort(step, target, incoming)? {
            sort
        } else {
            return Ok(());
        };
        let (stored_fields, summary) = fields(&message, body, planned_sort)?;
        // Minimal cached identities do not manufacture friendship flags, owner,
        // nickname, membership or a contact/group catalog entry from remote names.
        for name in [&message.peer, &message.from, &message.to] {
            wechat_profile::apply_contact_patch(
                location,
                keys,
                &ContactProjection {
                    username: name.clone(),
                    fields: RawFields::new(),
                },
                options,
            )?;
        }
        if !sender.is_empty() {
            wechat_profile::apply_contact_patch(
                location,
                keys,
                &ContactProjection {
                    username: sender.clone(),
                    fields: RawFields::new(),
                },
                options,
            )?;
        }
        let row = self.store_message_row(step, target, incoming, stored_fields)?;
        if let Some(marker) = recall.as_ref() {
            self.discard_waiting_security(account, &message.peer, sid);
            return self.commit_recalled_message(
                step,
                target,
                &message,
                marker,
                &row,
                superseded.as_ref(),
            );
        }
        self.apply_waiting_security(account, &message.peer, sid, &row.source, step.receipt)?;
        self.settle_message(
            step,
            target,
            incoming,
            row,
            summary,
            download_media,
            superseded.as_ref(),
        )
    }

    /// Choose the message's sort sequence. Returns `None` when the profile
    /// already holds the message in another form and the command was skipped.
    fn plan_message_sort(
        &self,
        step: SyncStep<'_>,
        target: ProfileTarget<'_>,
        incoming: MessageStep<'_>,
    ) -> Result<Option<i64>> {
        let SyncStep {
            account,
            command,
            receipt,
            origin,
        } = step;
        let ProfileTarget {
            location,
            keys,
            options,
        } = target;
        let MessageStep {
            message,
            sender,
            sid,
            voice: incoming_voice,
            state,
            ..
        } = incoming;
        let planned_sort = match wechat_profile::choose_message_sort_sequence(
            location,
            keys,
            &message.peer,
            sid,
            message.created_at as i64,
            options,
        ) {
            Ok(sort) => sort,
            // The profile already holds this server message, saved with a
            // different time. Allow streaming voice updates (endflag=0 -> 1)
            // and their crash-recovery or duplicate replays through; otherwise
            // finish without holding the batch while keeping its raw bytes.
            Err(wechat_profile::ProfileError::InvalidMetadata) => {
                let Some(existing_id) = wechat_profile::find_projected_message(
                    location,
                    keys,
                    &message.peer,
                    sid,
                    options,
                )?
                else {
                    return Err(wechat_profile::ProfileError::InvalidMetadata.into());
                };
                let expected_text = std::str::from_utf8(&message.content).ok();
                let voice_update_candidate = message.message_type == 34
                    && incoming_voice.is_some()
                    && self
                        .profile_reader(account)
                        .and_then(|reader| {
                            reader
                                .message(&existing_id, Some(&state.own_username))
                                .map_err(anyhow::Error::from)
                        })
                        .is_ok_and(|stored| {
                            if stored.message_type != 34
                                || stored.sender.as_deref().is_some_and(|s| s != sender)
                            {
                                return false;
                            }
                            let stored_streaming = stored
                                .content
                                .text
                                .as_deref()
                                .and_then(|t| {
                                    crate::media::voice::parse_voice_xml(t, Some(&message.peer))
                                })
                                .is_some_and(|v| v.end_flag == Some(0));
                            let incoming_streaming = incoming_voice
                                .as_ref()
                                .is_some_and(|v| v.end_flag == Some(0));
                            let same_finalized = !stored_streaming
                                && !incoming_streaming
                                && expected_text.is_some()
                                && stored.content.text.as_deref() == expected_text;
                            stored_streaming || incoming_streaming || same_finalized
                        });
                if voice_update_candidate {
                    0
                } else {
                    let blocked = ProjectionBlocked {
                        command_id: command.id,
                        message_type: Some(message.message_type),
                        classification: "message",
                        operation_ids: vec![],
                        system_kind: None,
                        peer_kind: None,
                        reason: "message_already_in_profile",
                    };
                    self.skip_unsupported_command(account, command, receipt, origin, &blocked)?;
                    return Ok(None);
                }
            }
            Err(error) => return Err(error.into()),
        };
        Ok(Some(planned_sort))
    }

    /// Find the message's row, checking that it is the same message, or
    /// write it.
    fn store_message_row(
        &self,
        step: SyncStep<'_>,
        target: ProfileTarget<'_>,
        incoming: MessageStep<'_>,
        stored_fields: RawFields,
    ) -> Result<StoredRow> {
        let SyncStep {
            account, receipt, ..
        } = step;
        let ProfileTarget {
            location,
            keys,
            options,
        } = target;
        let MessageStep {
            message,
            sender,
            sid,
            group,
            ..
        } = incoming;
        let existing =
            wechat_profile::find_projected_message(location, keys, &message.peer, sid, options)?;
        let own_phase = format!("{receipt}:message-started");
        let started = self.store.runtime(account, &own_phase)?.is_some();
        let voice_phase = format!("{receipt}:voice-updated");
        let voice_updated_by_intent = self.store.runtime(account, &voice_phase)?.is_some();
        let expected_local_type = match stored_fields.get("local_type") {
            Some(SqlValue::Integer(n)) => n.clone(),
            _ => bail!(codes::INVALID_STORED_MESSAGE_TYPE),
        };
        let incoming_big_xml =
            message.message_type == 49 && expected_local_type == ((40u64 << 32) | 49).to_string();
        let (source, created_by_intent, existing) = if let Some(id) = existing {
            let expected = ExpectedRow {
                local_type: &expected_local_type,
                big_xml: incoming_big_xml,
                voice_phase: &voice_phase,
                voice_updated_by_intent,
            };
            let existing = self.check_existing_row(account, target, incoming, &id, expected)?;
            (id, started, existing)
        } else {
            // Persist before the first profile transaction. A retry can distinguish its
            // own interrupted row from an independently imported native observation.
            self.store.put_runtime(account, &own_phase, b"1")?;
            let applied = wechat_profile::apply_message_projection(
                location,
                keys,
                &MessageProjection {
                    peer: message.peer.clone(),
                    sender: sender.to_owned(),
                    from: message.from.clone(),
                    to: message.to.clone(),
                    server_message_id: sid.into(),
                    fields: stored_fields,
                    packed_other_fields: media_groups::received_packed_fields(
                        group,
                        message.outgoing,
                    ),
                },
                options,
            )?;
            (applied.source_id, true, ExistingRow::default())
        };
        Ok(StoredRow {
            source,
            created_by_intent,
            incoming_big_xml,
            existing,
        })
    }

    /// Compare an incoming message with the row the profile already holds,
    /// applying a streaming voice update when it is one.
    fn check_existing_row(
        &self,
        account: &str,
        target: ProfileTarget<'_>,
        incoming: MessageStep<'_>,
        id: &SourceMessageId,
        row: ExpectedRow<'_>,
    ) -> Result<ExistingRow> {
        let ProfileTarget {
            location,
            keys,
            options,
        } = target;
        let MessageStep {
            message,
            sender,
            body,
            sid,
            voice: incoming_voice,
            state,
            ..
        } = incoming;
        let ExpectedRow {
            local_type: expected_local_type,
            big_xml: incoming_big_xml,
            voice_phase,
            voice_updated_by_intent,
        } = row;
        let mut voice_stream_updated = false;
        let mut voice_stream_replay = false;
        let mut already_finalized_voice = false;
        let stored = self
            .profile_reader(account)?
            .message(id, Some(&state.own_username))?;
        let expected = std::str::from_utf8(&message.content)?;
        let already_expanded = if incoming_big_xml && stored.message_type == 49 {
            let stored_subtype = stored
                .local_type
                .parse::<u64>()
                .ok()
                .map(|v| v >> 32)
                .unwrap_or(0);
            let stub_inner = std::str::from_utf8(body)
                .ok()
                .and_then(crate::runtime::big_xml::parse_stub)
                .and_then(|s| s.real_inner_type);
            stored_subtype > 0
                && stored_subtype != 40
                && stub_inner.is_none_or(|inner| inner as u64 == stored_subtype)
        } else {
            false
        };
        let sender_matches = stored.sender.as_deref().is_none_or(|s| {
            s == sender
                || (message.message_type == crate::system_notices::STORED_TYPE
                    && sender.is_empty()
                    && s == message.sender_id.as_deref().unwrap_or(&message.from))
        });
        if !sender_matches {
            bail!(codes::MESSAGE_SENDER_CONFLICT)
        }
        if message.message_type == 34
            && stored.message_type == 34
            && stored.local_type == expected_local_type
            && incoming_voice.is_some()
        {
            let stored_voice =
                stored.content.text.as_deref().and_then(|text| {
                    crate::media::voice::parse_voice_xml(text, Some(&message.peer))
                });
            let stored_streaming = stored_voice.as_ref().is_some_and(|v| v.end_flag == Some(0));
            let incoming_streaming = incoming_voice
                .as_ref()
                .is_some_and(|v| v.end_flag == Some(0));
            if stored_streaming && stored.content.text.as_deref() != Some(expected) {
                // Persist before mutating `message_0.db` so a crash-recovery replay of
                // this receipt still queues media download and emits `message.updated`.
                self.store.put_runtime(account, voice_phase, b"1")?;
                wechat_profile::apply_voice_message_update(
                    location,
                    keys,
                    &message.peer,
                    sid,
                    expected,
                    options,
                )?;
                voice_stream_updated = true;
            } else if !stored_streaming && incoming_streaming {
                // Out-of-order replay of a streaming chunk after finalization.
                already_finalized_voice = true;
            } else if !stored_streaming
                && !incoming_streaming
                && stored.content.text.as_deref() == Some(expected)
            {
                if voice_updated_by_intent {
                    voice_stream_updated = true;
                } else {
                    voice_stream_replay = true;
                }
            }
        }
        let semantic_echo_matches = stored.local_type == expected_local_type
            && stored.content.text.as_deref().is_some_and(|existing| {
                crate::contact_cards::contact_card_echo_matches(
                    i64::from(message.message_type),
                    &message.peer,
                    stored.sender.as_deref(),
                    existing,
                    Some(sender),
                    expected,
                ) || (message.message_type == 48
                    && crate::runtime::forwards::location_echo_matches(
                        &message.peer,
                        stored.sender.as_deref(),
                        existing,
                        Some(sender),
                        expected,
                    ))
                    || (message.message_type == 49
                        && crate::runtime::forwards::app_msg_echo_matches(
                            &message.peer,
                            stored.sender.as_deref(),
                            existing,
                            Some(sender),
                            expected,
                        ))
            });
        if !voice_stream_updated
            && !already_finalized_voice
            && !voice_stream_replay
            && (stored.create_time != message.created_at as i64
                || (!already_expanded
                    && !semantic_echo_matches
                    && (stored.content.text.as_deref() != Some(expected)
                        || stored.local_type != expected_local_type)))
        {
            bail!(codes::MESSAGE_IDENTITY_CONFLICT)
        }
        Ok(ExistingRow {
            already_expanded,
            voice_stream_updated,
            already_finalized_voice,
        })
    }

    /// Finish a message that was recalled before it arrived.
    fn commit_recalled_message(
        &self,
        step: SyncStep<'_>,
        target: ProfileTarget<'_>,
        message: &AddMessage,
        marker: &RecallMarker,
        row: &StoredRow,
        superseded: Option<&crate::runtime::unsafe_projections::UnsafeProjectionRecord>,
    ) -> Result<()> {
        let SyncStep {
            account, receipt, ..
        } = step;
        let ProfileTarget {
            location,
            keys,
            options,
        } = target;
        let source = &row.source;
        let created_by_intent = row.created_by_intent;
        self.project_recall_marker(account, marker, receipt)?;
        wechat_profile::apply_recalled_message_session_projection(
            location,
            keys,
            &MessageSessionProjection {
                source: source.clone(),
                peer: message.peer.clone(),
                summary: self.projected_sync_recall_preview(account, marker)?,
                outgoing: message.outgoing,
                unread: false,
                sender: None,
                sender_display: None,
                created_by_this_intent: created_by_intent,
            },
            options,
        )?;
        let id = crate::message_id(source)?;
        if let Some(record) = superseded {
            self.finish_supersede_unsafe_projection(
                account,
                receipt,
                step.origin,
                record,
                Some(&id),
                message.outgoing,
            )?;
        }
        self.commit_message(step, message, &id)
    }

    /// Update the session, queue follow-up work and announce a saved message.
    #[allow(clippy::too_many_arguments)]
    fn settle_message(
        &self,
        step: SyncStep<'_>,
        target: ProfileTarget<'_>,
        incoming: MessageStep<'_>,
        row: StoredRow,
        summary: String,
        download_media: bool,
        superseded: Option<&crate::runtime::unsafe_projections::UnsafeProjectionRecord>,
    ) -> Result<()> {
        let SyncStep {
            account, origin, ..
        } = step;
        let ProfileTarget {
            location,
            keys,
            options,
        } = target;
        let MessageStep {
            message,
            sender,
            body,
            voice: incoming_voice,
            ..
        } = incoming;
        let StoredRow {
            source,
            created_by_intent,
            incoming_big_xml,
            existing:
                ExistingRow {
                    already_expanded,
                    voice_stream_updated,
                    already_finalized_voice,
                },
        } = row;
        let voice_cancelled = message.message_type == 34
            && incoming_voice
                .as_ref()
                .is_some_and(|v| v.cancel_flag == Some(1));
        let voice_streaming = message.message_type == 34
            && incoming_voice
                .as_ref()
                .is_some_and(|v| v.end_flag == Some(0) && v.cancel_flag != Some(1));
        let voice_incomplete = voice_streaming || voice_cancelled;
        if message.message_type == 34
            && !voice_incomplete
            && !already_finalized_voice
            && !message.inline_data.is_empty()
        {
            let voice_format = incoming_voice.as_ref().and_then(|v| v.voice_format);
            let advertised = incoming_voice.as_ref().and_then(|v| v.length).unwrap_or(0);
            if crate::media::voice::is_usable_inline_voice(
                &message.inline_data,
                advertised,
                voice_format,
            ) {
                let normalized = crate::media::voice::normalize_encoded_voice(
                    message.inline_data.clone(),
                    voice_format,
                );
                wechat_profile::cache_voice_projection(
                    location,
                    keys,
                    &source,
                    &message.peer,
                    &normalized,
                    options,
                )?;
            }
        }
        if !already_expanded {
            let projection = MessageSessionProjection {
                source: source.clone(),
                peer: message.peer.clone(),
                summary,
                outgoing: message.outgoing,
                unread: origin != "profile_import"
                    && message.message_type != crate::system_notices::STORED_TYPE,
                sender: Some(sender.to_owned()),
                sender_display: None,
                created_by_this_intent: created_by_intent,
            };
            if incoming.group.is_some() {
                wechat_profile::apply_message_session_projection_with_unread_time(
                    location,
                    keys,
                    &projection,
                    incoming.wire_created_at,
                    options,
                )?;
            } else {
                wechat_profile::apply_message_session_projection(
                    location,
                    keys,
                    &projection,
                    options,
                )?;
            }
        }
        let id = crate::message_id(&source)?;
        let mut defer_commit = false;
        if incoming_big_xml && !already_expanded && origin != "profile_import" {
            defer_commit =
                self.queue_big_xml_expansion(account, message, body, sender, &id, origin)?;
        }
        let streaming_key = streaming_voice_key(&id);
        if voice_streaming && !already_finalized_voice && origin != "profile_import" {
            if self.defer_streaming_voice(account, message, &id, origin, &streaming_key)? {
                defer_commit = true;
            }
        } else if message.message_type == 34 {
            self.store.clear_runtime(account, &streaming_key)?;
        }
        if download_media
            && !defer_commit
            && !voice_cancelled
            && !already_finalized_voice
            && matches!(message.message_type, 3 | 34 | 43 | 47 | 49)
            && origin != "profile_import"
        {
            self.queue_received_media(account, &id)?;
        }
        if !incoming_big_xml && !already_expanded && origin != "profile_import" {
            self.maybe_enqueue_unsafe_unsupported_message(
                account,
                &id,
                &source,
                message,
                body,
                &incoming.state.own_username,
            )?;
        }
        if let Some(record) = superseded {
            self.finish_supersede_unsafe_projection(
                account,
                step.receipt,
                origin,
                record,
                Some(&id),
                message.outgoing,
            )?;
        }
        let announcement = message_commit::Announcement {
            id: &id,
            deferred: defer_commit,
            voice_updated: voice_stream_updated,
        };
        self.announce_and_settle(step, incoming, announcement)
    }

    /// Whether a streaming voice message's `message.committed` waits for its
    /// final update.
    fn defer_streaming_voice(
        &self,
        account: &str,
        message: &AddMessage,
        id: &str,
        origin: &str,
        streaming_key: &str,
    ) -> Result<bool> {
        let mut defer_commit = false;
        let now = chrono::Utc::now().timestamp();
        let recent_for_deferral = origin == "live"
            || now.saturating_sub(message.created_at as i64) < STREAMING_VOICE_SETTLE_SECS;
        if recent_for_deferral {
            // Defer `message.committed` for up to STREAMING_VOICE_SETTLE_SECS while
            // waiting for `endflag="1"` (or `cancelflag="1"`). If no final update
            // arrives, `settle_stale_streaming_voices` emits `message.committed`
            // and exposes any pending asset once the bounded window expires.
            if let Some(raw) = self.store.runtime(account, streaming_key)? {
                if let Ok(existing) = serde_json::from_slice::<PendingStreamingVoice>(&raw) {
                    if !existing.settled && now < existing.settle_after {
                        defer_commit = true;
                    }
                }
            } else {
                let pending = PendingStreamingVoice {
                    message_id: id.to_owned(),
                    thread_id: message.peer.clone(),
                    origin: origin.to_string(),
                    direction: crate::MessageDirection::of(message.outgoing),
                    settle_after: now.saturating_add(STREAMING_VOICE_SETTLE_SECS),
                    settled: false,
                };
                self.store
                    .put_runtime(account, streaming_key, &serde_json::to_vec(&pending)?)?;
                defer_commit = true;
            }
        }
        Ok(defer_commit)
    }
}
