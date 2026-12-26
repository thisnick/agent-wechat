//! Opt-in local message projection and undo (`POST /v1/accounts/{a}/unsafe/projections/messages`,
//! `DELETE /v1/accounts/{a}/unsafe/projections/{id}`), plus authoritative real-sync-wins
//! replacement across message, upload-reconciliation, incoming pat, and call-record sync paths.
//!
//! Boundaries:
//! - Settled message state lives in the official profile via checked `wechat-profile` writers;
//!   the sidecar holds only body-free provenance (`unsafe-proj:*`, `unsafe-proj-id:*`,
//!   `unsafe-proj-superseded:*`, `unsafe-push-proj:*`).
//! - Never moves sync cursors, never starts downloads or network calls, never sets `unread: true`,
//!   and emits `origin: "unsafe_local"` so released and current OpenClaw extensions never reply.
//! - Real sync always wins over an unsafe-projected row (even on differing body, type, or time),
//!   and undo only deletes a row verified against our provenance record (including `server_seq == 0`).

use super::*;
use crate::unsafe_projections_types::{
    sha256_hex, validate_projection_id, UnsafeMessageProjectionRequest,
    UnsafeMessageProjectionResponse, UnsafeMessageProjectionUndoResponse, UNSAFE_LOCAL_ORIGIN,
};
use anyhow::ensure;
use sha2::{Digest, Sha256};
use wechat_error::codes;
use wechat_profile::{
    ContactProjection, KeyFile, MessageProjection, MessageSessionProjection, ProfileLocation,
    RawFields, SourceMessageId, SqlValue, WriteOptions,
};

#[path = "unsafe_projections_validate.rs"]
mod validate;
use validate::{build_stored_fields, validate_projection_input, ValidatedProjection};

const UNSAFE_PROJ_PREFIX: &str = "unsafe-proj:";
const UNSAFE_PROJ_ID_PREFIX: &str = "unsafe-proj-id:";
const UNSAFE_PROJ_SUPERSEDED_PREFIX: &str = "unsafe-proj-superseded:";
const UNSAFE_PUSH_PROJ_PREFIX: &str = "unsafe-push-proj:";

/// Body-free provenance record kept sealed in the sidecar for one active unsafe projection.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UnsafeProjectionRecord {
    pub(super) id: String,
    pub(super) thread_id: String,
    pub(super) server_id: String,
    pub(super) sender: String,
    pub(super) direction: crate::MessageDirection,
    pub(super) message_type: u32,
    pub(super) local_type: u64,
    pub(super) create_time: i64,
    pub(super) content_sha256: String,
    pub(super) source_sha256: String,
    pub(super) payload_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) source_id: Option<SourceMessageId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) source_push_id: Option<String>,
    #[serde(default)]
    pub(super) committed: bool,
    pub(super) projected_at: i64,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UnsafeProjectionIdIndex {
    peer_key: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UnsafeProjectionSuperseded {
    id: String,
    thread_id: String,
    server_id: String,
    direction: crate::MessageDirection,
    message_type: u32,
    local_type: u64,
    create_time: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    real_message_id: Option<String>,
    payload_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source_push_id: Option<String>,
    #[serde(default)]
    undone: bool,
    superseded_at: i64,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UnsafePushProjectionLink {
    projection_id: String,
    payload_hash: String,
}

fn peer_server_key(thread_id: &str, server_id: &str) -> String {
    let mut h = Sha256::new();
    h.update(thread_id.as_bytes());
    h.update([0]);
    h.update(server_id.as_bytes());
    format!("{UNSAFE_PROJ_PREFIX}{:x}", h.finalize())
}

fn projection_id_key(id: &str) -> String {
    format!("{UNSAFE_PROJ_ID_PREFIX}{id}")
}

fn superseded_key(id: &str) -> String {
    format!("{UNSAFE_PROJ_SUPERSEDED_PREFIX}{id}")
}

fn push_link_key(push_id: &str) -> String {
    format!(
        "{UNSAFE_PUSH_PROJ_PREFIX}{}",
        sha256_hex(push_id.as_bytes())
    )
}

fn row_matches_record(msg: &wechat_profile::Message, record: &UnsafeProjectionRecord) -> bool {
    let expected_origin_source =
        validate::expected_origin_source(record.direction, record.message_type, record.local_type)
            .to_string();
    let content_matches = msg
        .content
        .text
        .as_deref()
        .is_some_and(|text| sha256_hex(text.as_bytes()) == record.content_sha256);
    let source_matches = sha256_hex(msg.source.text.as_deref().unwrap_or_default().as_bytes())
        == record.source_sha256;
    let sender_matches = msg.sender.as_deref().unwrap_or("") == record.sender.as_str();
    let server_seq_zero =
        msg.raw_fields.get("server_seq") == Some(&SqlValue::Integer("0".to_owned()));
    let origin_source_matches =
        msg.raw_fields.get("origin_source") == Some(&SqlValue::Integer(expected_origin_source));
    msg.server_message_id.as_deref() == Some(record.server_id.as_str())
        && msg.local_type == record.local_type.to_string()
        && msg.create_time == record.create_time
        && sender_matches
        && server_seq_zero
        && origin_source_matches
        && content_matches
        && source_matches
}

fn response_for_record(
    record: &UnsafeProjectionRecord,
    message_id: String,
    created: bool,
) -> UnsafeMessageProjectionResponse {
    UnsafeMessageProjectionResponse {
        projection_id: record.id.clone(),
        message_id,
        thread_id: record.thread_id.clone(),
        server_id: record.server_id.clone(),
        direction: record.direction,
        message_type: record.message_type,
        local_type: record.local_type.to_string(),
        create_time: record.create_time,
        origin: UNSAFE_LOCAL_ORIGIN.to_owned(),
        source_push_id: record.source_push_id.clone(),
        created,
    }
}

impl Core {
    fn save_sealed_runtime<T: Serialize>(&self, account: &str, key: &str, value: &T) -> Result<()> {
        let raw = serde_json::to_vec(value)?;
        let sealed = self.vault.seal(account, key, &raw)?;
        self.store.put_runtime(account, key, &sealed)
    }

    fn load_sealed_runtime<T: serde::de::DeserializeOwned>(
        &self,
        account: &str,
        key: &str,
    ) -> Result<Option<T>> {
        let Some(sealed) = self.store.runtime(account, key)? else {
            return Ok(None);
        };
        let raw = self.vault.open_record(account, key, &sealed)?;
        Ok(Some(serde_json::from_slice(&raw)?))
    }

    /// Project one outgoing or incoming message locally into the exclusively owned official
    /// profile with body-free sidecar provenance (`unsafe-proj:*`).
    pub async fn project_unsafe_message(
        self: &Arc<Self>,
        account: &str,
        input: &UnsafeMessageProjectionRequest,
    ) -> Result<UnsafeMessageProjectionResponse> {
        ensure!(
            self.allows_unsafe_protocol(),
            codes::UNSAFE_PROTOCOL_DISABLED
        );
        let guard = self.lock_account(account).await?;
        let core = self.clone();
        let account = account.to_owned();
        let input = input.clone();
        blocking(move || {
            let _guard = guard;
            core.project_unsafe_message_locked(&account, &input)
        })
        .await
    }

    fn project_unsafe_message_locked(
        &self,
        account: &str,
        input: &UnsafeMessageProjectionRequest,
    ) -> Result<UnsafeMessageProjectionResponse> {
        ensure!(
            self.allows_unsafe_protocol(),
            codes::UNSAFE_PROTOCOL_DISABLED
        );
        if self.stopping.load(Ordering::Acquire) {
            bail!(codes::SERVICE_STOPPING);
        }
        self.store.account(account)?;
        let state = self.account_state(account)?;
        let validated = validate_projection_input(input, &state.own_username)?;
        let peer_key = peer_server_key(&validated.thread_id, &validated.server_id);
        let intent = format!("unsafe-proj-write:{}", sha256_hex(peer_key.as_bytes()));
        let (options, location, keys) =
            self.message_write_profile(account, &intent, Some(&validated.thread_id))?;

        if let Some(push_id) = validated.source_push_id.as_deref() {
            if let Some(replay) = self.check_push_projection_replay(
                account,
                push_id,
                &validated,
                (&location, &keys, &options),
            )? {
                return Ok(replay);
            }
        }

        let mut created = true;
        let record = if let Some(existing) =
            self.load_sealed_runtime::<UnsafeProjectionRecord>(account, &peer_key)?
        {
            let push_compatible = validated.source_push_id.is_none()
                || existing.source_push_id == validated.source_push_id;
            if existing.payload_hash != validated.payload_hash || !push_compatible {
                bail!(codes::UNSAFE_PROJECTION_CONFLICT);
            }
            if existing.committed {
                if let Some(source) = existing.source_id.as_ref() {
                    let message_id = crate::message_id(source)?;
                    return Ok(response_for_record(&existing, message_id, false));
                }
            }
            created = existing.source_id.is_none();
            existing
        } else {
            if self
                .store
                .recall_marker(account, &validated.thread_id, &validated.server_id)?
                .is_some()
                || wechat_profile::find_projected_message(
                    &location,
                    &keys,
                    &validated.thread_id,
                    &validated.server_id,
                    &options,
                )?
                .is_some()
            {
                bail!(codes::UNSAFE_PROJECTION_CONFLICT);
            }
            let id = format!(
                "uproj_{}",
                &sha256_hex(
                    format!(
                        "{account}\0{}\0{}\0{}",
                        validated.thread_id,
                        validated.server_id,
                        uuid::Uuid::new_v4()
                    )
                    .as_bytes()
                )[..24]
            );
            let record = UnsafeProjectionRecord {
                id,
                thread_id: validated.thread_id.clone(),
                server_id: validated.server_id.clone(),
                sender: validated.sender.clone(),
                direction: validated.direction,
                message_type: validated.message_type,
                local_type: validated.local_type,
                create_time: validated.create_time,
                content_sha256: validated.content_sha256.clone(),
                source_sha256: validated.source_sha256.clone(),
                payload_hash: validated.payload_hash.clone(),
                source_id: None,
                source_push_id: validated.source_push_id.clone(),
                committed: false,
                projected_at: chrono::Utc::now().timestamp(),
            };
            // Persist provenance BEFORE writing the official profile row so any crash after
            // profile insert is still recognized as unsafe-projected by real sync and undo.
            self.mark_unsafe_projections_active(account);
            self.save_sealed_runtime(account, &peer_key, &record)?;
            self.save_sealed_runtime(
                account,
                &projection_id_key(&record.id),
                &UnsafeProjectionIdIndex {
                    peer_key: peer_key.clone(),
                },
            )?;
            record
        };

        self.finish_unsafe_projection_write(
            account,
            &peer_key,
            record,
            &validated,
            (&location, &keys, &options),
            created,
        )
    }

    fn check_push_projection_replay(
        &self,
        account: &str,
        push_id: &str,
        validated: &ValidatedProjection,
        target: (&ProfileLocation, &KeyFile, &WriteOptions),
    ) -> Result<Option<UnsafeMessageProjectionResponse>> {
        let link_key = push_link_key(push_id);
        let Some(link) =
            self.load_sealed_runtime::<UnsafePushProjectionLink>(account, &link_key)?
        else {
            return Ok(None);
        };
        if link.payload_hash != validated.payload_hash {
            bail!(codes::UNSAFE_PROJECTION_CONFLICT);
        }
        if let Some(sup) = self.load_sealed_runtime::<UnsafeProjectionSuperseded>(
            account,
            &superseded_key(&link.projection_id),
        )? {
            let Some(real_message_id) = sup.real_message_id else {
                bail!(codes::UNSAFE_PROJECTION_SUPERSEDED);
            };
            return Ok(Some(UnsafeMessageProjectionResponse {
                projection_id: sup.id,
                message_id: real_message_id,
                thread_id: sup.thread_id,
                server_id: sup.server_id,
                direction: sup.direction,
                message_type: sup.message_type,
                local_type: sup.local_type.to_string(),
                create_time: sup.create_time,
                origin: UNSAFE_LOCAL_ORIGIN.to_owned(),
                source_push_id: sup.source_push_id,
                created: false,
            }));
        }
        if let Some(idx) = self.load_sealed_runtime::<UnsafeProjectionIdIndex>(
            account,
            &projection_id_key(&link.projection_id),
        )? {
            if let Some(existing) =
                self.load_sealed_runtime::<UnsafeProjectionRecord>(account, &idx.peer_key)?
            {
                if existing.committed {
                    if let Some(source) = existing.source_id.as_ref() {
                        let message_id = crate::message_id(source)?;
                        return Ok(Some(response_for_record(&existing, message_id, false)));
                    }
                }
                return self
                    .finish_unsafe_projection_write(
                        account,
                        &idx.peer_key,
                        existing,
                        validated,
                        target,
                        false,
                    )
                    .map(Some);
            }
        }
        Ok(None)
    }

    fn finish_unsafe_projection_write(
        &self,
        account: &str,
        peer_key: &str,
        mut record: UnsafeProjectionRecord,
        validated: &ValidatedProjection,
        (location, keys, options): (&ProfileLocation, &KeyFile, &WriteOptions),
        created: bool,
    ) -> Result<UnsafeMessageProjectionResponse> {
        for name in [
            &validated.thread_id,
            &validated.sender,
            &validated.from,
            &validated.to,
        ] {
            if name.is_empty() {
                continue;
            }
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

        let source_id = if let Some(found) = wechat_profile::find_projected_message(
            location,
            keys,
            &validated.thread_id,
            &validated.server_id,
            options,
        )? {
            found
        } else if record.source_id.is_some() {
            // The row was already written earlier and subsequently removed (for example by an
            // interrupted real-sync supersede or recall); never resurrect a deleted row.
            bail!(codes::UNSAFE_PROJECTION_SUPERSEDED);
        } else {
            let sort = wechat_profile::choose_message_sort_sequence(
                location,
                keys,
                &validated.thread_id,
                &validated.server_id,
                validated.create_time,
                options,
            )?;
            let fields = build_stored_fields(validated, sort)?;
            let applied = wechat_profile::apply_message_projection(
                location,
                keys,
                &MessageProjection {
                    peer: validated.thread_id.clone(),
                    sender: validated.sender.clone(),
                    from: validated.from.clone(),
                    to: validated.to.clone(),
                    server_message_id: validated.server_id.clone(),
                    fields,
                    packed_other_fields: Vec::new(),
                },
                options,
            )?;
            applied.source_id
        };

        if record.source_id.as_ref() != Some(&source_id) {
            record.source_id = Some(source_id.clone());
            self.save_sealed_runtime(account, peer_key, &record)?;
            self.save_sealed_runtime(
                account,
                &projection_id_key(&record.id),
                &UnsafeProjectionIdIndex {
                    peer_key: peer_key.to_owned(),
                },
            )?;
        }
        if let Some(push_id) = validated.source_push_id.as_deref() {
            self.save_sealed_runtime(
                account,
                &push_link_key(push_id),
                &UnsafePushProjectionLink {
                    projection_id: record.id.clone(),
                    payload_hash: record.payload_hash.clone(),
                },
            )?;
        }

        let session_sender = (validated.message_type != 10000
            && validated.local_type != wechat_profile::PAT_LOCAL_TYPE)
            .then(|| validated.sender.clone());
        wechat_profile::apply_message_session_projection(
            location,
            keys,
            &MessageSessionProjection {
                source: source_id.clone(),
                peer: validated.thread_id.clone(),
                summary: validated.summary.clone(),
                outgoing: validated.direction == crate::MessageDirection::Outgoing,
                unread: false,
                sender: session_sender,
                sender_display: None,
                created_by_this_intent: true,
            },
            options,
        )?;

        let message_id = crate::message_id(&source_id)?;
        let event = crate::MessageCommittedEvent {
            direction: validated.direction,
            message_id: message_id.clone(),
            origin: UNSAFE_LOCAL_ORIGIN.to_owned(),
            thread_id: validated.thread_id.clone(),
        };
        self.store
            .append_event_once(account, &format!("unsafe-proj:{}", record.id), &event)?;

        if !record.committed {
            record.committed = true;
            self.save_sealed_runtime(account, peer_key, &record)?;
        }

        Ok(response_for_record(&record, message_id, created))
    }

    /// Undo one unsafe local message projection. Refuses any row that does not carry our
    /// active provenance record or has already been superseded by authoritative real sync.
    pub async fn undo_unsafe_projection(
        self: &Arc<Self>,
        account: &str,
        projection_id: &str,
    ) -> Result<UnsafeMessageProjectionUndoResponse> {
        ensure!(
            self.allows_unsafe_protocol(),
            codes::UNSAFE_PROTOCOL_DISABLED
        );
        validate_projection_id(projection_id)?;
        let guard = self.lock_account(account).await?;
        let core = self.clone();
        let account = account.to_owned();
        let projection_id = projection_id.to_owned();
        blocking(move || {
            let _guard = guard;
            core.undo_unsafe_projection_locked(&account, &projection_id)
        })
        .await
    }

    fn undo_unsafe_projection_locked(
        &self,
        account: &str,
        projection_id: &str,
    ) -> Result<UnsafeMessageProjectionUndoResponse> {
        ensure!(
            self.allows_unsafe_protocol(),
            codes::UNSAFE_PROTOCOL_DISABLED
        );
        if self.stopping.load(Ordering::Acquire) {
            bail!(codes::SERVICE_STOPPING);
        }
        self.store.account(account)?;
        let id_key = projection_id_key(projection_id);
        let Some(index) = self.load_sealed_runtime::<UnsafeProjectionIdIndex>(account, &id_key)?
        else {
            return Err(self.missing_projection_error(account, projection_id)?);
        };
        let Some(record) =
            self.load_sealed_runtime::<UnsafeProjectionRecord>(account, &index.peer_key)?
        else {
            let _ = self.store.clear_runtime(account, &id_key);
            return Err(self.missing_projection_error(account, projection_id)?);
        };
        ensure!(
            record.id == projection_id,
            codes::UNSAFE_PROJECTION_NOT_FOUND
        );

        let intent = format!("unsafe-proj-undo:{projection_id}");
        let (options, location, keys) =
            self.message_write_profile(account, &intent, Some(&record.thread_id))?;
        let own = self.profile_username(account)?;

        let target_source = match record.source_id.clone() {
            Some(source) => Some(source),
            None => wechat_profile::find_projected_message(
                &location,
                &keys,
                &record.thread_id,
                &record.server_id,
                &options,
            )?,
        };

        let mut deleted = false;
        let mut message_id = String::new();
        if let Some(source) = target_source {
            message_id = crate::message_id(&source)?;
            let reader = self.profile_reader_owned(account)?;
            let saved_security = match reader.message(&source, own.as_deref()) {
                Ok(stored) => {
                    if !row_matches_record(&stored, &record) {
                        bail!(codes::UNSAFE_PROJECTION_SUPERSEDED);
                    }
                    stored.saved_security()
                }
                Err(wechat_profile::ProfileError::NotCached) => {
                    // Row was already removed before a crash; still call delete_projected_message
                    // and restore_session_after_delete so SessionTable finishes repairing.
                    None
                }
                Err(err) => return Err(err.into()),
            };
            if let Some(security) = saved_security.as_ref() {
                self.preserve_waiting_security(
                    account,
                    &record.thread_id,
                    &record.server_id,
                    security,
                );
            }
            deleted = wechat_profile::delete_projected_message(
                &location,
                &keys,
                &source,
                record.local_type,
                &options,
            )?;
            self.restore_session_after_delete(
                account,
                &record.thread_id,
                own.as_deref(),
                &location,
                &options,
            )?;
        }

        self.store.append_event_once(
            account,
            &format!("unsafe-proj-undo:{projection_id}"),
            &crate::ThreadUpdatedEvent {
                origin: Some(UNSAFE_LOCAL_ORIGIN.to_owned()),
                source: Some("unsafe_projection_undo".into()),
                ..crate::ThreadUpdatedEvent::of(&record.thread_id)
            },
        )?;
        if !message_id.is_empty() {
            // Notify open UI chats to refetch/drop the deleted row while OpenClaw
            // ignores both `message.updated` and `origin: "unsafe_local"`.
            self.store.append_event_once(
                account,
                &format!("unsafe-proj-undo-msg:{projection_id}"),
                &crate::MessageUpdatedEvent {
                    change: None,
                    direction: record.direction,
                    message_id: message_id.clone(),
                    origin: UNSAFE_LOCAL_ORIGIN.to_owned(),
                    thread_id: record.thread_id.clone(),
                },
            )?;
        }
        // Record an undone tombstone and keep `unsafe-push-proj:*` so a replayed
        // handler call with the same `sourcePushId` receives 409 instead of
        // resurrecting the undone row. Clear active provenance keys atomically.
        let tombstone = UnsafeProjectionSuperseded {
            id: record.id.clone(),
            thread_id: record.thread_id.clone(),
            server_id: record.server_id.clone(),
            direction: record.direction,
            message_type: record.message_type,
            local_type: record.local_type,
            create_time: record.create_time,
            real_message_id: None,
            payload_hash: record.payload_hash.clone(),
            source_push_id: record.source_push_id.clone(),
            undone: true,
            superseded_at: chrono::Utc::now().timestamp(),
        };
        self.save_sealed_runtime(account, &superseded_key(&record.id), &tombstone)?;
        self.store
            .clear_runtime_keys(account, &[id_key.as_str(), index.peer_key.as_str()])?;
        self.invalidate_unsafe_projections_cache(account);

        Ok(UnsafeMessageProjectionUndoResponse {
            projection_id: record.id,
            message_id,
            thread_id: record.thread_id,
            deleted,
            origin: UNSAFE_LOCAL_ORIGIN.to_owned(),
        })
    }

    fn missing_projection_error(
        &self,
        account: &str,
        projection_id: &str,
    ) -> Result<anyhow::Error> {
        if let Some(sup) = self.load_sealed_runtime::<UnsafeProjectionSuperseded>(
            account,
            &superseded_key(projection_id),
        )? {
            if !sup.undone {
                return Ok(anyhow::anyhow!(codes::UNSAFE_PROJECTION_SUPERSEDED));
            }
        }
        Ok(anyhow::anyhow!(codes::UNSAFE_PROJECTION_NOT_FOUND))
    }

    /// Per-account presence cache so normal accounts with zero active unsafe
    /// projections pay zero extra SQLite statements per incoming sync message.
    fn account_has_active_unsafe_projections(&self, account: &str) -> Result<bool> {
        if let Some(&active) = self.unsafe_projections_active.lock().unwrap().get(account) {
            return Ok(active);
        }
        let active = !self
            .store
            .runtime_prefix(account, UNSAFE_PROJ_PREFIX, 1)?
            .is_empty();
        self.unsafe_projections_active
            .lock()
            .unwrap()
            .entry(account.to_owned())
            .or_insert(active);
        Ok(active)
    }

    fn mark_unsafe_projections_active(&self, account: &str) {
        self.unsafe_projections_active
            .lock()
            .unwrap()
            .insert(account.to_owned(), true);
    }

    fn invalidate_unsafe_projections_cache(&self, account: &str) {
        self.unsafe_projections_active
            .lock()
            .unwrap()
            .remove(account);
    }

    /// Look up the recorded sender of an active unsafe local projection at
    /// `(peer, server_id)`, if one exists.
    pub(crate) fn active_unsafe_projection_sender(
        &self,
        account: &str,
        peer: &str,
        server_id: &str,
    ) -> Result<Option<String>> {
        if !self.account_has_active_unsafe_projections(account)? {
            return Ok(None);
        }
        Ok(self
            .load_sealed_runtime::<UnsafeProjectionRecord>(
                account,
                &peer_server_key(peer, server_id),
            )?
            .map(|record| record.sender))
    }

    /// Remove any active unsafe projection at `(peer, server_id)` before a
    /// pre-write sync lookup (`pin_notice_already_saved`, `apply_payment_control`)
    /// so the real sync command runs its normal write and supersedes cleanly.
    pub(crate) fn clear_unsafe_projection_for_sync_lookup(
        &self,
        account: &str,
        receipt: &str,
        peer: &str,
        server_id: &str,
        own: Option<&str>,
    ) -> Result<()> {
        if !self.account_has_active_unsafe_projections(account)? {
            return Ok(());
        }
        let (location, keys) = self.profile_location_keys(account)?;
        let options = self.write_options(account, receipt)?;
        let owned = if own.is_none() {
            self.profile_username(account)?
        } else {
            None
        };
        let _ = self.prepare_supersede_unsafe_projection(
            account,
            receipt,
            (&location, &keys, &options),
            peer,
            server_id,
            own.or(owned.as_deref()),
        )?;
        Ok(())
    }

    /// Before real sync plans sort order or compares an existing row for `(peer, server_id)`,
    /// remove any active unsafe local projection for that exact `(peer, server_id)` so real
    /// sync can never stall with `MESSAGE_IDENTITY_CONFLICT`, `message_already_in_profile`,
    /// or silent pat/call-record drops.
    pub(crate) fn prepare_supersede_unsafe_projection(
        &self,
        account: &str,
        receipt: &str,
        (location, keys, options): (&ProfileLocation, &KeyFile, &WriteOptions),
        peer: &str,
        server_id: &str,
        own: Option<&str>,
    ) -> Result<Option<UnsafeProjectionRecord>> {
        if !self.account_has_active_unsafe_projections(account)? {
            return Ok(None);
        }
        let key = peer_server_key(peer, server_id);
        let Some(record) = self.load_sealed_runtime::<UnsafeProjectionRecord>(account, &key)?
        else {
            return Ok(None);
        };
        // If this receipt already reached `store_message_row`, `store_pat_row`,
        // `save_call_record`, or `complete_upload` before crashing, the row now in
        // `message_0.db` is the real sync row — never delete it on replay.
        if self
            .store
            .runtime(account, &format!("{receipt}:message-started"))?
            .is_some()
            || self
                .store
                .runtime(account, &format!("{receipt}:upload-completed"))?
                .is_some()
        {
            return Ok(Some(record));
        }
        let target_source = match record.source_id.clone() {
            Some(source) => Some(source),
            None => {
                wechat_profile::find_projected_message(location, keys, peer, server_id, options)?
            }
        };
        if let Some(source) = target_source {
            let reader = self.profile_reader_owned(account)?;
            let (should_delete, saved_security) = match reader.message(&source, own) {
                Ok(stored) => {
                    let matched = row_matches_record(&stored, &record);
                    let security = matched.then(|| stored.saved_security()).flatten();
                    (matched, security)
                }
                Err(wechat_profile::ProfileError::NotCached) => (true, None),
                Err(err) => return Err(err.into()),
            };
            if should_delete {
                if let Some(security) = saved_security.as_ref() {
                    self.preserve_waiting_security(account, peer, server_id, security);
                }
                wechat_profile::delete_projected_message(
                    location,
                    keys,
                    &source,
                    record.local_type,
                    options,
                )?;
                self.restore_session_after_delete(account, peer, own, location, options)?;
            }
        }
        Ok(Some(record))
    }

    /// Finalize real-sync replacement after the authoritative message row has been written
    /// (or superseded by upload reconciliation) and before the sync receipt is committed.
    pub(crate) fn finish_supersede_unsafe_projection(
        &self,
        account: &str,
        receipt: &str,
        origin: &str,
        record: &UnsafeProjectionRecord,
        real_message_id: Option<&str>,
        outgoing: bool,
    ) -> Result<()> {
        let tombstone = UnsafeProjectionSuperseded {
            id: record.id.clone(),
            thread_id: record.thread_id.clone(),
            server_id: record.server_id.clone(),
            direction: record.direction,
            message_type: record.message_type,
            local_type: record.local_type,
            create_time: record.create_time,
            real_message_id: real_message_id.map(str::to_owned),
            payload_hash: record.payload_hash.clone(),
            source_push_id: record.source_push_id.clone(),
            undone: false,
            superseded_at: chrono::Utc::now().timestamp(),
        };
        self.save_sealed_runtime(account, &superseded_key(&record.id), &tombstone)?;
        let target_id = match real_message_id {
            Some(real_id) => Some(real_id.to_owned()),
            None => record
                .source_id
                .as_ref()
                .map(crate::message_id)
                .transpose()?,
        };
        if let Some(target_id) = target_id {
            let (event_origin, event_direction) = if real_message_id.is_some() {
                (origin, crate::MessageDirection::of(outgoing))
            } else {
                (UNSAFE_LOCAL_ORIGIN, record.direction)
            };
            let updated = crate::MessageUpdatedEvent {
                change: None,
                direction: event_direction,
                message_id: target_id,
                origin: event_origin.to_owned(),
                thread_id: record.thread_id.clone(),
            };
            self.store.append_event_once(
                account,
                &format!("unsafe-superseded:{receipt}:{}", record.id),
                &updated,
            )?;
        }
        let id_key = projection_id_key(&record.id);
        let peer_key = peer_server_key(&record.thread_id, &record.server_id);
        self.store
            .clear_runtime_keys(account, &[id_key.as_str(), peer_key.as_str()])?;
        self.invalidate_unsafe_projections_cache(account);
        Ok(())
    }
}

#[cfg(test)]
#[path = "unsafe_projections_tests.rs"]
mod tests;
