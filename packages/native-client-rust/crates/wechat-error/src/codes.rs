//! Every error code, in alphabetical order. Add a code here before raising it.

use crate::ErrorCode;

macro_rules! codes {
    ($($name:ident = $text:literal,)*) => {
        $(
            #[doc = concat!("`", $text, "`")]
            pub const $name: ErrorCode = ErrorCode($text);
        )*
        /// Every code with the name of its constant.
        pub const ALL: &[(&str, ErrorCode)] = &[$((stringify!($name), $name)),*];
    };
}

codes! {
    ACCOUNT_ALIAS_CONFLICT = "account_alias_conflict",
    ACCOUNT_SIGN_OUT_REQUIRED = "account_sign_out_required",
    AUTH_REQUIRED = "auth_required",
    AUTHORIZATION_GENERATION_CHANGED = "authorization_generation_changed",
    CALL_ACTION_ALREADY_RECORDED = "call_action_already_recorded",
    CALL_ACTION_BUDGET_EXCEEDED = "call_action_budget_exceeded",
    CALL_IDEMPOTENCY_CONFLICT = "call_idempotency_conflict",
    CALL_NEEDS_REVIEW = "call_needs_review",
    CALL_NOT_FOUND = "call_not_found",
    COMPLETED_UPLOAD_RETRY_NOT_ADMITTED = "completed_upload_retry_not_admitted",
    CONTACT_OPERATION_IDENTITY_CONFLICT = "contact_operation_identity_conflict",
    CONTACT_STEP_CONFLICT = "contact_step_conflict",
    CONTROL_COMPACTION_NEEDS_SPACE = "control_compaction_needs_space",
    EVENT_CURSOR_EXPIRED = "event_cursor_expired",
    FORWARD_OPERATION_IDENTITY_CONFLICT = "forward_operation_identity_conflict",
    FORWARD_STEP_CONFLICT = "forward_step_conflict",
    GROUP_OPERATION_IDENTITY_CONFLICT = "group_operation_identity_conflict",
    GROUP_STEP_CONFLICT = "group_step_conflict",
    IDEMPOTENCY_CONFLICT = "idempotency_conflict",
    IDEMPOTENCY_KEY_EXPIRED = "idempotency_key_expired",
    INVALID_AUTO_DOWNLOAD_LIMIT = "invalid_auto_download_limit",
    INVALID_CALL_ACTION = "invalid_call_action",
    INVALID_CALL_INTENT = "invalid_call_intent",
    INVALID_CALL_RESULT = "invalid_call_result",
    INVALID_CONTACT_IDEMPOTENCY_KEY = "invalid_contact_idempotency_key",
    INVALID_CONTACT_OPERATION = "invalid_contact_operation",
    INVALID_CONTACT_TRANSITION = "invalid_contact_transition",
    INVALID_CURSOR = "invalid_cursor",
    INVALID_FORWARD_OPERATION = "invalid_forward_operation",
    INVALID_FORWARD_TRANSITION = "invalid_forward_transition",
    INVALID_GROUP_IDEMPOTENCY_KEY = "invalid_group_idempotency_key",
    INVALID_GROUP_OPERATION = "invalid_group_operation",
    INVALID_GROUP_TRANSITION = "invalid_group_transition",
    INVALID_IDEMPOTENCY_KEY = "invalid_idempotency_key",
    INVALID_LIMIT = "invalid_limit",
    INVALID_MEDIA_REPAIR_CURSOR = "invalid_media_repair_cursor",
    INVALID_READ_VERSION_QUERY = "invalid_read_version_query",
    INVALID_RECALL_CONTROL_RECEIPT = "invalid_recall_control_receipt",
    INVALID_RECALL_IDENTITY = "invalid_recall_identity",
    INVALID_RECALL_PROJECTION_STATE = "invalid_recall_projection_state",
    INVALID_RECALL_QUERY = "invalid_recall_query",
    INVALID_RECALL_REQUEST = "invalid_recall_request",
    INVALID_RECALL_TRANSITION = "invalid_recall_transition",
    INVALID_REQUEST = "invalid_request",
    INVALID_RUNTIME_QUERY = "invalid_runtime_query",
    MEDIA_BYTES_MISSING = "media_bytes_missing",
    MEDIA_JOB_NOT_RETRYABLE = "media_job_not_retryable",
    MEDIA_NOT_CACHED = "media_not_cached",
    MEDIA_QUEUE_FULL = "media_queue_full",
    OFFICIAL_PROFILE_OVERLAPS_STORE = "official_profile_overlaps_store",
    OPERATION_CANNOT_CANCEL = "operation_cannot_cancel",
    OPERATION_EXPIRED = "operation_expired",
    OPERATION_IN_PROGRESS = "operation_in_progress",
    PAGINATION_CAPACITY_EXCEEDED = "pagination_capacity_exceeded",
    PAGINATION_CURSOR_EXPIRED = "pagination_cursor_expired",
    PUSH_SESSION_SUPERSEDED = "push_session_superseded",
    READ_STATE_CONFLICT = "read_state_conflict",
    RECALL_CONFIRMATION_REQUIRED = "recall_confirmation_required",
    RECALL_CONTROL_RECEIPT_UNAVAILABLE = "recall_control_receipt_unavailable",
    RECALL_MARKER_MISSING = "recall_marker_missing",
    RECALL_OPERATION_IDENTITY_CONFLICT = "recall_operation_identity_conflict",
    RECALL_SEND_EVIDENCE_LIMIT = "recall_send_evidence_limit",
    RECALL_SOURCE_IDENTITY_AMBIGUOUS = "recall_source_identity_ambiguous",
    RUNTIME_KEY_TOO_LONG = "runtime_key_too_long",
    STICKER_PROJECTION_CONFLICT = "sticker_projection_conflict",
}
