//! Download validation, message classification, and preview construction.
use super::{
    candidates::{
        asset_byte_estimate, build_candidate_chain, compute_original_upgrade,
        select_viable_candidates, AssetCandidate,
    },
    render::{
        assign_archive_paths, build_suggested_filename, render_messages_txt, render_text_message,
    },
    types::*,
};
use crate::app_subtypes;
use crate::{Core, LinkCard, LocationCard, MessageSummary};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const MSG_TYPE_TEXT: i64 = 1;
pub(crate) const MSG_TYPE_IMAGE: i64 = 3;
pub(crate) const MSG_TYPE_VOICE: i64 = 34;
pub(crate) const MSG_TYPE_CONTACT_CARD: i64 = 42;
pub(crate) const MSG_TYPE_VIDEO: i64 = 43;
pub(crate) const MSG_TYPE_STICKER: i64 = 47;
pub(crate) const MSG_TYPE_LOCATION: i64 = 48;
pub(crate) const MSG_TYPE_WECOM_CONTACT_CARD: i64 = 66;
pub(crate) const MSG_TYPE_APP: i64 = crate::app_subtypes::MESSAGE_TYPE;
pub(crate) const MSG_TYPE_SYSTEM_MIN: i64 = 10000;
pub(crate) const MSG_TYPE_RECALLED_SYS: i64 = 10002;

/// Subset of normalized message fields read from `Core::normalize_recalled_batch`.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NormalizedMessageView {
    pub sender_id: Option<String>,
    #[serde(rename = "type")]
    pub message_type: i64,
    #[serde(default)]
    pub app_message_type: Option<i32>,
    #[serde(default)]
    pub direction: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub link: Option<LinkCard>,
    #[serde(default)]
    pub location: Option<LocationCard>,
    #[serde(default)]
    pub summary: Option<MessageSummary>,
    #[serde(default)]
    pub quote: Option<NormalizedQuoteView>,
    #[serde(default)]
    pub recall: Option<serde_json::Value>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NormalizedQuoteView {
    pub sender_name: Option<String>,
    pub body: Option<String>,
}

/// Resolved per-message plan used by both preview and live download execution.
#[derive(Clone, Debug)]
pub(crate) struct PlannedMessage {
    pub message_id: String,
    pub create_time: i64,
    pub sender_label: String,
    pub created_at_label: String,
    pub kind: DownloadItemKind,
    pub text_block: Option<String>,
    pub requested_variant: DownloadVariant,
    /// Ordered remaining candidates; index 0 is the active attempt.
    pub candidates: Vec<AssetCandidate>,
    pub initial_state: DownloadItemState,
    pub initial_reason: Option<DownloadItemReason>,
    pub archive_path: Option<String>,
}

/// Complete resolved plan for a download request.
#[derive(Clone, Debug)]
pub(crate) struct DownloadPlan {
    pub account_id: String,
    pub quality: DownloadQuality,
    pub packaging: DownloadPackaging,
    pub suggested_filename: String,
    pub chat_label: String,
    pub includes_text_file: bool,
    pub has_media: bool,
    pub messages: Vec<PlannedMessage>,
    pub original_upgrade: DownloadOriginalUpgrade,
}

pub(crate) fn classify_message_kind(
    message_type: i64,
    app_message_type: Option<i32>,
) -> DownloadItemKind {
    match message_type {
        MSG_TYPE_TEXT => DownloadItemKind::Text,
        MSG_TYPE_IMAGE => DownloadItemKind::Image,
        MSG_TYPE_VIDEO => DownloadItemKind::Video,
        MSG_TYPE_VOICE => DownloadItemKind::Voice,
        MSG_TYPE_STICKER => DownloadItemKind::Sticker,
        MSG_TYPE_APP => match app_message_type {
            Some(app_subtypes::FILE) => DownloadItemKind::File,
            Some(app_subtypes::STICKER) => DownloadItemKind::Sticker,
            Some(app_subtypes::CHANNELS_VIDEO) => DownloadItemKind::Video,
            _ => DownloadItemKind::Text,
        },
        _ => DownloadItemKind::Text,
    }
}

type LoadedMessages = (
    Vec<(usize, String, wechat_profile::Message)>,
    BTreeSet<String>,
);

fn load_and_validate_messages(
    core: &Core,
    account: &str,
    reader: &wechat_profile::ProfileReader,
    own: Option<&str>,
    request: &MessageDownloadRequest,
) -> std::result::Result<LoadedMessages, DownloadError> {
    let mut parsed_ids = Vec::with_capacity(request.message_ids.len());
    let mut seen_sources = BTreeSet::new();
    for opaque_id in &request.message_ids {
        let source_id =
            crate::source_message_id(opaque_id).map_err(|_| DownloadError::InvalidRequest)?;
        if !seen_sources.insert(source_id.clone()) {
            return Err(DownloadError::InvalidRequest);
        }
        parsed_ids.push((opaque_id.clone(), source_id));
    }
    let sources: Vec<wechat_profile::SourceMessageId> =
        parsed_ids.iter().map(|(_, s)| s.clone()).collect();
    let loaded = reader
        .messages_by_ids(&sources, own)
        .map_err(|err| match err {
            wechat_profile::ProfileError::InvalidQuery => DownloadError::InvalidRequest,
            other => DownloadError::Internal(other.to_string()),
        })?;
    let mut by_source: BTreeMap<wechat_profile::SourceMessageId, wechat_profile::Message> = loaded
        .into_iter()
        .map(|msg| (msg.id.clone(), msg))
        .collect();

    let mut raw_messages = Vec::with_capacity(parsed_ids.len());
    let mut threads = BTreeSet::new();
    for (req_idx, (opaque_id, source_id)) in parsed_ids.into_iter().enumerate() {
        let msg = by_source
            .remove(&source_id)
            .ok_or(DownloadError::MessageNotFound)?;
        let peer = msg
            .peer
            .as_deref()
            .filter(|p| !p.is_empty())
            .ok_or(DownloadError::MessageNotFound)?
            .to_owned();
        if let Some(expected) = request.source_thread_id.as_deref() {
            if peer != expected {
                return Err(DownloadError::SourceThreadMismatch);
            }
        }
        if msg.message_type == MSG_TYPE_RECALLED_SYS {
            return Err(DownloadError::MessageRecalled);
        }
        if let Some(sid) = msg.server_message_id.as_deref() {
            let recalled = core
                .store
                .recall_marker(account, &peer, sid)
                .map_err(|e| DownloadError::Internal(e.to_string()))?
                .is_some();
            if recalled {
                return Err(DownloadError::MessageRecalled);
            }
        }
        if msg.message_type >= MSG_TYPE_SYSTEM_MIN {
            return Err(DownloadError::UnsupportedMessage);
        }
        threads.insert(peer);
        raw_messages.push((req_idx, opaque_id, msg));
    }
    raw_messages.sort_by_key(|(idx, _, m)| (m.create_time, *idx));
    Ok((raw_messages, threads))
}

/// Validates input, reads selected messages from the profile, and builds a complete `DownloadPlan`.
pub(crate) fn build_download_plan(
    core: &Core,
    account: &str,
    request: &MessageDownloadRequest,
    allow_media: bool,
) -> std::result::Result<DownloadPlan, DownloadError> {
    validate_request(request)?;
    core.store
        .account(account)
        .map_err(|_| DownloadError::AccountNotFound)?;
    let reader = core
        .profile_reader_owned(account)
        .map_err(|e| DownloadError::Internal(e.to_string()))?;
    let own = core
        .profile_username(account)
        .map_err(|e| DownloadError::Internal(e.to_string()))?;
    let network_suspended = core
        .media_network_suspended(account)
        .map_err(|e| DownloadError::Internal(e.to_string()))?;

    let (raw_messages, threads) =
        load_and_validate_messages(core, account, &reader, own.as_deref(), request)?;
    let profile_msgs: Vec<wechat_profile::Message> =
        raw_messages.iter().map(|(_, _, m)| m.clone()).collect();
    let normalized_values: Vec<serde_json::Value> = core
        .normalize_recalled_batch(account, profile_msgs, own.as_deref(), &reader)
        .map_err(|e| DownloadError::Internal(e.to_string()))?
        .collect::<anyhow::Result<Vec<_>>>()
        .map_err(|e| DownloadError::Internal(e.to_string()))?;

    let mut sender_cache = BTreeMap::<String, String>::new();
    let mut planned = Vec::with_capacity(raw_messages.len());
    let mut has_media = false;
    let mut upgradable_count = 0u32;
    let mut additional_bytes = 0u64;
    let mut upgrade_unknown = 0u32;

    let quality = request.effective_quality();
    let cached_only = request.is_cached_only();
    for ((_, opaque_id, raw_msg), norm_val) in raw_messages.into_iter().zip(normalized_values) {
        let view: NormalizedMessageView =
            serde_json::from_value(norm_val).map_err(|e| DownloadError::Internal(e.to_string()))?;
        if view.recall.is_some() {
            return Err(DownloadError::MessageRecalled);
        }
        let kind = classify_message_kind(view.message_type, view.app_message_type);
        if kind != DownloadItemKind::Text {
            has_media = true;
            if !allow_media {
                return Err(DownloadError::MediaScopeRequired);
            }
        }
        let sender_label = resolve_sender_label(&reader, &mut sender_cache, &view);
        let created_at_label =
            format_message_timestamp(raw_msg.create_time, view.created_at.as_deref());
        let (requested_variant, candidates, initial_state, initial_reason, text_block) =
            if kind == DownloadItemKind::Text {
                let rendered = render_text_message(&view);
                (
                    DownloadVariant::Text,
                    Vec::new(),
                    DownloadItemState::Ready,
                    None,
                    Some(rendered),
                )
            } else {
                let assets = core
                    .media_assets(account, &opaque_id)
                    .map_err(|e| DownloadError::Internal(e.to_string()))?;
                let (u_cnt, u_add, u_unk) =
                    compute_original_upgrade(kind, &assets, cached_only, network_suspended);
                upgradable_count += u_cnt;
                additional_bytes = additional_bytes.saturating_add(u_add);
                upgrade_unknown += u_unk;
                let (req_var, chain) = build_candidate_chain(kind, quality, &assets);
                let (viable, state, reason) =
                    select_viable_candidates(req_var, chain, cached_only, network_suspended);
                (req_var, viable, state, reason, None)
            };

        planned.push(PlannedMessage {
            message_id: opaque_id,
            create_time: raw_msg.create_time,
            sender_label,
            created_at_label,
            kind,
            text_block,
            requested_variant,
            candidates,
            initial_state,
            initial_reason,
            archive_path: None,
        });
    }

    let chat_label = resolve_chat_label(&reader, &threads);
    let packaging = if planned.len() == 1 {
        DownloadPackaging::SingleFile
    } else {
        DownloadPackaging::Zip
    };
    let includes_text_file = packaging == DownloadPackaging::Zip
        && planned.iter().any(|m| m.kind == DownloadItemKind::Text);
    assign_archive_paths(&mut planned, packaging);
    let suggested_filename = build_suggested_filename(&planned, packaging, &chat_label);

    Ok(DownloadPlan {
        account_id: account.to_owned(),
        quality,
        packaging,
        suggested_filename,
        chat_label,
        includes_text_file,
        has_media,
        messages: planned,
        original_upgrade: DownloadOriginalUpgrade {
            upgradable_count,
            additional_bytes,
            unknown_size_count: upgrade_unknown,
        },
    })
}

fn validate_request(request: &MessageDownloadRequest) -> std::result::Result<(), DownloadError> {
    if request.message_ids.is_empty() || request.message_ids.len() > MAX_DOWNLOAD_MESSAGES {
        return Err(DownloadError::InvalidRequest);
    }
    let mut seen = BTreeSet::new();
    for id in &request.message_ids {
        if id.is_empty()
            || id.len() > MAX_DOWNLOAD_MESSAGE_ID_BYTES
            || id.chars().any(char::is_control)
            || !seen.insert(id.as_str())
        {
            return Err(DownloadError::InvalidRequest);
        }
    }
    if let Some(thread) = request.source_thread_id.as_deref() {
        if thread.is_empty() || thread.len() > 256 || thread.chars().any(char::is_control) {
            return Err(DownloadError::InvalidRequest);
        }
    }
    Ok(())
}

fn resolve_sender_label(
    reader: &wechat_profile::ProfileReader,
    cache: &mut BTreeMap<String, String>,
    view: &NormalizedMessageView,
) -> String {
    if view.direction.as_deref() == Some("outgoing") && view.sender_id.is_none() {
        return "Me".into();
    }
    let Some(sender) = view.sender_id.as_deref().filter(|s| !s.is_empty()) else {
        return "Unknown".into();
    };
    if let Some(found) = cache.get(sender) {
        return found.clone();
    }
    let label = reader
        .contact(sender)
        .ok()
        .and_then(|c| {
            c.remark
                .filter(|s| !s.trim().is_empty())
                .or(c.nickname.filter(|s| !s.trim().is_empty()))
                .or_else(|| (!c.label.trim().is_empty()).then_some(c.label))
        })
        .unwrap_or_else(|| sender.to_owned());
    cache.insert(sender.to_owned(), label.clone());
    label
}

fn resolve_chat_label(
    reader: &wechat_profile::ProfileReader,
    threads: &BTreeSet<String>,
) -> String {
    if threads.len() != 1 {
        return "Selected Messages".into();
    }
    let thread_id = threads.iter().next().expect("non-empty thread set");
    reader
        .contact(thread_id)
        .ok()
        .and_then(|c| {
            c.remark
                .filter(|s| !s.trim().is_empty())
                .or(c.nickname.filter(|s| !s.trim().is_empty()))
                .or_else(|| (!c.label.trim().is_empty()).then_some(c.label))
        })
        .unwrap_or_else(|| thread_id.clone())
}

fn format_message_timestamp(create_time: i64, rfc3339: Option<&str>) -> String {
    if let Some(dt) = chrono::DateTime::from_timestamp(create_time, 0) {
        return dt.format("%Y-%m-%d %H:%M:%S UTC").to_string();
    }
    rfc3339.unwrap_or("unknown-time").to_owned()
}

/// Converts a `DownloadPlan` into a side-effect-free `MessageDownloadPreview`.
pub(crate) fn plan_to_preview(plan: &DownloadPlan) -> MessageDownloadPreview {
    let now_str = chrono::Utc::now().to_rfc3339();
    let placeholder_items: Vec<MessageDownloadItem> = plan
        .messages
        .iter()
        .map(|msg| planned_item_preview(msg, None))
        .collect();
    let has_text_output = plan.includes_text_file
        || (plan.packaging == DownloadPackaging::SingleFile
            && plan
                .messages
                .first()
                .is_some_and(|m| m.kind == DownloadItemKind::Text));
    let text_bytes = has_text_output
        .then(|| render_messages_txt(plan, &placeholder_items, &now_str).len() as u64);

    let mut text_counted = false;
    let items: Vec<MessageDownloadItem> = plan
        .messages
        .iter()
        .map(|msg| {
            let override_bytes = if msg.kind == DownloadItemKind::Text {
                if !text_counted {
                    text_counted = true;
                    text_bytes
                } else {
                    Some(0)
                }
            } else {
                None
            };
            planned_item_preview(msg, override_bytes)
        })
        .collect();

    let summary = summarize_items(&items);
    MessageDownloadPreview {
        suggested_filename: plan.suggested_filename.clone(),
        packaging: plan.packaging,
        quality: plan.quality,
        includes_text_file: plan.includes_text_file,
        summary,
        original_upgrade: plan.original_upgrade.clone(),
        items,
    }
}

fn planned_item_preview(
    msg: &PlannedMessage,
    text_bytes_override: Option<u64>,
) -> MessageDownloadItem {
    if msg.kind == DownloadItemKind::Text {
        let len = text_bytes_override
            .unwrap_or_else(|| msg.text_block.as_deref().map_or(0, |s| s.len() as u64));
        return MessageDownloadItem {
            message_id: msg.message_id.clone(),
            kind: msg.kind,
            archive_path: msg.archive_path.clone(),
            requested_variant: DownloadVariant::Text,
            resolved_variant: Some(DownloadVariant::Text),
            fallback_reason: None,
            state: DownloadItemState::Ready,
            estimated_bytes: Some(len),
            size_known: true,
            actual_bytes: Some(len),
            completed_bytes: len,
            asset_id: None,
            job_id: None,
            reason: None,
        };
    }
    if let Some(active) = msg.candidates.first() {
        let est = asset_byte_estimate(&active.asset, active.use_preview);
        let ready = matches!(
            msg.initial_state,
            DownloadItemState::Ready | DownloadItemState::FallbackReady
        );
        MessageDownloadItem {
            message_id: msg.message_id.clone(),
            kind: msg.kind,
            archive_path: msg.archive_path.clone(),
            requested_variant: msg.requested_variant,
            resolved_variant: Some(active.variant),
            fallback_reason: active.fallback_reason,
            state: msg.initial_state,
            estimated_bytes: est,
            size_known: est.is_some(),
            actual_bytes: ready.then_some(est).flatten(),
            completed_bytes: if ready { est.unwrap_or(0) } else { 0 },
            asset_id: Some(active.asset.id.clone()),
            job_id: active.asset.job_id.clone(),
            reason: None,
        }
    } else {
        MessageDownloadItem {
            message_id: msg.message_id.clone(),
            kind: msg.kind,
            archive_path: None,
            requested_variant: msg.requested_variant,
            resolved_variant: None,
            fallback_reason: None,
            state: msg.initial_state,
            estimated_bytes: None,
            size_known: true,
            actual_bytes: None,
            completed_bytes: 0,
            asset_id: None,
            job_id: None,
            reason: msg.initial_reason,
        }
    }
}

/// Computes aggregate counts and byte totals from per-item states.
pub(crate) fn summarize_items(items: &[MessageDownloadItem]) -> MessageDownloadSummary {
    let mut included = 0u32;
    let mut skipped = 0u32;
    let mut failed = 0u32;
    let mut fallback = 0u32;
    let mut cached_bytes = 0u64;
    let mut fetch_bytes = 0u64;
    let mut unknown_size = 0u32;
    let mut fetch_count = 0u32;
    for item in items {
        match item.state {
            DownloadItemState::Skipped | DownloadItemState::Cancelled => skipped += 1,
            DownloadItemState::Failed => failed += 1,
            DownloadItemState::Ready | DownloadItemState::FallbackReady => {
                included += 1;
                if item.state == DownloadItemState::FallbackReady {
                    fallback += 1;
                }
                let bytes = item.actual_bytes.or(item.estimated_bytes).unwrap_or(0);
                cached_bytes = cached_bytes.saturating_add(bytes);
            }
            DownloadItemState::NeedsFetch
            | DownloadItemState::Queued
            | DownloadItemState::Downloading => {
                included += 1;
                fetch_count += 1;
                if item.fallback_reason.is_some() {
                    fallback += 1;
                }
                match item.estimated_bytes {
                    Some(b) => fetch_bytes = fetch_bytes.saturating_add(b),
                    None => unknown_size += 1,
                }
            }
        }
    }
    MessageDownloadSummary {
        total_items: items.len() as u32,
        included_items: included,
        skipped_items: skipped,
        failed_items: failed,
        fallback_items: fallback,
        cached_bytes,
        fetch_bytes,
        unknown_size_count: unknown_size,
        fetch_count,
    }
}
