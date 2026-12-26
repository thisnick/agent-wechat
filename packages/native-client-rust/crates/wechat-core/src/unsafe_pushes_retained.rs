//! Read-only inspection of pre-switch retained skipped controls (`includeRetained=true`)
//! for `/v1/accounts/{a}/unsafe/pushes`. Call signaling is strictly filtered out.

use super::{
    dedup_digest, is_call_signaling_metadata, is_call_signaling_raw_bytes, retained_fav_id,
    retained_sync_id, stream_name_for_receipt,
};
use crate::runtime::Core;
use crate::unsafe_pushes_types::*;
use anyhow::{bail, Result};
use base64::Engine as _;
use serde::Deserialize;
use wechat_error::codes;
use wechat_protocol::favorites::{FavoriteSkippedCommand, FavoriteSyncSelector};

/// Typed shape of the non-sensitive JSON metadata stored under `skipped-control:`.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SkippedControlMeta {
    #[serde(default)]
    command_id: Option<i64>,
    #[serde(default)]
    message_type: Option<i64>,
    #[serde(default)]
    classification: Option<String>,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    system_kind: Option<String>,
    #[serde(default)]
    peer_kind: Option<String>,
    #[serde(default)]
    operation_ids: Vec<i64>,
}

/// True when a `skipped-control:` row represents a genuinely unhandled sync or
/// Moments command (never built-in handled skips such as
/// `file_upload_notice_superseded` or `message_already_in_profile`).
fn is_unhandled_retained_sync(receipt: &str, reason: Option<&str>) -> bool {
    receipt.starts_with("moments:")
        || reason.is_some_and(|r| crate::sync_projection::SKIPPED_BLOCKERS.contains(&r))
}

impl Core {
    pub(super) fn append_retained_pushes(
        &self,
        account: &str,
        items: &mut Vec<UnsafePushItem>,
        max_retained: usize,
    ) -> Result<bool> {
        let mut added = 0usize;
        let sync_rows = self.store.list_retained_skipped_controls(account, 513)?;
        let sync_scan_capped = sync_rows.len() > 512;
        for (receipt, label_bytes) in sync_rows.into_iter().take(512) {
            let sync_digest = dedup_digest("sync", &receipt);
            let moments_digest = dedup_digest("moments", &receipt);
            if self.store.has_unsafe_push_dedup(account, &sync_digest)?
                || self.store.has_unsafe_push_dedup(account, &moments_digest)?
            {
                continue;
            }
            let label: SkippedControlMeta =
                serde_json::from_slice(&label_bytes).unwrap_or_default();
            if !is_unhandled_retained_sync(&receipt, label.reason.as_deref()) {
                continue;
            }
            if is_call_signaling_metadata(label.message_type, label.system_kind.as_deref()) {
                continue;
            }
            let raw_key = format!("sync-control:{receipt}");
            let Some(sealed) = self.store.runtime(account, &raw_key)? else {
                continue;
            };
            let raw = match self.vault.open_record(account, &raw_key, &sealed) {
                Ok(raw) => raw,
                Err(_) => continue,
            };
            if is_call_signaling_raw_bytes(label.command_id, &raw) {
                continue;
            }
            if added >= max_retained {
                return Ok(true);
            }
            items.push(retained_sync_item(
                retained_sync_id(&receipt),
                &receipt,
                label,
                raw.len(),
            ));
            added += 1;
        }

        let fav_rows = self.store.list_retained_favorite_skips(account, 513)?;
        let fav_scan_capped = fav_rows.len() > 512;
        for (hash, sealed) in fav_rows.into_iter().take(512) {
            let fav_digest = dedup_digest("favorite", &hash);
            if self.store.has_unsafe_push_dedup(account, &fav_digest)? {
                continue;
            }
            let key = format!("favorite-skipped:{hash}");
            let opened = match self.vault.open_record(account, &key, &sealed) {
                Ok(opened) => opened,
                Err(_) => continue,
            };
            let Ok((selector, command)) =
                serde_json::from_slice::<(FavoriteSyncSelector, FavoriteSkippedCommand)>(&opened)
            else {
                continue;
            };
            if added >= max_retained {
                return Ok(true);
            }
            items.push(retained_fav_item(&hash, selector, &command));
            added += 1;
        }
        Ok(sync_scan_capped || fav_scan_capped)
    }

    pub(super) fn get_retained_sync_push(
        &self,
        account: &str,
        id: &str,
    ) -> Result<UnsafePushDetailResponse> {
        for (receipt, label_bytes) in self.store.list_retained_skipped_controls(account, 512)? {
            if retained_sync_id(&receipt) != id {
                continue;
            }
            let label: SkippedControlMeta =
                serde_json::from_slice(&label_bytes).unwrap_or_default();
            if !is_unhandled_retained_sync(&receipt, label.reason.as_deref()) {
                bail!(codes::UNSAFE_PUSH_NOT_FOUND);
            }
            if is_call_signaling_metadata(label.message_type, label.system_kind.as_deref()) {
                bail!(codes::UNSAFE_PUSH_NOT_FOUND);
            }
            let raw_key = format!("sync-control:{receipt}");
            let sealed = self
                .store
                .runtime(account, &raw_key)?
                .ok_or_else(|| anyhow::anyhow!(codes::UNSAFE_PUSH_EXPIRED))?;
            let raw = self.vault.open_record(account, &raw_key, &sealed)?;
            if is_call_signaling_raw_bytes(label.command_id, &raw) {
                bail!(codes::UNSAFE_PUSH_NOT_FOUND);
            }
            let payload_base64 = base64::engine::general_purpose::STANDARD.encode(raw.as_slice());
            return Ok(UnsafePushDetailResponse {
                item: retained_sync_item(id.to_owned(), &receipt, label, raw.len()),
                payload_base64,
                payload_omitted: false,
            });
        }
        bail!(codes::UNSAFE_PUSH_NOT_FOUND);
    }

    pub(super) fn get_retained_favorite_push(
        &self,
        account: &str,
        hash: &str,
    ) -> Result<UnsafePushDetailResponse> {
        if hash.len() != 64 || !hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            bail!(codes::UNSAFE_PUSH_NOT_FOUND);
        }
        let key = format!("favorite-skipped:{hash}");
        let sealed = self
            .store
            .runtime(account, &key)?
            .ok_or_else(|| anyhow::anyhow!(codes::UNSAFE_PUSH_NOT_FOUND))?;
        let opened = self.vault.open_record(account, &key, &sealed)?;
        let (selector, command): (FavoriteSyncSelector, FavoriteSkippedCommand) =
            serde_json::from_slice(&opened)
                .map_err(|_| anyhow::anyhow!("corrupt retained favorite push entry"))?;
        let payload_base64 = base64::engine::general_purpose::STANDARD.encode(&command.payload);
        Ok(UnsafePushDetailResponse {
            item: retained_fav_item(hash, selector, &command),
            payload_base64,
            payload_omitted: false,
        })
    }
}

fn retained_sync_item(
    id: String,
    receipt: &str,
    label: SkippedControlMeta,
    payload_bytes: usize,
) -> UnsafePushItem {
    UnsafePushItem {
        id,
        seq: 0,
        source: UnsafePushSource::RetainedSyncControl,
        stream: stream_name_for_receipt(receipt).to_owned(),
        state: UnsafePushItemState::Retained,
        retained: true,
        received_at: None,
        payload_bytes,
        command_id: label.command_id,
        message_type: label.message_type,
        app_message_type: None,
        classification: label.classification,
        reason: label.reason,
        system_kind: label.system_kind,
        peer_kind: label.peer_kind,
        operation_ids: label.operation_ids,
        message_id: None,
        acknowledged_at: None,
        outcome: None,
    }
}

fn retained_fav_item(
    hash: &str,
    selector: FavoriteSyncSelector,
    command: &FavoriteSkippedCommand,
) -> UnsafePushItem {
    UnsafePushItem {
        id: retained_fav_id(hash),
        seq: 0,
        source: UnsafePushSource::RetainedFavoriteControl,
        stream: "favorites".to_owned(),
        state: UnsafePushItemState::Retained,
        retained: true,
        received_at: None,
        payload_bytes: command.payload.len(),
        command_id: Some(i64::from(command.id)),
        message_type: None,
        app_message_type: None,
        classification: Some(format!("favorites_{selector:?}").to_ascii_lowercase()),
        reason: Some(format!("{:?}", command.reason).to_ascii_lowercase()),
        system_kind: None,
        peer_kind: None,
        operation_ids: vec![],
        message_id: None,
        acknowledged_at: None,
        outcome: None,
    }
}
