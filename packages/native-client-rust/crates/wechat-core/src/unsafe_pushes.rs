//! Opt-in sidecar inbox, live broadcast hub, call-signaling filter, and raw
//! saved-message reader for `/v1/accounts/{a}/unsafe/pushes*` and
//! `/v1/accounts/{a}/unsafe/messages/{id}/raw`.
//!
//! Boundaries:
//! - Raw unrecognized pushes stay sealed solely in `agent/control.sqlite` and
//!   never touch the official profile.
//! - User handlers only see pushes this build does not handle; they never
//!   replace, delay, or veto built-in processing.
//! - Audio/video call signaling (type 50 and VoIP XML) is excluded completely.
//! - Pre-switch skipped controls are excluded from the live inbox/SSE stream
//!   by default and readable only on explicit request (`includeRetained=true`).

use super::*;
use crate::unsafe_pushes_types::*;
use base64::Engine as _;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;
use wechat_error::codes;
use wechat_protocol::favorites::{FavoriteSkippedCommand, FavoriteSyncSelector};
use wechat_protocol::wire::{AddMessage, SyncCommand};
use wechat_store::{parse_unsafe_push_id, UnsafePushStoredMeta};

#[path = "unsafe_pushes_filter.rs"]
mod filter;
#[path = "unsafe_pushes_retained.rs"]
mod retained;

pub(crate) use filter::{is_call_signaling_metadata, is_call_signaling_xml};
use filter::{is_call_signaling_raw_bytes, is_call_signaling_sync_command, ADD_MSG_COMMAND_ID};

const RETAINED_SYNC_PREFIX: &str = "retained_sync_";
const RETAINED_FAV_PREFIX: &str = "retained_fav_";
const BROADCAST_CAPACITY: usize = 256;

/// In-memory live wakeup channels and active SSE listener counts per account.
#[derive(Default)]
pub(crate) struct UnsafePushHub {
    channels: Mutex<BTreeMap<String, broadcast::Sender<u64>>>,
    listeners: Arc<Mutex<BTreeMap<String, usize>>>,
}

/// Decrements the account's active unsafe-push SSE listener count on drop.
pub struct UnsafePushListenerGuard {
    account: String,
    listeners: Arc<Mutex<BTreeMap<String, usize>>>,
}

impl Drop for UnsafePushListenerGuard {
    fn drop(&mut self) {
        let mut map = self
            .listeners
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(count) = map.get_mut(&self.account) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                map.remove(&self.account);
            }
        }
    }
}

impl UnsafePushHub {
    fn notify(&self, account: &str, seq: u64) {
        let map = self
            .channels
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(tx) = map.get(account) {
            let _ = tx.send(seq);
        }
    }

    fn subscribe(
        &self,
        account: &str,
    ) -> (UnsafePushListenerGuard, broadcast::Receiver<u64>, usize) {
        let rx = {
            let mut map = self
                .channels
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let tx = map
                .entry(account.to_owned())
                .or_insert_with(|| broadcast::channel(BROADCAST_CAPACITY).0);
            tx.subscribe()
        };
        let count = {
            let mut map = self
                .listeners
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let entry = map.entry(account.to_owned()).or_insert(0);
            *entry += 1;
            *entry
        };
        let guard = UnsafePushListenerGuard {
            account: account.to_owned(),
            listeners: Arc::clone(&self.listeners),
        };
        (guard, rx, count)
    }
}

fn dedup_digest(kind: &str, key: &str) -> String {
    let mut h = Sha256::new();
    h.update(kind.as_bytes());
    h.update([0]);
    h.update(key.as_bytes());
    format!("{:x}", h.finalize())
}

fn retained_sync_id(receipt: &str) -> String {
    format!(
        "{RETAINED_SYNC_PREFIX}{:x}",
        Sha256::digest(receipt.as_bytes())
    )
}

fn retained_fav_id(hash: &str) -> String {
    format!("{RETAINED_FAV_PREFIX}{hash}")
}

fn rfc3339_opt(ts: i64) -> Option<String> {
    chrono::DateTime::from_timestamp(ts, 0).map(|dt| dt.to_rfc3339())
}

fn stored_meta_to_item(meta: &UnsafePushStoredMeta) -> UnsafePushItem {
    let state = if meta.acknowledged_at.is_some() {
        UnsafePushItemState::Handled
    } else {
        UnsafePushItemState::Pending
    };
    let outcome = meta.outcome.as_deref().map(UnsafePushAckOutcome::parse);
    UnsafePushItem {
        id: meta.id.clone(),
        seq: meta.seq,
        source: UnsafePushSource::parse(&meta.source),
        stream: meta.stream.clone(),
        state,
        retained: false,
        received_at: rfc3339_opt(meta.received_at),
        payload_bytes: meta.payload_bytes,
        command_id: meta.command_id,
        message_type: meta.message_type,
        app_message_type: meta.app_message_type,
        classification: meta.classification.clone(),
        reason: meta.reason.clone(),
        system_kind: meta.system_kind.clone(),
        peer_kind: meta.peer_kind.clone(),
        operation_ids: meta.operation_ids.clone(),
        message_id: meta.message_id.clone(),
        acknowledged_at: meta.acknowledged_at.and_then(rfc3339_opt),
        outcome,
    }
}

fn stream_name_for_receipt(receipt: &str) -> &'static str {
    if receipt.contains("openim") {
        "openim"
    } else if receipt.starts_with("moments:") {
        "moments"
    } else {
        "message"
    }
}

impl Core {
    /// Fail with `unsafe_protocol_disabled` if `allowUnsafeProtocol` is off.
    pub(crate) fn require_unsafe_protocol_enabled(&self) -> Result<()> {
        anyhow::ensure!(
            self.allows_unsafe_protocol(),
            codes::UNSAFE_PROTOCOL_DISABLED
        );
        Ok(())
    }

    /// Enqueue a skipped NewSync / OpenIM control into the live unsafe push
    /// inbox when `allowUnsafeProtocol` is enabled (excluding call signaling).
    pub(super) fn enqueue_unsafe_sync_push(
        &self,
        account: &str,
        receipt: &str,
        command: &SyncCommand,
        blocked: &sync_projection::ProjectionBlocked,
    ) -> Result<()> {
        if !self.allows_unsafe_protocol()
            || !sync_projection::SKIPPED_BLOCKERS.contains(&blocked.reason)
        {
            return Ok(());
        }
        let msg_type = blocked.message_type.map(i64::from);
        if is_call_signaling_sync_command(command, msg_type, blocked.system_kind) {
            return Ok(());
        }
        let digest = dedup_digest("sync", receipt);
        let now = chrono::Utc::now().timestamp();
        let stream = stream_name_for_receipt(receipt).to_owned();
        let payload = &command.payload;
        let op_ids: Vec<i64> = blocked
            .operation_ids
            .iter()
            .copied()
            .map(i64::from)
            .collect();
        let enqueued = self.store.enqueue_unsafe_push(
            account,
            &digest,
            |seq, id| UnsafePushStoredMeta {
                id,
                seq,
                source: UnsafePushSource::SyncControl.as_str().to_owned(),
                stream,
                command_id: Some(i64::from(blocked.command_id)),
                message_type: msg_type,
                app_message_type: None,
                classification: Some(blocked.classification.to_owned()),
                reason: Some(blocked.reason.to_owned()),
                system_kind: blocked.system_kind.map(str::to_owned),
                peer_kind: blocked.peer_kind.map(str::to_owned),
                operation_ids: op_ids,
                message_id: None,
                received_at: now,
                payload_bytes: payload.len(),
                acknowledged_at: None,
                outcome: None,
            },
            |raw_key| self.vault.seal(account, raw_key, payload),
        )?;
        if let Some(meta) = enqueued {
            self.unsafe_push_hub.notify(account, meta.seq);
        }
        Ok(())
    }

    /// Enqueue a skipped Moments control or staged reply when enabled.
    pub(crate) fn enqueue_unsafe_moments_push(
        &self,
        account: &str,
        receipt: &str,
        command_id: Option<i32>,
        raw: &[u8],
        classification: &str,
        reason: &str,
    ) -> Result<()> {
        if !self.allows_unsafe_protocol() {
            return Ok(());
        }
        if std::str::from_utf8(raw).is_ok_and(is_call_signaling_xml) {
            return Ok(());
        }
        let digest = dedup_digest("moments", receipt);
        let now = chrono::Utc::now().timestamp();
        let enqueued = self.store.enqueue_unsafe_push(
            account,
            &digest,
            |seq, id| UnsafePushStoredMeta {
                id,
                seq,
                source: UnsafePushSource::MomentsControl.as_str().to_owned(),
                stream: "moments".to_owned(),
                command_id: command_id.map(i64::from),
                message_type: None,
                app_message_type: None,
                classification: Some(classification.to_owned()),
                reason: Some(reason.to_owned()),
                system_kind: None,
                peer_kind: None,
                operation_ids: vec![],
                message_id: None,
                received_at: now,
                payload_bytes: raw.len(),
                acknowledged_at: None,
                outcome: None,
            },
            |raw_key| self.vault.seal(account, raw_key, raw),
        )?;
        if let Some(meta) = enqueued {
            self.unsafe_push_hub.notify(account, meta.seq);
        }
        Ok(())
    }

    /// Enqueue a skipped Favorites sync command when enabled.
    pub(crate) fn enqueue_unsafe_favorite_push(
        &self,
        account: &str,
        hash: &str,
        selector: FavoriteSyncSelector,
        command: &FavoriteSkippedCommand,
    ) -> Result<()> {
        if !self.allows_unsafe_protocol() {
            return Ok(());
        }
        let digest = dedup_digest("favorite", hash);
        let now = chrono::Utc::now().timestamp();
        let classification = format!("favorites_{selector:?}").to_ascii_lowercase();
        let reason = format!("{:?}", command.reason).to_ascii_lowercase();
        let payload = &command.payload;
        let enqueued = self.store.enqueue_unsafe_push(
            account,
            &digest,
            |seq, id| UnsafePushStoredMeta {
                id,
                seq,
                source: UnsafePushSource::FavoriteControl.as_str().to_owned(),
                stream: "favorites".to_owned(),
                command_id: Some(i64::from(command.id)),
                message_type: None,
                app_message_type: None,
                classification: Some(classification),
                reason: Some(reason),
                system_kind: None,
                peer_kind: None,
                operation_ids: vec![],
                message_id: None,
                received_at: now,
                payload_bytes: payload.len(),
                acknowledged_at: None,
                outcome: None,
            },
            |raw_key| self.vault.seal(account, raw_key, payload),
        )?;
        if let Some(meta) = enqueued {
            self.unsafe_push_hub.notify(account, meta.seq);
        }
        Ok(())
    }

    /// Enqueue an incoming saved type-49 message whose payload `normalized_message`
    /// could not parse (so one stream delivers both skipped controls and
    /// unrecognized saved cards, and automatically stops once a future release
    /// learns to parse the subtype).
    pub(crate) fn maybe_enqueue_unsafe_unsupported_message(
        &self,
        account: &str,
        message_id: &str,
        source: &wechat_profile::SourceMessageId,
        message: &AddMessage,
        body: &[u8],
        own_username: &str,
    ) -> Result<()> {
        self.maybe_enqueue_unsafe_unsupported_saved_message(
            account,
            message_id,
            source,
            message.outgoing,
            message.message_type,
            body,
            own_username,
        )
    }

    /// Shared check for direct sync and post-BigXml-expansion incoming type-49 cards.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn maybe_enqueue_unsafe_unsupported_saved_message(
        &self,
        account: &str,
        message_id: &str,
        source: &wechat_profile::SourceMessageId,
        outgoing: bool,
        message_type: i32,
        body: &[u8],
        own_username: &str,
    ) -> Result<()> {
        if !self.allows_unsafe_protocol()
            || outgoing
            || i64::from(message_type) != crate::app_subtypes::MESSAGE_TYPE
        {
            return Ok(());
        }
        if is_call_signaling_xml(&String::from_utf8_lossy(body)) {
            return Ok(());
        }
        let reader = match self.profile_reader(account) {
            Ok(reader) => reader,
            Err(_) => return Ok(()),
        };
        if self
            .ensure_message_not_recalled_with_reader(account, message_id, &reader)
            .is_err()
        {
            return Ok(());
        }
        let stored = match reader.message(source, Some(own_username)) {
            Ok(msg) => msg,
            Err(_) => return Ok(()),
        };
        // Incoming files (49/6), shared stickers (49/8), and upload notices (49/74)
        // are handled by built-in media discovery rather than normalized_message fields.
        let handled_by_media_or_app = crate::quotes::message_app(&stored).is_some_and(|app| {
            app.sticker.is_some() || crate::upload_notices::is_upload_notice(app.subtype)
        }) || stored
            .content
            .text
            .as_deref()
            .is_some_and(|raw| crate::media::discovery::has_discoverable_media(&stored, raw));
        if handled_by_media_or_app {
            return Ok(());
        }
        let app_subtype = stored
            .local_type
            .parse::<u64>()
            .ok()
            .map(|v| v >> 32)
            .filter(|v| *v > 0);
        let normalized = match crate::profile::normalized_message(
            account,
            stored,
            Some(own_username),
            &self.ownership_generation,
        ) {
            Ok(val) => val,
            Err(_) => return Ok(()),
        };
        let parsed = !normalized["body"].is_null()
            || !normalized["link"].is_null()
            || !normalized["summary"].is_null()
            || !normalized["quote"].is_null()
            || !normalized["location"].is_null()
            || !normalized["chatHistory"].is_null();
        if parsed {
            return Ok(());
        }
        let digest = dedup_digest("saved_message", message_id);
        let now = chrono::Utc::now().timestamp();
        let enqueued = self.store.enqueue_unsafe_push(
            account,
            &digest,
            |seq, id| UnsafePushStoredMeta {
                id,
                seq,
                source: UnsafePushSource::UnsupportedMessage.as_str().to_owned(),
                stream: "saved_message".to_owned(),
                command_id: Some(i64::from(ADD_MSG_COMMAND_ID)),
                message_type: Some(i64::from(message_type)),
                app_message_type: app_subtype,
                classification: Some("unsupported_app_message".to_owned()),
                reason: Some("unparsed_saved_app_message".to_owned()),
                system_kind: None,
                peer_kind: None,
                operation_ids: vec![],
                message_id: Some(message_id.to_owned()),
                received_at: now,
                payload_bytes: body.len(),
                acknowledged_at: None,
                outcome: None,
            },
            |raw_key| self.vault.seal(account, raw_key, body),
        )?;
        if let Some(meta) = enqueued {
            self.unsafe_push_hub.notify(account, meta.seq);
        }
        Ok(())
    }

    /// Scrub raw payload bytes and pending status for any `unsupported_message`
    /// push tied to `message_id` when that message is recalled.
    pub(crate) fn scrub_recalled_unsafe_push_for_message(
        &self,
        account: &str,
        message_id: &str,
    ) -> Result<()> {
        let digest = dedup_digest("saved_message", message_id);
        let now = chrono::Utc::now().timestamp();
        let _ = self
            .store
            .scrub_unsafe_push_by_dedup(account, &digest, now)?;
        Ok(())
    }

    fn is_push_message_recalled(&self, account: &str, meta: &UnsafePushStoredMeta) -> Result<bool> {
        let Some(message_id) = meta.message_id.as_deref() else {
            return Ok(false);
        };
        match self.ensure_message_not_recalled(account, message_id) {
            Ok(()) => Ok(false),
            Err(err) if codes::MESSAGE_RECALLED.is_in(&err) => Ok(true),
            Err(_) => Ok(false),
        }
    }

    /// Subscribe to live unsafe push notifications for `account`.
    pub fn subscribe_unsafe_pushes(
        &self,
        account: &str,
    ) -> Result<(
        UnsafePushListenerGuard,
        broadcast::Receiver<u64>,
        UnsafePushStreamHello,
    )> {
        self.require_unsafe_protocol_enabled()?;
        self.store.account(account)?;
        let (guard, rx, listeners) = self.unsafe_push_hub.subscribe(account);
        let (pending_count, evicted_count) = self.store.unsafe_push_counts(account)?;
        Ok((
            guard,
            rx,
            UnsafePushStreamHello {
                listeners,
                pending_count,
                evicted_count,
            },
        ))
    }

    /// List unrecognized push metadata (never raw bytes). Pre-switch retained
    /// skipped controls are excluded unless `include_retained` is true.
    pub fn list_unsafe_pushes(
        &self,
        account: &str,
        query: &UnsafePushListQuery,
    ) -> Result<UnsafePushListResponse> {
        self.require_unsafe_protocol_enabled()?;
        self.store.account(account)?;
        let state = query.state.unwrap_or_default();
        let limit = query.limit.unwrap_or(100);
        if limit == 0 || limit > 512 {
            bail!(codes::INVALID_LIMIT);
        }
        let after_seq = match query.cursor.as_deref() {
            None => None,
            Some(raw) => {
                if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
                    bail!(codes::INVALID_CURSOR);
                }
                Some(
                    raw.parse::<u64>()
                        .map_err(|_| anyhow::anyhow!(codes::INVALID_CURSOR))?,
                )
            }
        };
        let page =
            self.store
                .list_unsafe_pushes(account, state.to_store_filter(), after_seq, limit)?;
        let next_cursor = page
            .has_more
            .then(|| {
                page.items
                    .last()
                    .map(|m| m.seq)
                    .or(page.last_scanned_seq)
                    .map(|seq| seq.to_string())
            })
            .flatten();
        let mut items: Vec<UnsafePushItem> = page.items.iter().map(stored_meta_to_item).collect();
        let mut retained_truncated = false;
        if query.include_retained.unwrap_or(false) && after_seq.is_none() {
            let retained_budget = limit.saturating_sub(items.len());
            retained_truncated =
                self.append_retained_pushes(account, &mut items, retained_budget)?;
        }
        let (pending_count, evicted_count) = self.store.unsafe_push_counts(account)?;
        Ok(UnsafePushListResponse {
            items,
            next_cursor,
            pending_count,
            evicted_count,
            retained_truncated,
        })
    }

    /// Decrypt and return one live or pre-switch retained push.
    pub fn get_unsafe_push(&self, account: &str, id: &str) -> Result<UnsafePushDetailResponse> {
        self.require_unsafe_protocol_enabled()?;
        self.store.account(account)?;
        if let Some(seq) = parse_unsafe_push_id(id) {
            if let Some(meta) = self.store.get_unsafe_push_meta(account, seq)? {
                if self.is_push_message_recalled(account, &meta)? {
                    let now = chrono::Utc::now().timestamp();
                    let _ = self.store.scrub_unsafe_push_raw(account, seq, now);
                    bail!(codes::MESSAGE_RECALLED);
                }
            }
            let Some((meta, raw_key, sealed_raw)) = self.store.get_unsafe_push(account, seq)?
            else {
                if self.store.unsafe_push_seq_was_issued(account, seq)? {
                    bail!(codes::UNSAFE_PUSH_EXPIRED);
                }
                bail!(codes::UNSAFE_PUSH_NOT_FOUND);
            };
            let raw = self.vault.open_record(account, &raw_key, &sealed_raw)?;
            let payload_base64 = base64::engine::general_purpose::STANDARD.encode(raw.as_slice());
            return Ok(UnsafePushDetailResponse {
                item: stored_meta_to_item(&meta),
                payload_base64,
                payload_omitted: false,
            });
        }
        if id.starts_with(RETAINED_SYNC_PREFIX) {
            return self.get_retained_sync_push(account, id);
        }
        if let Some(hash) = id.strip_prefix(RETAINED_FAV_PREFIX) {
            return self.get_retained_favorite_push(account, hash);
        }
        bail!(codes::UNSAFE_PUSH_NOT_FOUND);
    }

    /// Build one SSE stream event for a pending push, omitting payloads over 512 KiB.
    pub fn unsafe_push_stream_event(
        &self,
        account: &str,
        seq: u64,
    ) -> Result<Option<UnsafePushStreamEvent>> {
        self.require_unsafe_protocol_enabled()?;
        let Some((meta, raw_key, sealed_raw)) = self.store.get_unsafe_push(account, seq)? else {
            return Ok(None);
        };
        if meta.acknowledged_at.is_some() {
            return Ok(None);
        }
        if self.is_push_message_recalled(account, &meta)? {
            let now = chrono::Utc::now().timestamp();
            let _ = self.store.scrub_unsafe_push_raw(account, seq, now);
            return Ok(None);
        }
        let item = stored_meta_to_item(&meta);
        if meta.payload_bytes > MAX_UNSAFE_PUSH_SSE_INLINE_BYTES {
            return Ok(Some(UnsafePushStreamEvent {
                item,
                payload_base64: None,
                payload_omitted: true,
            }));
        }
        let raw = self.vault.open_record(account, &raw_key, &sealed_raw)?;
        let payload_base64 = base64::engine::general_purpose::STANDARD.encode(raw.as_slice());
        Ok(Some(UnsafePushStreamEvent {
            item,
            payload_base64: Some(payload_base64),
            payload_omitted: false,
        }))
    }

    /// Fetch pending pushes strictly after `after_seq` as SSE stream events,
    /// returning raw scan progress so concurrent acks/evictions never stall replay.
    pub fn pending_unsafe_push_events(
        &self,
        account: &str,
        after_seq: Option<u64>,
        limit: usize,
    ) -> Result<UnsafePushStreamBatch> {
        self.require_unsafe_protocol_enabled()?;
        let page = self.store.list_unsafe_pushes(
            account,
            wechat_store::UnsafePushStateFilter::Pending,
            after_seq,
            limit,
        )?;
        let mut events = Vec::with_capacity(page.items.len());
        for meta in page.items {
            if let Some(ev) = self.unsafe_push_stream_event(account, meta.seq)? {
                events.push(ev);
            }
        }
        Ok(UnsafePushStreamBatch {
            events,
            last_scanned_seq: page.last_scanned_seq,
            has_more: page.has_more,
        })
    }

    /// Return the current pending count for an account (used on `caught_up` SSE frames).
    pub fn unsafe_push_pending_count(&self, account: &str) -> Result<u64> {
        self.require_unsafe_protocol_enabled()?;
        Ok(self.store.unsafe_push_counts(account)?.0)
    }

    /// Explicitly mark one live push acknowledged (idempotent).
    pub fn ack_unsafe_push(
        &self,
        account: &str,
        id: &str,
        outcome: UnsafePushAckOutcome,
    ) -> Result<UnsafePushAckResponse> {
        self.require_unsafe_protocol_enabled()?;
        self.store.account(account)?;
        let seq = parse_unsafe_push_id(id)
            .ok_or_else(|| anyhow::anyhow!(codes::UNSAFE_PUSH_NOT_FOUND))?;
        let now = chrono::Utc::now().timestamp();
        let Some(meta) = self
            .store
            .ack_unsafe_push(account, seq, outcome.as_str(), now)?
        else {
            if self.store.unsafe_push_seq_was_issued(account, seq)? {
                bail!(codes::UNSAFE_PUSH_EXPIRED);
            }
            bail!(codes::UNSAFE_PUSH_NOT_FOUND);
        };
        let recorded_outcome = meta
            .outcome
            .as_deref()
            .map(UnsafePushAckOutcome::parse)
            .unwrap_or(outcome);
        let acknowledged_at = meta
            .acknowledged_at
            .and_then(rfc3339_opt)
            .unwrap_or_else(|| chrono::Utc::now().to_rfc3339());
        Ok(UnsafePushAckResponse {
            id: meta.id,
            state: UnsafePushItemState::Handled,
            outcome: recorded_outcome,
            acknowledged_at,
        })
    }

    /// Read raw stored XML/content of a saved non-call message.
    /// Refuses recalled messages, type-50 call records, and VoIP signaling XML.
    pub fn read_unsafe_message_raw(
        &self,
        account: &str,
        id: &str,
    ) -> Result<UnsafeMessageRawResponse> {
        self.require_unsafe_protocol_enabled()?;
        self.store.account(account)?;
        let _ = crate::profile::source_message_id(id).context(codes::MESSAGE_NOT_FOUND)?;
        let reader = self.profile_reader_owned(account)?;
        let own = self.profile_username(account)?;
        let msg = Self::saved_message(&reader, id, own.as_deref())?;
        self.ensure_message_not_recalled_with_reader(account, id, &reader)?;

        let content_base64 = if msg.content.text.is_none() {
            match msg.raw_fields.get("message_content") {
                Some(wechat_profile::SqlValue::Blob(b64))
                | Some(wechat_profile::SqlValue::TextBytes(b64)) => Some(b64.clone()),
                _ => None,
            }
        } else {
            None
        };
        let binary_is_call = content_base64
            .as_deref()
            .and_then(|b64| base64::engine::general_purpose::STANDARD.decode(b64).ok())
            .is_some_and(|raw| is_call_signaling_xml(&String::from_utf8_lossy(&raw)));

        if msg.message_type == i64::from(crate::call_records::CALL_RECORD_TYPE)
            || msg
                .content
                .text
                .as_deref()
                .is_some_and(is_call_signaling_xml)
            || msg
                .source
                .text
                .as_deref()
                .is_some_and(is_call_signaling_xml)
            || binary_is_call
        {
            bail!(codes::UNSAFE_MESSAGE_RAW_UNAVAILABLE);
        }

        Ok(UnsafeMessageRawResponse {
            message_id: id.to_owned(),
            thread_id: msg.peer,
            sender: msg.sender,
            outgoing: msg.outgoing,
            message_type: msg.message_type,
            local_type: msg.local_type,
            server_id: msg.server_message_id,
            create_time: msg.create_time,
            content_text: msg.content.text,
            content_base64,
            source: msg.source.text,
        })
    }
}

#[cfg(test)]
#[path = "unsafe_pushes_tests.rs"]
mod tests;
