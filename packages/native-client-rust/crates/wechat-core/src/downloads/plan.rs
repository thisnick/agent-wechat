//! Download validation, message classification, variant fallback planning, and text/manifest rendering.
use super::types::*;
use crate::{
    Core, LinkCard, LocationCard, MediaAsset, MediaKind, MediaVariant, MessageSummary,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const MSG_TYPE_TEXT: i64 = 1;
pub(crate) const MSG_TYPE_IMAGE: i64 = 3;
pub(crate) const MSG_TYPE_VOICE: i64 = 34;
pub(crate) const MSG_TYPE_VIDEO: i64 = 43;
pub(crate) const MSG_TYPE_STICKER: i64 = 47;
pub(crate) const MSG_TYPE_APP: i64 = 49;
pub(crate) const MSG_TYPE_SYSTEM_MIN: i64 = 10000;
pub(crate) const MSG_TYPE_RECALLED_SYS: i64 = 10002;
pub(crate) const APP_SUBTYPE_FILE: i32 = 6;
pub(crate) const APP_SUBTYPE_STICKER: i32 = 8;
pub(crate) const APP_SUBTYPE_CHANNELS: i32 = 51;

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

/// One candidate `MediaAsset` in a message's fallback chain.
#[derive(Clone, Debug)]
pub(crate) struct AssetCandidate {
    pub asset: MediaAsset,
    pub variant: DownloadVariant,
    pub use_preview: bool,
    pub fallback_reason: Option<DownloadFallbackReason>,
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
    pub initial_reason: Option<String>,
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

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ManifestDocument<'a> {
    version: u32,
    account_id: &'a str,
    chat: &'a str,
    exported_at: &'a str,
    quality: DownloadQuality,
    packaging: DownloadPackaging,
    summary: &'a MessageDownloadSummary,
    items: Vec<ManifestItem<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ManifestItem<'a> {
    message_id: &'a str,
    kind: DownloadItemKind,
    archive_path: Option<&'a str>,
    requested_variant: DownloadVariant,
    resolved_variant: Option<DownloadVariant>,
    fallback_reason: Option<DownloadFallbackReason>,
    state: DownloadItemState,
    byte_length: Option<u64>,
    sha256: Option<&'a str>,
    reason: Option<&'a str>,
}

pub(crate) fn should_use_wxgf_preview(asset: &MediaAsset) -> bool {
    asset.kind == MediaKind::Image
        && asset.content_type.as_deref() == Some("image/x-wxgf")
        && asset.preview.is_some()
}

pub(crate) fn download_variant_to_media(variant: DownloadVariant) -> Option<MediaVariant> {
    match variant {
        DownloadVariant::Text => None,
        DownloadVariant::Original => Some(MediaVariant::Original),
        DownloadVariant::Standard => Some(MediaVariant::Standard),
        DownloadVariant::Normal => Some(MediaVariant::Normal),
        DownloadVariant::Thumbnail => Some(MediaVariant::Thumbnail),
        DownloadVariant::Encoded => Some(MediaVariant::Encoded),
    }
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
            Some(APP_SUBTYPE_FILE) => DownloadItemKind::File,
            Some(APP_SUBTYPE_STICKER) => DownloadItemKind::Sticker,
            Some(APP_SUBTYPE_CHANNELS) => DownloadItemKind::Video,
            _ => DownloadItemKind::Text,
        },
        _ => DownloadItemKind::Text,
    }
}

pub(crate) fn asset_byte_estimate(asset: &MediaAsset, use_preview: bool) -> Option<u64> {
    if use_preview {
        if let Some(preview) = &asset.preview {
            return Some(preview.byte_length);
        }
    }
    asset.byte_length.or(asset.advertised_byte_length)
}

fn asset_is_cached(asset: &MediaAsset) -> bool {
    asset.state == "available" && asset.actual_variant == Some(asset.variant)
}

fn asset_is_retrievable(asset: &MediaAsset) -> bool {
    match asset.state.as_str() {
        "available" => false,
        "expired" | "unsupported" => false,
        "pending" => true,
        "failed" | "cancelled" => {
            asset.retryable
                || matches!(
                    asset.kind,
                    MediaKind::Image | MediaKind::Voice | MediaKind::Sticker
                )
        }
        _ => false,
    }
}

/// Builds the ordered variant fallback chain for one media message.
pub(crate) fn build_candidate_chain(
    kind: DownloadItemKind,
    quality: DownloadQuality,
    assets: &[MediaAsset],
) -> (DownloadVariant, Vec<AssetCandidate>) {
    match kind {
        DownloadItemKind::Image => image_candidates(quality, assets),
        DownloadItemKind::Video => video_candidates(quality, assets),
        DownloadItemKind::File => file_candidates(assets),
        DownloadItemKind::Voice => voice_candidates(assets),
        DownloadItemKind::Sticker => sticker_candidates(assets),
        DownloadItemKind::Text => (DownloadVariant::Text, Vec::new()),
    }
}

fn find_asset(assets: &[MediaAsset], kind: MediaKind, variant: MediaVariant) -> Option<MediaAsset> {
    assets
        .iter()
        .find(|a| a.kind == kind && a.variant == variant)
        .cloned()
}

fn image_candidates(
    quality: DownloadQuality,
    assets: &[MediaAsset],
) -> (DownloadVariant, Vec<AssetCandidate>) {
    let orig = find_asset(assets, MediaKind::Image, MediaVariant::Original);
    let std_a = find_asset(assets, MediaKind::Image, MediaVariant::Standard);
    let thumb = find_asset(assets, MediaKind::Image, MediaVariant::Thumbnail);
    let mut out = Vec::new();
    match quality {
        DownloadQuality::Original => {
            let fb = fallback_for_missing_original(orig.as_ref());
            if let Some(a) = orig {
                out.push(AssetCandidate {
                    variant: DownloadVariant::Original,
                    use_preview: should_use_wxgf_preview(&a),
                    fallback_reason: None,
                    asset: a,
                });
            }
            if let Some(a) = std_a {
                out.push(AssetCandidate {
                    variant: DownloadVariant::Standard,
                    use_preview: should_use_wxgf_preview(&a),
                    fallback_reason: Some(fb),
                    asset: a,
                });
            }
            if let Some(a) = thumb {
                out.push(AssetCandidate {
                    variant: DownloadVariant::Thumbnail,
                    use_preview: should_use_wxgf_preview(&a),
                    fallback_reason: Some(DownloadFallbackReason::StandardUnavailable),
                    asset: a,
                });
            }
            (DownloadVariant::Original, out)
        }
        DownloadQuality::Standard => {
            if let Some(a) = std_a {
                out.push(AssetCandidate {
                    variant: DownloadVariant::Standard,
                    use_preview: should_use_wxgf_preview(&a),
                    fallback_reason: None,
                    asset: a,
                });
            }
            if let Some(a) = orig.filter(asset_is_cached) {
                out.push(AssetCandidate {
                    variant: DownloadVariant::Original,
                    use_preview: should_use_wxgf_preview(&a),
                    fallback_reason: None,
                    asset: a,
                });
            }
            if let Some(a) = thumb {
                out.push(AssetCandidate {
                    variant: DownloadVariant::Thumbnail,
                    use_preview: should_use_wxgf_preview(&a),
                    fallback_reason: Some(DownloadFallbackReason::StandardUnavailable),
                    asset: a,
                });
            }
            (DownloadVariant::Standard, out)
        }
    }
}

fn video_candidates(
    quality: DownloadQuality,
    assets: &[MediaAsset],
) -> (DownloadVariant, Vec<AssetCandidate>) {
    let orig = find_asset(assets, MediaKind::Video, MediaVariant::Original);
    let normal = find_asset(assets, MediaKind::Video, MediaVariant::Normal);
    let mut out = Vec::new();
    match quality {
        DownloadQuality::Original => {
            let fb = fallback_for_missing_original(orig.as_ref());
            if let Some(a) = orig {
                out.push(AssetCandidate {
                    variant: DownloadVariant::Original,
                    use_preview: false,
                    fallback_reason: None,
                    asset: a,
                });
            }
            if let Some(a) = normal {
                out.push(AssetCandidate {
                    variant: DownloadVariant::Normal,
                    use_preview: false,
                    fallback_reason: Some(fb),
                    asset: a,
                });
            }
            (DownloadVariant::Original, out)
        }
        DownloadQuality::Standard => {
            if let Some(a) = normal {
                out.push(AssetCandidate {
                    variant: DownloadVariant::Normal,
                    use_preview: false,
                    fallback_reason: None,
                    asset: a,
                });
            }
            if let Some(a) = orig.filter(asset_is_cached) {
                out.push(AssetCandidate {
                    variant: DownloadVariant::Original,
                    use_preview: false,
                    fallback_reason: None,
                    asset: a,
                });
            }
            (DownloadVariant::Normal, out)
        }
    }
}

fn file_candidates(assets: &[MediaAsset]) -> (DownloadVariant, Vec<AssetCandidate>) {
    let mut out = Vec::new();
    if let Some(a) = find_asset(assets, MediaKind::File, MediaVariant::Original) {
        out.push(AssetCandidate {
            variant: DownloadVariant::Original,
            use_preview: false,
            fallback_reason: None,
            asset: a,
        });
    }
    (DownloadVariant::Original, out)
}

fn voice_candidates(assets: &[MediaAsset]) -> (DownloadVariant, Vec<AssetCandidate>) {
    let mut out = Vec::new();
    if let Some(a) = find_asset(assets, MediaKind::Voice, MediaVariant::Normal) {
        out.push(AssetCandidate {
            variant: DownloadVariant::Normal,
            use_preview: false,
            fallback_reason: None,
            asset: a,
        });
    } else if let Some(a) = find_asset(assets, MediaKind::Voice, MediaVariant::Encoded) {
        out.push(AssetCandidate {
            variant: DownloadVariant::Encoded,
            use_preview: false,
            fallback_reason: None,
            asset: a,
        });
    }
    (DownloadVariant::Normal, out)
}

fn sticker_candidates(assets: &[MediaAsset]) -> (DownloadVariant, Vec<AssetCandidate>) {
    let orig = find_asset(assets, MediaKind::Sticker, MediaVariant::Original);
    let thumb = find_asset(assets, MediaKind::Sticker, MediaVariant::Thumbnail);
    let fb = fallback_for_missing_original(orig.as_ref());
    let mut out = Vec::new();
    if let Some(a) = orig {
        out.push(AssetCandidate {
            variant: DownloadVariant::Original,
            use_preview: false,
            fallback_reason: None,
            asset: a,
        });
    }
    if let Some(a) = thumb {
        out.push(AssetCandidate {
            variant: DownloadVariant::Thumbnail,
            use_preview: false,
            fallback_reason: Some(fb),
            asset: a,
        });
    }
    (DownloadVariant::Original, out)
}

fn fallback_for_missing_original(orig: Option<&MediaAsset>) -> DownloadFallbackReason {
    match orig {
        None => DownloadFallbackReason::OriginalNotOffered,
        Some(a) if a.state == "expired" => DownloadFallbackReason::OriginalExpired,
        Some(_) => DownloadFallbackReason::OriginalFailed,
    }
}

/// Selects the viable candidate sublist and initial state for one media message.
pub(crate) fn select_viable_candidates(
    requested: DownloadVariant,
    chain: Vec<AssetCandidate>,
    cached_only: bool,
) -> (Vec<AssetCandidate>, DownloadItemState, Option<String>) {
    if cached_only {
        let had_uncached_requested = chain
            .first()
            .is_some_and(|c| c.variant == requested && !asset_is_cached(&c.asset));
        if let Some(mut chosen) = chain.into_iter().find(|c| asset_is_cached(&c.asset)) {
            if chosen.variant != requested && had_uncached_requested {
                chosen.fallback_reason = Some(DownloadFallbackReason::OriginalNotCached);
            }
            let state = if chosen.fallback_reason.is_some() {
                DownloadItemState::FallbackReady
            } else {
                DownloadItemState::Ready
            };
            return (vec![chosen], state, None);
        }
        return (
            Vec::new(),
            DownloadItemState::Skipped,
            Some("media_not_cached".into()),
        );
    }

    let first_reason = chain.first().and_then(|c| {
        c.asset.reason.clone().or_else(|| {
            if c.asset.state == "expired" {
                Some("media_expired".into())
            } else if c.asset.state == "unsupported" {
                Some("unsupported_media".into())
            } else {
                None
            }
        })
    });

    let viable: Vec<AssetCandidate> = chain
        .into_iter()
        .filter(|c| asset_is_cached(&c.asset) || asset_is_retrievable(&c.asset))
        .collect();

    if let Some(first) = viable.first() {
        let state = if asset_is_cached(&first.asset) {
            if first.fallback_reason.is_some() {
                DownloadItemState::FallbackReady
            } else {
                DownloadItemState::Ready
            }
        } else {
            DownloadItemState::NeedsFetch
        };
        (viable, state, None)
    } else {
        (
            Vec::new(),
            DownloadItemState::Skipped,
            Some(first_reason.unwrap_or_else(|| "media_unavailable".into())),
        )
    }
}

fn compute_original_upgrade(
    kind: DownloadItemKind,
    assets: &[MediaAsset],
    cached_only: bool,
) -> (u32, u64, u32) {
    if !matches!(kind, DownloadItemKind::Image | DownloadItemKind::Video) {
        return (0, 0, 0);
    }
    let (std_req, std_chain) = build_candidate_chain(kind, DownloadQuality::Standard, assets);
    let (std_viable, std_state, _) = select_viable_candidates(std_req, std_chain, cached_only);
    let (orig_req, orig_chain) = build_candidate_chain(kind, DownloadQuality::Original, assets);
    let (orig_viable, orig_state, _) = select_viable_candidates(orig_req, orig_chain, cached_only);
    if matches!(orig_state, DownloadItemState::Skipped | DownloadItemState::Failed) {
        return (0, 0, 0);
    }
    let Some(orig_pick) = orig_viable.first() else {
        return (0, 0, 0);
    };
    if orig_pick.variant != DownloadVariant::Original {
        return (0, 0, 0);
    }
    let std_pick = if matches!(std_state, DownloadItemState::Skipped | DownloadItemState::Failed) {
        None
    } else {
        std_viable.first()
    };
    if std_pick.is_some_and(|s| s.asset.id == orig_pick.asset.id) {
        return (0, 0, 0);
    }
    let orig_bytes = asset_byte_estimate(&orig_pick.asset, orig_pick.use_preview);
    let std_bytes = std_pick.and_then(|s| asset_byte_estimate(&s.asset, s.use_preview));
    match (orig_bytes, std_bytes) {
        (Some(o), Some(s)) => (1, o.saturating_sub(s), 0),
        (Some(o), None) => (1, o, 0),
        (None, _) => (1, 0, 1),
    }
}

/// Validates input, reads selected messages from the profile, and builds a complete `DownloadPlan`.
pub(crate) fn build_download_plan(
    core: &Core,
    account: &str,
    request: &MessageDownloadRequest,
    allow_media: bool,
) -> std::result::Result<DownloadPlan, DownloadError> {
    validate_request(request)?;
    let reader = core
        .profile_reader_owned(account)
        .map_err(|e| DownloadError::Internal(e.to_string()))?;
    let own = core
        .profile_username(account)
        .map_err(|e| DownloadError::Internal(e.to_string()))?;

    let mut raw_messages = Vec::with_capacity(request.message_ids.len());
    let mut threads = BTreeSet::new();
    for (req_idx, opaque_id) in request.message_ids.iter().enumerate() {
        let source_id = crate::source_message_id(opaque_id)
            .map_err(|_| DownloadError::InvalidRequest)?;
        let msg = reader
            .message(&source_id, own.as_deref())
            .map_err(|_| DownloadError::MessageNotFound)?;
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
        raw_messages.push((req_idx, opaque_id.clone(), msg));
    }

    // Chronological order (tie-breaking on request order).
    raw_messages.sort_by_key(|(idx, _, m)| (m.create_time, *idx));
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
        let view: NormalizedMessageView = serde_json::from_value(norm_val)
            .map_err(|e| DownloadError::Internal(e.to_string()))?;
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
        let created_at_label = format_message_timestamp(raw_msg.create_time, view.created_at.as_deref());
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
                    compute_original_upgrade(kind, &assets, cached_only);
                upgradable_count += u_cnt;
                additional_bytes = additional_bytes.saturating_add(u_add);
                upgrade_unknown += u_unk;
                let (req_var, chain) = build_candidate_chain(kind, quality, &assets);
                let (viable, state, reason) =
                    select_viable_candidates(req_var, chain, cached_only);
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
    let includes_text_file =
        packaging == DownloadPackaging::Zip && planned.iter().any(|m| m.kind == DownloadItemKind::Text);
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

fn render_text_message(view: &NormalizedMessageView) -> String {
    let mut lines = Vec::new();
    if let Some(quote) = &view.quote {
        let who = quote.sender_name.as_deref().unwrap_or("Quoted");
        let excerpt = quote.body.as_deref().unwrap_or("").trim();
        if !excerpt.is_empty() {
            lines.push(format!("> {who}: {excerpt}"));
        }
    }
    if let Some(link) = &view.link {
        let title = link.title.as_deref().unwrap_or("Shared Link").trim();
        lines.push(format!("[Link] {title}"));
        if let Some(url) = link.url.as_deref().filter(|u| !u.trim().is_empty()) {
            lines.push(format!("URL: {}", url.trim()));
        }
        if let Some(desc) = link.description.as_deref().filter(|d| !d.trim().is_empty()) {
            lines.push(desc.trim().to_owned());
        }
        return lines.join("\n");
    }
    if let Some(loc) = &view.location {
        let name = loc.name.as_deref().unwrap_or("Location").trim();
        lines.push(format!("[Location] {name}"));
        if let Some(addr) = loc.address.as_deref().filter(|a| !a.trim().is_empty()) {
            lines.push(format!("Address: {}", addr.trim()));
        }
        lines.push(format!("Coordinates: {}, {}", loc.latitude, loc.longitude));
        return lines.join("\n");
    }
    if let Some(summary) = &view.summary {
        if let MessageSummary::ContactCard {
            nickname,
            alias,
            username,
            organization,
            ..
        } = summary
        {
            let name = nickname
                .as_deref()
                .filter(|v| !v.trim().is_empty())
                .or(username.as_deref())
                .unwrap_or("Contact")
                .trim();
            lines.push(format!("[Contact Card] {name}"));
            if let Some(org) = organization.as_deref().filter(|v| !v.trim().is_empty()) {
                lines.push(format!("Organization: {}", org.trim()));
            }
            if let Some(a) = alias.as_deref().filter(|v| !v.trim().is_empty()) {
                lines.push(format!("WeChat ID: {}", a.trim()));
            } else if let Some(u) = username.as_deref().filter(|v| !v.trim().is_empty()) {
                lines.push(format!("Username: {}", u.trim()));
            }
            return lines.join("\n");
        }
    }
    let body = view.body.as_deref().unwrap_or("").trim();
    if !body.is_empty() {
        lines.push(body.to_owned());
    } else {
        lines.push(format!("[Message type {}]", view.message_type));
    }
    lines.join("\n")
}

/// Renders the combined `messages.txt` (or single-file `.txt` content).
pub(crate) fn render_messages_txt(
    plan: &DownloadPlan,
    items: &[MessageDownloadItem],
    exported_at: &str,
) -> Vec<u8> {
    if plan.packaging == DownloadPackaging::SingleFile {
        if let Some(msg) = plan.messages.first() {
            let text = msg.text_block.as_deref().unwrap_or("");
            let out = format!(
                "[{}] {}:\n{}\n",
                msg.created_at_label, msg.sender_label, text
            );
            return out.into_bytes();
        }
    }
    let mut out = String::new();
    out.push_str(&format!("Chat: {}\n", plan.chat_label));
    out.push_str(&format!(
        "Exported: {} ({} messages)\n\n",
        exported_at,
        plan.messages.len()
    ));
    for (msg, item) in plan.messages.iter().zip(items.iter()) {
        out.push_str(&format!("[{}] {}:\n", msg.created_at_label, msg.sender_label));
        if let Some(text) = &msg.text_block {
            out.push_str(text);
            out.push('\n');
        } else {
            let label = match msg.kind {
                DownloadItemKind::Image => "Image",
                DownloadItemKind::Video => "Video",
                DownloadItemKind::File => "File",
                DownloadItemKind::Voice => "Voice",
                DownloadItemKind::Sticker => "Sticker",
                DownloadItemKind::Text => "Text",
            };
            match (&item.archive_path, item.resolved_variant) {
                (Some(path), Some(variant)) => {
                    let v = format!("{variant:?}").to_lowercase();
                    if let Some(fb) = item.fallback_reason {
                        out.push_str(&format!("[{label} -> {path} ({v}; fallback: {fb:?})]\n"));
                    } else {
                        out.push_str(&format!("[{label} -> {path} ({v})]\n"));
                    }
                }
                _ => {
                    let reason = item.reason.as_deref().unwrap_or("unavailable");
                    out.push_str(&format!("[{label} -> skipped ({reason})]\n"));
                }
            }
        }
        out.push('\n');
    }
    out.into_bytes()
}

/// Renders `manifest.json` for a ZIP archive.
pub(crate) fn render_manifest_json(
    plan: &DownloadPlan,
    summary: &MessageDownloadSummary,
    items: &[MessageDownloadItem],
    sha256s: &[Option<String>],
    exported_at: &str,
) -> Vec<u8> {
    let manifest = ManifestDocument {
        version: 1,
        account_id: &plan.account_id,
        chat: &plan.chat_label,
        exported_at,
        quality: plan.quality,
        packaging: plan.packaging,
        summary,
        items: items
            .iter()
            .zip(sha256s.iter())
            .map(|(item, sha)| ManifestItem {
                message_id: &item.message_id,
                kind: item.kind,
                archive_path: item.archive_path.as_deref(),
                requested_variant: item.requested_variant,
                resolved_variant: item.resolved_variant,
                fallback_reason: item.fallback_reason,
                state: item.state,
                byte_length: item.actual_bytes,
                sha256: sha.as_deref(),
                reason: item.reason.as_deref(),
            })
            .collect(),
    };
    serde_json::to_vec_pretty(&manifest).unwrap_or_else(|_| b"{}".to_vec())
}

fn assign_archive_paths(messages: &mut [PlannedMessage], packaging: DownloadPackaging) {
    let mut used = BTreeSet::new();
    used.insert("messages.txt".to_ascii_lowercase());
    used.insert("manifest.json".to_ascii_lowercase());
    let media_total = messages
        .iter()
        .filter(|m| m.kind != DownloadItemKind::Text)
        .count();
    let pad = if media_total >= 100 { 3 } else { 2 };
    let mut seq = 0usize;

    for msg in messages.iter_mut() {
        if msg.kind == DownloadItemKind::Text {
            msg.archive_path = Some(if packaging == DownloadPackaging::SingleFile {
                let date = chrono::DateTime::from_timestamp(msg.create_time, 0)
                    .map(|dt| dt.format("%Y-%m-%d").to_string())
                    .unwrap_or_else(|| "export".into());
                format!("message-{date}.txt")
            } else {
                "messages.txt".into()
            });
            continue;
        }
        if matches!(
            msg.initial_state,
            DownloadItemState::Skipped | DownloadItemState::Failed
        ) {
            msg.archive_path = None;
            continue;
        }
        seq += 1;
        let base = preferred_media_filename(msg);
        if packaging == DownloadPackaging::SingleFile {
            msg.archive_path = Some(base);
            continue;
        }
        let prefixed = format!("{seq:0pad$}_{base}");
        let unique = deduplicate_name(prefixed, &mut used);
        msg.archive_path = Some(unique);
    }
}

pub(crate) fn preferred_media_filename(msg: &PlannedMessage) -> String {
    let active = msg.candidates.first();
    let raw = active.and_then(|c| {
        if c.use_preview {
            c.asset.preview.as_ref().map(|p| p.filename.as_str())
        } else {
            c.asset.filename.as_deref()
        }
    });
    let mime = active.and_then(|c| {
        if c.use_preview {
            c.asset.preview.as_ref().map(|p| p.content_type.as_str())
        } else {
            c.asset.content_type.as_deref()
        }
    });
    let fallback_stem = match msg.kind {
        DownloadItemKind::Image => "photo",
        DownloadItemKind::Video => "video",
        DownloadItemKind::File => "file",
        DownloadItemKind::Voice => "voice",
        DownloadItemKind::Sticker => "sticker",
        DownloadItemKind::Text => "message",
    };
    let default_ext = extension_for_mime(mime, msg.kind);
    sanitize_filename(raw.unwrap_or(fallback_stem), default_ext)
}

pub(crate) fn extension_for_mime(mime: Option<&str>, kind: DownloadItemKind) -> &'static str {
    match mime.unwrap_or("") {
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/x-wxgf" => "wxgf",
        "video/mp4" => "mp4",
        "video/quicktime" => "mov",
        "video/3gpp" => "3gp",
        "audio/wav" => "wav",
        "audio/mpeg" => "mp3",
        "application/pdf" => "pdf",
        "text/plain" => "txt",
        _ => match kind {
            DownloadItemKind::Image => "jpg",
            DownloadItemKind::Video => "mp4",
            DownloadItemKind::Voice => "wav",
            DownloadItemKind::Sticker => "gif",
            DownloadItemKind::File => "bin",
            DownloadItemKind::Text => "txt",
        },
    }
}

/// Sanitizes an untrusted WeChat attachment filename into a safe single path component.
pub(crate) fn sanitize_filename(raw: &str, default_ext: &str) -> String {
    let leaf = raw.rsplit(['/', '\\']).next().unwrap_or("").trim();
    let mut cleaned: String = leaf
        .chars()
        .map(|ch| {
            if ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
            {
                '_'
            } else {
                ch
            }
        })
        .collect();
    cleaned = cleaned.trim_matches(|c| c == '.' || c == ' ').to_owned();
    if cleaned.is_empty() {
        cleaned = "file".into();
    }
    let (mut stem, mut ext) = match cleaned.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && !e.is_empty() && e.len() <= 12 => {
            (s.to_owned(), e.to_owned())
        }
        _ => (cleaned, String::new()),
    };
    if ext.is_empty() && !default_ext.is_empty() {
        ext = default_ext.to_owned();
    }
    if is_windows_reserved(&stem) {
        stem.insert(0, '_');
    }
    let max_stem = 110usize.saturating_sub(ext.len());
    if stem.len() > max_stem {
        let mut end = max_stem;
        while end > 0 && !stem.is_char_boundary(end) {
            end -= 1;
        }
        stem.truncate(end);
    }
    if stem.is_empty() {
        stem = "file".into();
    }
    if ext.is_empty() {
        stem
    } else {
        format!("{stem}.{ext}")
    }
}

fn is_windows_reserved(stem: &str) -> bool {
    matches!(
        stem.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

fn deduplicate_name(candidate: String, used: &mut BTreeSet<String>) -> String {
    if used.insert(candidate.to_ascii_lowercase()) {
        return candidate;
    }
    let (stem, ext) = match candidate.rsplit_once('.') {
        Some((s, e)) => (s.to_owned(), Some(e.to_owned())),
        None => (candidate, None),
    };
    for n in 2..=1000 {
        let next = match &ext {
            Some(e) => format!("{stem}_{n}.{e}"),
            None => format!("{stem}_{n}"),
        };
        if used.insert(next.to_ascii_lowercase()) {
            return next;
        }
    }
    format!("{stem}_{}", uuid::Uuid::new_v4().simple())
}

fn build_suggested_filename(
    messages: &[PlannedMessage],
    packaging: DownloadPackaging,
    chat_label: &str,
) -> String {
    if packaging == DownloadPackaging::SingleFile {
        if let Some(path) = messages.first().and_then(|m| m.archive_path.clone()) {
            return path;
        }
    }
    let date = chrono::Utc::now().format("%Y-%m-%d");
    let slug: String = chat_label
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else if c.is_whitespace() || c == '-' || c == '_' {
                '-'
            } else {
                '\0'
            }
        })
        .filter(|&c| c != '\0')
        .collect();
    let slug = slug
        .split('-')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let slug = if slug.is_empty() {
        "messages".into()
    } else {
        slug.chars().take(40).collect::<String>()
    };
    format!("wechat-{slug}-{date}.zip")
}

/// Converts a `DownloadPlan` into a side-effect-free `MessageDownloadPreview`.
pub(crate) fn plan_to_preview(plan: &DownloadPlan) -> MessageDownloadPreview {
    let now_str = chrono::Utc::now().to_rfc3339();
    let placeholder_items: Vec<MessageDownloadItem> = plan
        .messages
        .iter()
        .map(|msg| planned_item_preview(msg, None))
        .collect();
    let text_bytes = if plan.packaging == DownloadPackaging::SingleFile
        && plan
            .messages
            .first()
            .is_some_and(|m| m.kind == DownloadItemKind::Text)
    {
        Some(render_messages_txt(plan, &placeholder_items, &now_str).len() as u64)
    } else if plan.includes_text_file {
        Some(render_messages_txt(plan, &placeholder_items, &now_str).len() as u64)
    } else {
        None
    };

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
            reason: msg.initial_reason.clone(),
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

/// Checks whether a failed asset state should be treated as expired/unsupported vs transient.
pub(crate) fn is_terminal_unavailable_state(state: &str) -> bool {
    matches!(state, "expired" | "unsupported")
}
