//! Maps an error raised below the API to its public code and HTTP status.
//!
//! The stages run in order and the first match wins. The order and every
//! entry are part of the public HTTP behaviour, so change them only with a
//! test that shows the new mapping.
//!
//! These tables match codes by the error's text, which `AGENTS.md` ("Code
//! health", Errors) asks new code not to do. They record the errors that
//! already work this way. For a new error, declare a code in `wechat-error`
//! and add an exact row for it here, or give it a type that `classify`
//! downcasts, as `ProfileError` has. Don't add a substring rule, and don't
//! match a string that is not a declared code. `error_map_recorded.rs` lists
//! what every declared code maps to.

use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use serde_json::{json, Map};

/// HTTP error response returned by daemon API handlers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ApiError {
    pub(crate) status: StatusCode,
    pub(crate) code: &'static str,
    pub(crate) reason: Option<&'static str>,
    pub(crate) upstream_status: Option<u16>,
    pub(crate) service_code: Option<i32>,
    /// The pin that `group_pin_limit_reached` is about.
    pub(crate) pin: Option<Box<wechat_core::GroupPin>>,
    /// The messages that made a batch recall too late.
    pub(crate) expired: Vec<wechat_core::ExpiredRecall>,
}

impl ApiError {
    pub(crate) const fn new(status: StatusCode, code: &'static str) -> Self {
        Self {
            status,
            code,
            reason: None,
            upstream_status: None,
            service_code: None,
            pin: None,
            expired: Vec::new(),
        }
    }

    pub(crate) fn article_unavailable(error: wechat_core::ArticleUnavailable) -> Self {
        Self {
            status: StatusCode::BAD_GATEWAY,
            code: wechat_error::codes::ARTICLE_UNAVAILABLE.as_str(),
            reason: Some(error.reason().as_str()),
            upstream_status: error.upstream_status(),
            service_code: None,
            pin: None,
            expired: Vec::new(),
        }
    }
}

/// Server errors (5xx) that say so in `retryable`, because a client takes any
/// other 5xx as safe to send again: a refused change, and one that may have
/// been made and would then be made twice.
const NOT_RETRYABLE: [wechat_error::ErrorCode; 7] = [
    wechat_error::codes::REMINDER_REFUSED,
    wechat_error::codes::REMINDER_UNCERTAIN,
    wechat_error::codes::TEXT_STATUS_REJECTED,
    wechat_error::codes::TEXT_STATUS_UNCERTAIN,
    wechat_error::codes::UNSAFE_RPC_ENVELOPE_REJECTED,
    wechat_error::codes::UNSAFE_RPC_REPLY_TOO_LARGE,
    wechat_error::codes::UNSAFE_RPC_UNCERTAIN,
];

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut body = Map::new();
        body.insert("code".into(), json!(self.code));
        if let Some(reason) = self.reason {
            body.insert("reason".into(), json!(reason));
        }
        if let Some(upstream_status) = self.upstream_status {
            body.insert("upstreamStatus".into(), json!(upstream_status));
        }
        if let Some(service_code) = self.service_code {
            body.insert("serviceCode".into(), json!(service_code));
        }
        if NOT_RETRYABLE.iter().any(|code| code.as_str() == self.code) {
            body.insert("retryable".into(), json!(false));
        }
        if let Some(pin) = self.pin {
            body.insert("pin".into(), json!(pin));
        }
        if !self.expired.is_empty() {
            let expired = self
                .expired
                .iter()
                .map(|late| json!({ "messageId": late.message_id, "limit": late.limit.as_str() }));
            body.insert("expired".into(), expired.collect());
        }
        (self.status, Json(json!({ "error": body }))).into_response()
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(error: anyhow::Error) -> Self {
        if let Some(unavailable) = error.downcast_ref::<wechat_core::ArticleUnavailable>() {
            return Self::article_unavailable(*unavailable);
        }
        if let Some(rejected) = wechat_core::UnsafeRpcEnvelopeRejected::find(&error) {
            return Self {
                service_code: Some(rejected.service_code()),
                ..Self::new(
                    StatusCode::BAD_GATEWAY,
                    wechat_error::codes::UNSAFE_RPC_ENVELOPE_REJECTED.as_str(),
                )
            };
        }
        if let Some(submitted) = wechat_core::UnsafeRpcAlreadySubmitted::find(&error) {
            return Self {
                reason: Some(submitted.prior_state().as_str()),
                ..Self::new(
                    StatusCode::CONFLICT,
                    wechat_error::codes::UNSAFE_RPC_ALREADY_SUBMITTED.as_str(),
                )
            };
        }
        let (status, code) = classify(&error);
        if let Some(limit) = error.downcast_ref::<wechat_core::GroupPinLimit>() {
            return Self {
                pin: Some(Box::new(limit.earliest.clone())),
                ..Self::new(status, code)
            };
        }
        if let Some(late) = error.downcast_ref::<wechat_core::RecallsExpired>() {
            return Self {
                expired: late.messages.clone(),
                ..Self::new(status, code)
            };
        }
        if code == wechat_error::codes::RECALL_WINDOW_EXPIRED.as_str() {
            return Self {
                reason: wechat_core::RecallExpired::find(&error)
                    .map(|expired| expired.limit().as_str()),
                ..Self::new(status, code)
            };
        }
        if code == wechat_error::codes::ARTICLE_UNAVAILABLE.as_str() {
            if let Some(unavailable) = wechat_core::ArticleUnavailable::find(&error) {
                return Self::article_unavailable(unavailable);
            }
        }
        Self::new(status, code)
    }
}

#[cfg(test)]
#[path = "error_map_recorded.rs"]
mod recorded;
#[cfg(test)]
#[path = "error_map_recorded_tail.rs"]
mod recorded_tail;

/// The error's own message is exactly this code.
const BY_MESSAGE: &[(&str, StatusCode)] = &[
    // Reading a message's article: the message has no Official Account article link; the
    // page could not be fetched or has no article; WeChat refused to authorize the page, or
    // sent the read to its blocked-page notice.
    ("article_blocked", StatusCode::BAD_GATEWAY),
    ("article_item_not_found", StatusCode::NOT_FOUND),
    ("article_link_required", StatusCode::CONFLICT),
    ("article_unavailable", StatusCode::BAD_GATEWAY),
    ("article_upstream_rejected", StatusCode::BAD_GATEWAY),
    ("chat_history_item_not_found", StatusCode::NOT_FOUND),
    ("clawbot_send_unsupported", StatusCode::BAD_REQUEST),
    ("contact_card_avatar_unavailable", StatusCode::NOT_FOUND),
    ("contact_discovery_rejected", StatusCode::BAD_GATEWAY),
    // WeChat refused to change the group's administrators or join approval; nothing changed.
    ("group_change_rejected", StatusCode::BAD_GATEWAY),
    // The change was or may have been sent, but the group does not show its result.
    ("group_change_uncertain", StatusCode::BAD_GATEWAY),
    ("group_member_not_found", StatusCode::NOT_FOUND),
    ("group_pin_id_invalid", StatusCode::BAD_REQUEST),
    // The group is full, and the request didn't allow replacing the earliest pin.
    ("group_pin_limit_reached", StatusCode::CONFLICT),
    ("group_pin_not_found", StatusCode::NOT_FOUND),
    // WeChat refused to pin or unpin the message; nothing changed.
    ("group_pin_rejected", StatusCode::BAD_GATEWAY),
    // The change was or may have been sent, but the group's list does not show its result.
    ("group_pin_uncertain", StatusCode::BAD_GATEWAY),
    ("group_pin_unsupported_message", StatusCode::BAD_REQUEST),
    ("group_pins_unavailable", StatusCode::BAD_GATEWAY),
    ("group_qr_code_unavailable", StatusCode::BAD_GATEWAY),
    // The AppID is malformed. Then, in order: the download failed; another version was
    // released since; the file is damaged or not a package; it is over the size limit;
    // nothing is released, or no such package; WeChat refused or sent an unreadable reply.
    ("invalid_mini_program_app", StatusCode::BAD_REQUEST),
    ("invalid_official_account", StatusCode::BAD_REQUEST),
    ("mini_program_download_failed", StatusCode::BAD_GATEWAY),
    ("mini_program_package_changed", StatusCode::CONFLICT),
    ("mini_program_package_invalid", StatusCode::BAD_GATEWAY),
    ("mini_program_package_too_large", StatusCode::CONFLICT),
    ("mini_program_package_unavailable", StatusCode::NOT_FOUND),
    ("mini_program_rejected", StatusCode::BAD_GATEWAY),
    ("no_own_profile_change", StatusCode::BAD_REQUEST),
    ("official_account_not_found", StatusCode::NOT_FOUND),
    ("official_account_reply_invalid", StatusCode::BAD_GATEWAY),
    ("official_account_target_invalid", StatusCode::BAD_REQUEST),
    ("official_account_target_stale", StatusCode::CONFLICT),
    (
        "official_account_upstream_rejected",
        StatusCode::BAD_GATEWAY,
    ),
    ("own_avatar_not_set", StatusCode::NOT_FOUND),
    ("own_avatar_upload_failed", StatusCode::BAD_GATEWAY),
    ("own_cover_not_set", StatusCode::NOT_FOUND),
    ("own_cover_upload_failed", StatusCode::BAD_GATEWAY),
    ("own_profile_unavailable", StatusCode::BAD_GATEWAY),
    ("own_profile_update_rejected", StatusCode::BAD_GATEWAY),
    ("own_qr_code_unavailable", StatusCode::BAD_GATEWAY),
    ("owner_token_required", StatusCode::FORBIDDEN),
    ("contact_flags_unresolved", StatusCode::CONFLICT),
    ("contact_identity_mismatch", StatusCode::CONFLICT),
    ("contact_label_id_invalid", StatusCode::BAD_REQUEST),
    ("contact_label_id_repeated", StatusCode::BAD_REQUEST),
    ("contact_label_name_empty", StatusCode::BAD_REQUEST),
    (
        "contact_label_name_invalid_character",
        StatusCode::BAD_REQUEST,
    ),
    ("contact_label_name_taken", StatusCode::CONFLICT),
    ("contact_label_name_too_long", StatusCode::BAD_REQUEST),
    ("contact_label_not_found", StatusCode::NOT_FOUND),
    ("contact_not_found", StatusCode::NOT_FOUND),
    ("contact_privacy_pending", StatusCode::CONFLICT),
    ("contact_privacy_unresolved", StatusCode::CONFLICT),
    ("contact_remark_image_not_set", StatusCode::NOT_FOUND),
    ("contact_remark_image_unavailable", StatusCode::BAD_GATEWAY),
    (
        "contact_remark_image_update_failed",
        StatusCode::BAD_GATEWAY,
    ),
    ("contact_request_not_actionable", StatusCode::CONFLICT),
    ("contact_snapshot_incomplete", StatusCode::CONFLICT),
    ("custom_sticker_not_found", StatusCode::NOT_FOUND),
    // The server refused the whole Favorites change; nothing changed.
    ("favorite_change_rejected", StatusCode::BAD_GATEWAY),
    // A Favorites change was sent but its outcome is unknown; it is not sent
    // again, and the next sync shows what the server holds.
    ("favorite_change_uncertain", StatusCode::BAD_GATEWAY),
    // Refreshing a favorite's details from WeChat before editing failed.
    ("favorite_details_failed", StatusCode::BAD_GATEWAY),
    // A favorite's stored details are not complete yet, even after refreshing.
    ("favorite_details_incomplete", StatusCode::CONFLICT),
    // A favorite `<dataitem>` ID (`dataId`) was not found in the stored favorite.
    ("favorite_item_not_found", StatusCode::NOT_FOUND),
    // A note or favorite attachment exceeds WeChat's 200 MiB per-file limit.
    ("favorite_media_too_large", StatusCode::PAYLOAD_TOO_LARGE),
    // A picture's or video's file could not be read before an add.
    ("favorite_media_unavailable", StatusCode::CONFLICT),
    // A picture's or video's upload failed; nothing was added.
    ("favorite_media_upload_failed", StatusCode::BAD_GATEWAY),
    // Only a note can be edited; this favorite is not a note.
    ("favorite_not_a_note", StatusCode::BAD_REQUEST),
    ("favorite_not_found", StatusCode::NOT_FOUND),
    ("favorite_note_conflict_unsaved", StatusCode::CONFLICT),
    // The stored note kept changing while the account lock was released for
    // body re-uploads after a media change; re-read and retry the edit.
    ("favorite_note_changed", StatusCode::CONFLICT),
    // An `existing` dataId in a note edit was not found in the stored note.
    ("favorite_note_item_not_found", StatusCode::NOT_FOUND),
    // A note may hold at most 30 media attachments.
    ("favorite_note_media_limit", StatusCode::BAD_REQUEST),
    ("favorite_tag_not_found", StatusCode::NOT_FOUND),
    // WeChat asked for a security check on the phone before returning details.
    ("favorites_security_check_required", StatusCode::CONFLICT),
    ("forbidden", StatusCode::FORBIDDEN),
    ("forward_disabled", StatusCode::FORBIDDEN),
    ("forward_media_unavailable", StatusCode::CONFLICT),
    ("forward_not_found", StatusCode::NOT_FOUND),
    ("forward_payload_too_large", StatusCode::PAYLOAD_TOO_LARGE),
    ("forward_source_thread_mismatch", StatusCode::BAD_REQUEST),
    ("gender_cannot_be_cleared", StatusCode::BAD_REQUEST),
    ("group_note_send_pending", StatusCode::CONFLICT),
    ("group_note_unavailable", StatusCode::NOT_FOUND),
    ("image_size_limit", StatusCode::PAYLOAD_TOO_LARGE),
    ("invalid_contact_card_request", StatusCode::BAD_REQUEST),
    ("invalid_location_request", StatusCode::BAD_REQUEST),
    ("recall_batch_mixed_chats", StatusCode::BAD_REQUEST),
    ("invalid_contact_idempotency_key", StatusCode::BAD_REQUEST),
    ("invalid_contact_input", StatusCode::BAD_REQUEST),
    ("invalid_contact_remark_image", StatusCode::BAD_REQUEST),
    ("invalid_contact_request_id", StatusCode::BAD_REQUEST),
    ("invalid_contact_snapshot", StatusCode::CONFLICT),
    ("invalid_favorite_note", StatusCode::BAD_REQUEST),
    ("invalid_favorite_tag", StatusCode::BAD_REQUEST),
    ("invalid_favorite_text", StatusCode::BAD_REQUEST),
    ("invalid_favorite_type", StatusCode::BAD_REQUEST),
    ("invalid_forward_request", StatusCode::BAD_REQUEST),
    ("invalid_group_note_request", StatusCode::BAD_REQUEST),
    ("invalid_language", StatusCode::BAD_REQUEST),
    ("invalid_media_batch", StatusCode::BAD_REQUEST),
    ("invalid_moment_cover_url", StatusCode::BAD_REQUEST),
    ("invalid_moment_post", StatusCode::BAD_REQUEST),
    ("invalid_moments_request", StatusCode::BAD_REQUEST),
    ("invalid_own_profile_field", StatusCode::BAD_REQUEST),
    ("invalid_own_profile_image", StatusCode::BAD_REQUEST),
    ("invalid_text_status", StatusCode::BAD_REQUEST),
    ("invalid_pat_request", StatusCode::BAD_REQUEST),
    ("invalid_raw_rpc_body", StatusCode::BAD_REQUEST),
    ("invalid_raw_rpc_request", StatusCode::BAD_REQUEST),
    ("invalid_recipient_reference", StatusCode::BAD_REQUEST),
    ("invalid_sticker_download", StatusCode::BAD_REQUEST),
    ("invalid_sticker_id", StatusCode::BAD_REQUEST),
    ("invalid_sticker_pack_id", StatusCode::BAD_REQUEST),
    ("invalid_sticker_placement", StatusCode::BAD_REQUEST),
    ("invalid_sticker_source", StatusCode::BAD_REQUEST),
    ("invalid_token_accounts", StatusCode::BAD_REQUEST),
    ("invalid_token_expiry", StatusCode::BAD_REQUEST),
    ("invalid_token_name", StatusCode::BAD_REQUEST),
    ("invalid_token_scopes", StatusCode::BAD_REQUEST),
    ("invalid_unsafe_projection", StatusCode::BAD_REQUEST),
    ("media_expired", StatusCode::GONE),
    ("media_set_too_small", StatusCode::BAD_REQUEST),
    // The account's media directory or a payload file inside it is a symlink,
    // has the wrong file type, or is owned by another user.
    ("media_storage_unsafe", StatusCode::CONFLICT),
    ("message_not_found", StatusCode::NOT_FOUND),
    ("moment_comment_not_deletable", StatusCode::CONFLICT),
    ("moment_comment_not_found", StatusCode::NOT_FOUND),
    ("moment_comment_not_own", StatusCode::CONFLICT),
    // A post deletion was sent but its outcome is unknown; repeating it is
    // harmless.
    ("moment_delete_uncertain", StatusCode::BAD_GATEWAY),
    // A share card's full photo, which the official client never requests;
    // its thumbnail is offered.
    ("moment_media_full_not_offered", StatusCode::NOT_FOUND),
    ("moment_media_unavailable", StatusCode::NOT_FOUND),
    ("moment_not_found", StatusCode::NOT_FOUND),
    ("moment_not_own", StatusCode::FORBIDDEN),
    ("moment_post_media_too_large", StatusCode::PAYLOAD_TOO_LARGE),
    ("moment_post_media_unsupported", StatusCode::BAD_REQUEST),
    ("moment_post_video_duration", StatusCode::BAD_REQUEST),
    ("moment_reply_not_allowed", StatusCode::CONFLICT),
    // This host can't prepare or send a Moments upload (no TLS, no HEVC
    // encoder); nothing was sent.
    ("moment_upload_unsupported", StatusCode::NOT_IMPLEMENTED),
    (
        "moments_media_certificate_mismatch",
        StatusCode::BAD_GATEWAY,
    ),
    ("moments_media_download_failed", StatusCode::BAD_GATEWAY),
    ("moments_media_integrity_failed", StatusCode::BAD_GATEWAY),
    ("moments_media_key_missing", StatusCode::BAD_GATEWAY),
    ("moments_media_source_invalid", StatusCode::BAD_GATEWAY),
    ("moments_media_source_not_allowed", StatusCode::BAD_GATEWAY),
    ("moments_media_too_large", StatusCode::BAD_GATEWAY),
    ("moments_rejected", StatusCode::BAD_GATEWAY),
    ("moments_reply_invalid", StatusCode::BAD_GATEWAY),
    ("moments_request_failed", StatusCode::BAD_GATEWAY),
    ("no_contact_change", StatusCode::BAD_REQUEST),
    // The public code a lookup of an unknown item already reports through the
    // "no rows" rule below, such as `GET /threads/{id}` for an unknown chat.
    ("not_found", StatusCode::NOT_FOUND),
    ("one_contact_change_per_request", StatusCode::BAD_REQUEST),
    ("pat_reference_unavailable", StatusCode::CONFLICT),
    ("source_size_limit", StatusCode::PAYLOAD_TOO_LARGE),
    ("stale_contact_privacy", StatusCode::PRECONDITION_FAILED),
    ("stale_contact_request", StatusCode::PRECONDITION_FAILED),
    ("stale_recipient_reference", StatusCode::CONFLICT),
    ("sticker_pack_captions_rejected", StatusCode::BAD_GATEWAY),
    ("sticker_pack_detail_rejected", StatusCode::BAD_GATEWAY),
    ("sticker_pack_item_not_found", StatusCode::NOT_FOUND),
    ("sticker_pack_list_rejected", StatusCode::BAD_GATEWAY),
    ("sticker_pack_not_added", StatusCode::CONFLICT),
    ("sticker_preparation_expired", StatusCode::GONE),
    ("sticker_preparation_not_available", StatusCode::CONFLICT),
    ("sticker_preparation_not_found", StatusCode::NOT_FOUND),
    ("sticker_revision_mismatch", StatusCode::PRECONDITION_FAILED),
    ("sticker_source_message_mismatch", StatusCode::BAD_REQUEST),
    ("sticker_source_size_limit", StatusCode::PAYLOAD_TOO_LARGE),
    ("sticker_source_unavailable", StatusCode::CONFLICT),
    ("sticker_trim_invalid", StatusCode::BAD_REQUEST),
    ("unsupported_combine_message_type", StatusCode::BAD_REQUEST),
    ("unsupported_contact_card_target", StatusCode::BAD_REQUEST),
    ("unsupported_favorite_message_type", StatusCode::BAD_REQUEST),
    // A note this build cannot edit verbatim: for example one with voice
    // notes, locations, Markdown bodies or unmodeled fields an edit would drop.
    ("unsupported_favorite_note", StatusCode::BAD_REQUEST),
    ("unsupported_forward_message_type", StatusCode::BAD_REQUEST),
    ("unsafe_message_raw_unavailable", StatusCode::CONFLICT),
    ("unsafe_projection_conflict", StatusCode::CONFLICT),
    ("unsafe_projection_not_found", StatusCode::NOT_FOUND),
    ("unsafe_projection_superseded", StatusCode::CONFLICT),
    ("unsafe_protocol_disabled", StatusCode::FORBIDDEN),
    ("unsafe_push_expired", StatusCode::GONE),
    ("unsafe_push_not_found", StatusCode::NOT_FOUND),
    ("unsafe_read_scope_required", StatusCode::FORBIDDEN),
    ("unsafe_rpc_already_submitted", StatusCode::CONFLICT),
    ("unsafe_rpc_envelope_rejected", StatusCode::BAD_GATEWAY),
    ("unsafe_rpc_reply_too_large", StatusCode::BAD_GATEWAY),
    ("unsafe_rpc_scope_required", StatusCode::FORBIDDEN),
    ("unsafe_rpc_uncertain", StatusCode::BAD_GATEWAY),
    ("unsafe_save_scope_required", StatusCode::FORBIDDEN),
    ("unsupported_transport", StatusCode::BAD_REQUEST),
    (
        "unsupported_sticker_send_format",
        StatusCode::UNSUPPORTED_MEDIA_TYPE,
    ),
    ("upload_in_use", StatusCode::CONFLICT),
    // WeCom (`@openim`) contacts: a group is given for someone who isn't a
    // WeCom person, no group or saved ticket says where to find them, a
    // privacy option WeCom requests don't offer was chosen, or labels were
    // set on a WeCom contact (the official client offers none).
    ("wecom_contact_required", StatusCode::BAD_REQUEST),
    ("wecom_context_required", StatusCode::BAD_REQUEST),
    ("wecom_labels_unsupported", StatusCode::BAD_REQUEST),
    ("wecom_privacy_unsupported", StatusCode::BAD_REQUEST),
    ("mention_all_forbidden", StatusCode::FORBIDDEN),
    (
        "unsupported_simulator_operation",
        StatusCode::NOT_IMPLEMENTED,
    ),
    ("invalid_auto_download_limit", StatusCode::BAD_REQUEST),
    ("invalid_computer_name", StatusCode::BAD_REQUEST),
    ("invalid_group_idempotency_key", StatusCode::BAD_REQUEST),
    ("invalid_group_identity", StatusCode::BAD_REQUEST),
    ("invalid_group_members", StatusCode::BAD_REQUEST),
    ("invalid_group_text", StatusCode::BAD_REQUEST),
    ("invalid_mention_text", StatusCode::BAD_REQUEST),
    ("invalid_mentions", StatusCode::BAD_REQUEST),
    ("invalid_quote_partial_text", StatusCode::BAD_REQUEST),
    ("invalid_quote_reference", StatusCode::BAD_REQUEST),
    ("invalid_quote_request", StatusCode::BAD_REQUEST),
    ("mentions_require_group", StatusCode::BAD_REQUEST),
    ("quote_partial_text_ambiguous", StatusCode::BAD_REQUEST),
    ("quote_partial_text_not_found", StatusCode::BAD_REQUEST),
    ("quote_partial_text_unsupported", StatusCode::BAD_REQUEST),
    ("unsupported_quote_send_kind", StatusCode::BAD_REQUEST),
    ("unsupported_quote_type", StatusCode::BAD_REQUEST),
    ("contact_snapshot_unavailable", StatusCode::CONFLICT),
    ("group_contact_unavailable", StatusCode::CONFLICT),
    ("group_state_incomplete", StatusCode::CONFLICT),
    ("mention_all_permission_unavailable", StatusCode::CONFLICT),
    ("mention_group_membership_unavailable", StatusCode::CONFLICT),
    ("mention_member_unavailable", StatusCode::CONFLICT),
    ("ordinary_contact_required", StatusCode::CONFLICT),
    ("ordinary_group_required", StatusCode::CONFLICT),
    ("ordinary_thread_required", StatusCode::CONFLICT),
    ("quote_content_unavailable", StatusCode::CONFLICT),
    ("quote_sender_unavailable", StatusCode::CONFLICT),
    ("quote_target_ambiguous", StatusCode::CONFLICT),
    ("quote_target_mismatch", StatusCode::CONFLICT),
    ("thread_folding_unavailable", StatusCode::CONFLICT),
    ("thread_pinning_unavailable", StatusCode::CONFLICT),
    // The official client offers folding only for a muted chat.
    ("fold_requires_mute", StatusCode::CONFLICT),
    ("thread_session_unavailable", StatusCode::CONFLICT),
    ("token_limit_reached", StatusCode::CONFLICT),
    // Starting a sign-in: this computer refused the daemon's files, so
    // nothing was sent to WeChat.
    ("local_storage_failed", StatusCode::SERVICE_UNAVAILABLE),
    ("too_many_open_files", StatusCode::SERVICE_UNAVAILABLE),
    ("quote_target_unavailable", StatusCode::NOT_FOUND),
    // The job is not a send that may reuse its finished upload, or the account
    // is disconnected; the downloads route reports `media_disconnected` as 409.
    ("completed_upload_retry_not_admitted", StatusCode::CONFLICT),
    ("media_disconnected", StatusCode::CONFLICT),
    // The chat has no saved message with a server ID to mark read through.
    (
        "read_notification_boundary_unavailable",
        StatusCode::CONFLICT,
    ),
    // The daemon is shutting down, or the account's sign-in or connection
    // changed while the request ran. The same request can be sent again.
    (
        "authorization_generation_changed",
        StatusCode::SERVICE_UNAVAILABLE,
    ),
    ("push_session_superseded", StatusCode::SERVICE_UNAVAILABLE),
    ("service_stopping", StatusCode::SERVICE_UNAVAILABLE),
    ("session_superseded", StatusCode::SERVICE_UNAVAILABLE),
    // Recalling a message past its time limit: nothing was stored or sent.
    ("recall_window_expired", StatusCode::CONFLICT),
    // Accepting or refusing a transfer: WeChat not answering the status check
    // (nothing was sent), or a message that isn't a pending transfer this
    // account received.
    ("transfer_status_unavailable", StatusCode::BAD_GATEWAY),
    ("transfer_target_unavailable", StatusCode::CONFLICT),
    // Inspecting or opening a red packet: WeChat not answering the cover or
    // detail query, or a message that isn't an eligible ordinary red packet.
    ("red_packet_status_unavailable", StatusCode::BAD_GATEWAY),
    ("red_packet_target_unavailable", StatusCode::CONFLICT),
    ("invalid_reminder_id", StatusCode::BAD_REQUEST),
    ("invalid_reminder_time", StatusCode::BAD_REQUEST),
    ("reminder_message_unsupported", StatusCode::CONFLICT),
    ("reminder_refused", StatusCode::BAD_GATEWAY),
    ("reminder_uncertain", StatusCode::BAD_GATEWAY),
    ("text_status_rejected", StatusCode::BAD_GATEWAY),
    ("text_status_uncertain", StatusCode::BAD_GATEWAY),
    // Message translation: a bad language name, a message without text to
    // translate or with too much, a voice note without a saved transcript, a
    // text that already is in the wanted language, or WeChat didn't translate it.
    ("invalid_translation_language", StatusCode::BAD_REQUEST),
    ("translation_text_required", StatusCode::BAD_REQUEST),
    ("translation_text_too_long", StatusCode::BAD_REQUEST),
    ("voice_transcript_required", StatusCode::CONFLICT),
    ("translation_not_needed", StatusCode::CONFLICT),
    ("translation_failed", StatusCode::BAD_GATEWAY),
    // Voice-to-text: not a voice note, its audio can't be had, or WeChat
    // refused it or didn't answer in time.
    ("voice_message_required", StatusCode::BAD_REQUEST),
    ("voice_audio_unavailable", StatusCode::CONFLICT),
    ("voice_transcription_failed", StatusCode::BAD_GATEWAY),
    ("voice_transcription_timeout", StatusCode::GATEWAY_TIMEOUT),
];

/// Any cause in the chain is exactly this code. Remote message metadata
/// failures are media errors: never diagnose them as a local profile or schema
/// mismatch through the broad fallback.
const BY_ANY_CAUSE: &[&str] = &[
    "chat_history_item_required",
    // An upload notice's file is still being uploaded by its sender.
    "file_upload_pending",
    "unsupported_application_media",
    "unsupported_attachment_encryption",
    "unsupported_attachment_transport",
    "media_metadata_invalid",
    "media_metadata_limit",
    "media_metadata_unavailable",
    "media_key_missing",
    "media_server_id_missing",
    "media_voice_length_missing",
    "sticker_metadata_invalid",
    "sticker_source_not_allowed",
    "tp_media_source_not_allowed",
];

/// Admission attaches a stable public code while retaining its typed profile
/// cause. These are preferred over the general profile mapping.
const BY_MESSAGE_BEFORE_PROFILE: &[(&str, StatusCode)] = &[
    ("account_database_password_mismatch", StatusCode::CONFLICT),
    ("profile_changed_during_login", StatusCode::CONFLICT),
    ("profile_database_unavailable", StatusCode::CONFLICT),
    ("profile_keys_unavailable", StatusCode::CONFLICT),
    ("profile_resource_limit", StatusCode::CONFLICT),
    (
        "profile_cipher_unavailable",
        StatusCode::SERVICE_UNAVAILABLE,
    ),
    ("profile_io_failed", StatusCode::SERVICE_UNAVAILABLE),
    ("profile_busy", StatusCode::SERVICE_UNAVAILABLE),
];

/// Checked after the typed profile mapping.
const BY_MESSAGE_AFTER_PROFILE: &[(&str, StatusCode)] = &[
    ("account_profile_mismatch", StatusCode::CONFLICT),
    ("official_profile_ambiguous", StatusCode::CONFLICT),
    ("official_profile_in_use", StatusCode::CONFLICT),
    ("official_profile_inventory_limit", StatusCode::CONFLICT),
    ("official_profile_not_found", StatusCode::CONFLICT),
    ("official_profile_overlaps_store", StatusCode::CONFLICT),
    ("profile_database_password_required", StatusCode::CONFLICT),
    ("profile_format_key_required", StatusCode::CONFLICT),
    (
        "official_profile_path_must_be_absolute",
        StatusCode::BAD_REQUEST,
    ),
];

/// The lowercased message contains the needle. The broad needles at the end
/// (`unsupported`, `not supported`, `invalid`) catch errors with no code of
/// their own. Don't add a needle for a new error: give it a type and map it by
/// downcast, as `ProfileError` is mapped in `classify`.
const BY_SUBSTRING: &[(&str, StatusCode, &str)] = &[
    (
        "media_identity_unavailable",
        StatusCode::CONFLICT,
        "media_identity_unavailable",
    ),
    (
        "media_source_changed",
        StatusCode::CONFLICT,
        "media_source_changed",
    ),
    ("message_recalled", StatusCode::GONE, "message_recalled"),
    (
        "recall_identity_mismatch",
        StatusCode::CONFLICT,
        "recall_identity_mismatch",
    ),
    (
        "invalid_recall_server_id",
        StatusCode::BAD_REQUEST,
        "invalid_recall_server_id",
    ),
    (
        "operation_cannot_cancel",
        StatusCode::CONFLICT,
        "operation_cannot_cancel",
    ),
    (
        "recall_target_changed",
        StatusCode::CONFLICT,
        "recall_target_changed",
    ),
    (
        "recall_target_unavailable",
        StatusCode::CONFLICT,
        "recall_target_unavailable",
    ),
    (
        "invalid_recall_request",
        StatusCode::BAD_REQUEST,
        "invalid_recall_request",
    ),
    (
        "unsupported_media_variant",
        StatusCode::CONFLICT,
        "media_variant_unavailable",
    ),
    (
        "media_asset_not_found",
        StatusCode::NOT_FOUND,
        "media_asset_not_found",
    ),
    (
        "media_not_cached",
        StatusCode::NOT_FOUND,
        "media_not_cached",
    ),
    (
        "media_preview_unavailable",
        StatusCode::NOT_FOUND,
        "media_preview_unavailable",
    ),
    (
        "media_not_available",
        StatusCode::CONFLICT,
        "media_not_available",
    ),
    (
        "media_encoder_unavailable",
        StatusCode::SERVICE_UNAVAILABLE,
        "media_encoder_unavailable",
    ),
    (
        "media_metadata_unavailable",
        StatusCode::CONFLICT,
        "media_metadata_unavailable",
    ),
    (
        "unsupported_media",
        StatusCode::CONFLICT,
        "unsupported_media",
    ),
    (
        "account_alias_conflict",
        StatusCode::CONFLICT,
        "account_alias_conflict",
    ),
    (
        "account_identity_mismatch",
        StatusCode::CONFLICT,
        "account_identity_mismatch",
    ),
    (
        "account_database_password_mismatch",
        StatusCode::CONFLICT,
        "account_database_password_mismatch",
    ),
    (
        "account_device_mismatch",
        StatusCode::CONFLICT,
        "account_device_mismatch",
    ),
    (
        "profile_identity_unavailable",
        StatusCode::CONFLICT,
        "profile_identity_unavailable",
    ),
    (
        "pagination_cursor_expired",
        StatusCode::CONFLICT,
        "pagination_cursor_expired",
    ),
    ("invalid_cursor", StatusCode::BAD_REQUEST, "invalid_cursor"),
    (
        "pagination_capacity_exceeded",
        StatusCode::SERVICE_UNAVAILABLE,
        "pagination_capacity_exceeded",
    ),
    (
        "account not found",
        StatusCode::NOT_FOUND,
        "account_not_found",
    ),
    ("no rows", StatusCode::NOT_FOUND, "not_found"),
    (
        "account_sign_out_required",
        StatusCode::CONFLICT,
        "account_sign_out_required",
    ),
    ("auth_required", StatusCode::CONFLICT, "auth_required"),
    (
        "profile_keys_missing",
        StatusCode::CONFLICT,
        "profile_keys_missing",
    ),
    (
        "idempotency_conflict",
        StatusCode::CONFLICT,
        "idempotency_conflict",
    ),
    (
        "idempotency_key_expired",
        StatusCode::CONFLICT,
        "idempotency_key_expired",
    ),
    ("operation_expired", StatusCode::GONE, "operation_expired"),
    (
        "read_state_conflict",
        StatusCode::CONFLICT,
        "read_state_conflict",
    ),
    (
        "event_cursor_expired",
        StatusCode::GONE,
        "event_cursor_expired",
    ),
    (
        "operation_in_progress",
        StatusCode::CONFLICT,
        "operation_in_progress",
    ),
    (
        "login_challenge_unavailable",
        StatusCode::NOT_FOUND,
        "login_challenge_unavailable",
    ),
    (
        "media_job_not_retryable",
        StatusCode::CONFLICT,
        "media_job_not_retryable",
    ),
    (
        "media_queue_full",
        StatusCode::SERVICE_UNAVAILABLE,
        "media_queue_full",
    ),
    ("voice_cancelled", StatusCode::GONE, "voice_cancelled"),
    ("media_cancelled", StatusCode::GONE, "media_cancelled"),
    ("unsupported", StatusCode::CONFLICT, "unsupported_profile"),
    ("not supported", StatusCode::CONFLICT, "unsupported_profile"),
    ("invalid", StatusCode::BAD_REQUEST, "invalid_request"),
];

fn exact(
    table: &[(&'static str, StatusCode)],
    message: &str,
) -> Option<(StatusCode, &'static str)> {
    table
        .iter()
        .find(|(code, _)| message == *code)
        .map(|(code, status)| (*status, *code))
}

/// The HTTP status and public code for `error`.
pub(crate) fn classify(error: &anyhow::Error) -> (StatusCode, &'static str) {
    let message = error.to_string();
    if let Some(found) = exact(BY_MESSAGE, &message) {
        return found;
    }
    if let Some(code) = BY_ANY_CAUSE
        .iter()
        .find(|code| error.chain().any(|cause| cause.to_string() == **code))
    {
        return (StatusCode::CONFLICT, *code);
    }
    if let Some(found) = exact(BY_MESSAGE_BEFORE_PROFILE, &message) {
        return found;
    }
    if let Some(profile) = error.downcast_ref::<wechat_profile::ProfileError>() {
        use wechat_profile::ProfileError::*;
        return match profile {
            NotCached => (StatusCode::NOT_FOUND, "media_not_cached"),
            CursorExpired => (StatusCode::CONFLICT, "cursor_expired"),
            ImageQualityUnavailable => (StatusCode::CONFLICT, "image_quality_unavailable"),
            InvalidQuery | InvalidCursor => (StatusCode::BAD_REQUEST, "invalid_request"),
            _ => (StatusCode::CONFLICT, "profile_unavailable"),
        };
    }
    if let Some(found) = exact(BY_MESSAGE_AFTER_PROFILE, &message) {
        return found;
    }
    let lowercase = message.to_lowercase();
    BY_SUBSTRING
        .iter()
        .find(|(needle, _, _)| lowercase.contains(needle))
        .map_or(
            (StatusCode::INTERNAL_SERVER_ERROR, "operation_failed"),
            |(_, status, code)| (*status, *code),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::anyhow;

    #[test]
    fn every_exact_code_maps_to_itself_with_its_status() {
        for table in [
            BY_MESSAGE,
            BY_MESSAGE_BEFORE_PROFILE,
            BY_MESSAGE_AFTER_PROFILE,
        ] {
            for (code, status) in table {
                assert_eq!(classify(&anyhow!(*code)), (*status, *code));
            }
        }
    }

    #[test]
    fn a_cause_code_wins_over_the_outer_message() {
        for code in BY_ANY_CAUSE {
            let wrapped = anyhow!(*code).context("profile_io_failed");
            assert_eq!(classify(&wrapped), (StatusCode::CONFLICT, *code));
        }
    }

    #[test]
    fn exact_codes_are_unique_and_never_reach_a_later_stage() {
        let mut seen = std::collections::BTreeSet::new();
        let exact_codes = [
            BY_MESSAGE,
            BY_MESSAGE_BEFORE_PROFILE,
            BY_MESSAGE_AFTER_PROFILE,
        ]
        .into_iter()
        .flatten()
        .map(|(code, _)| *code)
        .chain(BY_ANY_CAUSE.iter().copied());
        for code in exact_codes {
            assert!(seen.insert(code), "{code} is listed twice");
        }
    }

    #[test]
    fn substring_needles_are_unique_and_the_broad_ones_come_last() {
        let needles: Vec<&str> = BY_SUBSTRING.iter().map(|(needle, _, _)| *needle).collect();
        let unique: std::collections::BTreeSet<&str> = needles.iter().copied().collect();
        assert_eq!(unique.len(), needles.len());
        assert_eq!(
            needles[needles.len() - 3..],
            ["unsupported", "not supported", "invalid"]
        );
    }

    #[test]
    fn an_error_with_no_code_is_an_internal_failure() {
        assert_eq!(
            classify(&anyhow!("something else went wrong")),
            (StatusCode::INTERNAL_SERVER_ERROR, "operation_failed")
        );
        // The broad needles still catch uncoded text.
        assert_eq!(
            classify(&anyhow!("Invalid thing")),
            (StatusCode::BAD_REQUEST, "invalid_request")
        );
    }

    /// A reader that found the profile changing is busy, which is safe to
    /// retry (#1137); a bare `SourceChanged` from elsewhere, such as a cache
    /// file with other bytes, stays a conflict.
    #[test]
    fn a_busy_reader_is_retryable_but_other_changes_stay_conflicts() {
        use wechat_profile::ProfileError;
        let busy = anyhow::Error::new(ProfileError::SourceChanged)
            .context(wechat_error::codes::PROFILE_BUSY);
        assert_eq!(
            classify(&busy),
            (StatusCode::SERVICE_UNAVAILABLE, "profile_busy")
        );
        assert_eq!(
            classify(&anyhow::Error::new(ProfileError::SourceChanged)),
            (StatusCode::CONFLICT, "profile_unavailable")
        );
    }

    /// Declaring a code in `wechat-error` without recording its status fails
    /// here, and so does a table change that moves an existing code. Each code
    /// is checked raised on its own, not below a message or another code.
    #[test]
    fn every_declared_code_has_its_recorded_status() {
        let recorded_rows: Vec<_> = super::recorded::RECORDED
            .iter()
            .chain(super::recorded_tail::RECORDED.iter())
            .copied()
            .collect();
        let declared: Vec<_> = wechat_error::codes::ALL
            .iter()
            .map(|(_, code)| *code)
            .collect();
        let recorded: Vec<_> = recorded_rows.iter().map(|(code, _, _)| *code).collect();
        assert_eq!(
            declared, recorded,
            "error_map_recorded.rs + error_map_recorded_tail.rs must list every code in order"
        );
        for (code, status, public) in recorded_rows {
            let (got_status, got_public) = classify(&anyhow!(code));
            assert_eq!(
                (got_status.as_u16(), got_public),
                (status, public),
                "{code}"
            );
            // A code raised as a plain message, as the published crates do, maps the same.
            let (plain_status, plain_public) = classify(&anyhow!(code.as_str()));
            assert_eq!(
                (plain_status, plain_public),
                (got_status, got_public),
                "{code}"
            );
        }
    }

    #[tokio::test]
    async fn a_late_batch_recall_names_the_late_messages() {
        use wechat_core::{ExpiredRecall, RecallLimit, RecallsExpired};
        let late = |message_id: &str, limit| ExpiredRecall {
            message_id: message_id.into(),
            limit,
        };
        let error = ApiError::from(anyhow::Error::new(RecallsExpired {
            messages: vec![
                late("text", RecallLimit::TwoMinutes),
                late("file", RecallLimit::ThreeHours),
            ],
        }));
        let response = error.into_response();
        assert_eq!(response.status(), StatusCode::CONFLICT);
        let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
            .await
            .unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&bytes).unwrap(),
            json!({ "error": {
                "code": "recall_window_expired",
                "expired": [
                    { "messageId": "text", "limit": "within_2_minutes" },
                    { "messageId": "file", "limit": "within_3_hours" },
                ],
            } })
        );
    }

    #[test]
    fn a_late_recall_names_its_limit() {
        use wechat_core::{RecallExpired, RecallLimit};
        let error = ApiError::from(anyhow::Error::new(RecallExpired::new(
            RecallLimit::ThreeHours,
        )));
        assert_eq!(error.status, StatusCode::CONFLICT);
        assert_eq!(error.code, "recall_window_expired");
        assert_eq!(error.reason, Some("within_3_hours"));
    }

    #[tokio::test]
    async fn article_unavailable_serializes_factual_reason_and_optional_upstream_status() {
        use axum::body::to_bytes;
        use wechat_core::{ArticleUnavailable, ArticleUnavailableReason as Reason};

        let http_err = ApiError::from(anyhow::Error::new(ArticleUnavailable::http_status(404)));
        let response = http_err.into_response();
        assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
        let bytes = to_bytes(response.into_body(), 64 * 1024).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            body,
            json!({
                "error": {
                    "code": "article_unavailable",
                    "reason": "http_status",
                    "upstreamStatus": 404,
                }
            })
        );

        let wrapped = anyhow::Error::new(ArticleUnavailable::new(Reason::Timeout))
            .context(wechat_error::codes::ARTICLE_UNAVAILABLE);
        let timeout_err = ApiError::from(wrapped);
        let response = timeout_err.into_response();
        assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
        let bytes = to_bytes(response.into_body(), 64 * 1024).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            body,
            json!({
                "error": {
                    "code": "article_unavailable",
                    "reason": "timeout",
                }
            })
        );
        assert!(body["error"].get("upstreamStatus").is_none());

        // Plain errors without a structured reason keep the minimal `{"error":{"code":...}}` body.
        let plain = ApiError::from(anyhow!(wechat_error::codes::ARTICLE_UNAVAILABLE));
        let response = plain.into_response();
        assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
        let bytes = to_bytes(response.into_body(), 64 * 1024).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body, json!({ "error": { "code": "article_unavailable" } }));
    }
    #[tokio::test]
    async fn a_reminder_that_failed_after_sending_says_it_is_not_retryable() {
        use wechat_error::codes;
        for (code, retryable) in [
            (codes::REMINDER_UNCERTAIN, Some(false)),
            (codes::REMINDER_REFUSED, Some(false)),
            (codes::ARTICLE_UNAVAILABLE, None),
        ] {
            let error = anyhow!("synthetic connection reset").context(code);
            let response = ApiError::from(error).into_response();
            assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
            let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
                .await
                .unwrap();
            let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            let expected = retryable.map(|retryable| json!(retryable));
            assert_eq!(
                body["error"].get("retryable"),
                expected.as_ref(),
                "{code:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_full_group_names_the_pin_another_one_would_replace() {
        let limit = wechat_core::GroupPinLimit {
            earliest: wechat_core::GroupPin {
                id: 4,
                message_id: None,
                server_id: "900".into(),
                message_type: 1,
                summary: "hello".into(),
                sender_id: None,
                pinned_by_id: "ada".into(),
            },
        };
        let response = ApiError::from(anyhow::Error::new(limit)).into_response();
        assert_eq!(response.status(), StatusCode::CONFLICT);
        let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
            .await
            .unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            body,
            json!({"error": {
                "code": "group_pin_limit_reached",
                "pin": {
                    "id": 4,
                    "messageId": null,
                    "serverId": "900",
                    "messageType": 1,
                    "summary": "hello",
                    "senderId": null,
                    "pinnedById": "ada",
                },
            }})
        );
    }
}
