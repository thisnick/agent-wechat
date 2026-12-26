//! Wire contracts for opt-in unsafe unrecognized pushes and raw message reads.
//!
//! Kept outside `wechat-api/src/contracts.rs` (size discipline) and marked
//! `x-agent-wechat-unsafe: true` in OpenAPI so they appear in `interfaces/`
//! without being exposed in the public docs site or standard TypeScript SDK.

use serde::{Deserialize, Serialize};
use std::fmt;

/// Maximum raw push payload size sent inline in an SSE frame (512 KiB).
/// Larger payloads set `payloadOmitted: true` and are fetched via `GET /unsafe/pushes/{id}`.
pub const MAX_UNSAFE_PUSH_SSE_INLINE_BYTES: usize = 512 * 1024;

/// State of an individual unrecognized push item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum UnsafePushItemState {
    /// Unacknowledged live push awaiting a handler.
    Pending,
    /// Explicitly acknowledged live push retained until evicted.
    Handled,
    /// Read-only pre-switch retained skipped control sample.
    Retained,
}

impl UnsafePushItemState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Handled => "handled",
            Self::Retained => "retained",
        }
    }
}

impl fmt::Display for UnsafePushItemState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// State filter for `GET /v1/accounts/{a}/unsafe/pushes`.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum UnsafePushState {
    /// Only unacknowledged pushes currently awaiting a handler.
    #[default]
    Pending,
    /// Only explicitly acknowledged pushes still kept by retention.
    Handled,
    /// Both pending and acknowledged live inbox pushes.
    All,
}

impl UnsafePushState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Handled => "handled",
            Self::All => "all",
        }
    }

    pub const fn to_store_filter(self) -> wechat_store::UnsafePushStateFilter {
        match self {
            Self::Pending => wechat_store::UnsafePushStateFilter::Pending,
            Self::Handled => wechat_store::UnsafePushStateFilter::Handled,
            Self::All => wechat_store::UnsafePushStateFilter::All,
        }
    }
}

/// Outcome recorded when explicitly acknowledging an unrecognized push.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum UnsafePushAckOutcome {
    /// Handler ran and handled the push (for example via a follow-up RPC).
    #[default]
    Handled,
    /// Handler projected the push into the local profile.
    Projected,
    /// Handler or operator chose to ignore the push.
    Ignored,
}

impl UnsafePushAckOutcome {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Handled => "handled",
            Self::Projected => "projected",
            Self::Ignored => "ignored",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value {
            "projected" => Self::Projected,
            "ignored" => Self::Ignored,
            _ => Self::Handled,
        }
    }
}

/// Source subsystem that captured an unrecognized push (call signaling is always excluded).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum UnsafePushSource {
    /// Skipped NewSync, contact, or OpenIM sync command.
    SyncControl,
    /// Skipped Moments sync command or staged reply.
    MomentsControl,
    /// Skipped Favorites sync command.
    FavoriteControl,
    /// Saved incoming type-49 app message whose subtype this build did not parse.
    UnsupportedMessage,
    /// Read-only pre-switch retained skipped sync control (`includeRetained=true`).
    RetainedSyncControl,
    /// Read-only pre-switch retained skipped favorite command (`includeRetained=true`).
    RetainedFavoriteControl,
}

impl UnsafePushSource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SyncControl => "sync_control",
            Self::MomentsControl => "moments_control",
            Self::FavoriteControl => "favorite_control",
            Self::UnsupportedMessage => "unsupported_message",
            Self::RetainedSyncControl => "retained_sync_control",
            Self::RetainedFavoriteControl => "retained_favorite_control",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value {
            "moments_control" => Self::MomentsControl,
            "favorite_control" => Self::FavoriteControl,
            "unsupported_message" => Self::UnsupportedMessage,
            "retained_sync_control" => Self::RetainedSyncControl,
            "retained_favorite_control" => Self::RetainedFavoriteControl,
            _ => Self::SyncControl,
        }
    }
}

/// Metadata for one unrecognized push (never carries raw payload bytes).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UnsafePushItem {
    /// Stable push identifier (`push_<20-digit-seq>` for live inbox items, or `retained_*` when reading pre-switch retained samples).
    pub id: String,
    /// Monotonic per-account sequence number (`0` for pre-switch retained samples).
    pub seq: u64,
    /// Subsystem that captured the push.
    pub source: UnsafePushSource,
    /// Logical sync stream or source bucket (`message`, `openim`, `moments`, `favorites`, `saved_message`).
    pub stream: String,
    /// Delivery state: `pending`, `handled`, or `retained` (read-only pre-switch sample).
    pub state: UnsafePushItemState,
    /// True when this entry is a read-only pre-switch retained sample rather than a live inbox push.
    pub retained: bool,
    /// RFC 3339 timestamp when the push was recorded (omitted when unavailable on pre-switch retained rows).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub received_at: Option<String>,
    /// Byte length of the raw sealed payload.
    pub payload_bytes: usize,
    /// Sync command ID when applicable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_id: Option<i64>,
    /// AddMsg message type when applicable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_type: Option<i64>,
    /// Type-49 app message subtype when applicable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_message_type: Option<u64>,
    /// Non-sensitive classification label recorded when skipped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub classification: Option<String>,
    /// Non-sensitive reason label recorded when skipped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Non-sensitive system-message discriminator when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_kind: Option<String>,
    /// Peer category label when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer_kind: Option<String>,
    /// Status operation IDs when applicable.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub operation_ids: Vec<i64>,
    /// Saved message ID when `source` is `unsupported_message`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    /// RFC 3339 timestamp when explicitly acknowledged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acknowledged_at: Option<String>,
    /// Outcome recorded when explicitly acknowledged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<UnsafePushAckOutcome>,
}

/// Query parameters for `GET /v1/accounts/{a}/unsafe/pushes`.
#[derive(Debug, Clone, Default, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UnsafePushListQuery {
    /// Filter by state: `pending` (default), `handled`, or `all`.
    #[serde(default)]
    pub state: Option<UnsafePushState>,
    /// Pagination cursor (decimal sequence number from `nextCursor`).
    #[serde(default)]
    pub cursor: Option<String>,
    /// Maximum number of live inbox items to return (1..=512; default 100).
    #[serde(default)]
    pub limit: Option<usize>,
    /// Also include read-only pre-switch retained skipped controls (`skipped-control:` / `favorite-skipped:`); default false.
    #[serde(default)]
    pub include_retained: Option<bool>,
}

/// Metadata list returned by `GET /v1/accounts/{a}/unsafe/pushes`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UnsafePushListResponse {
    /// Matching unrecognized push metadata entries (never contains raw bytes).
    pub items: Vec<UnsafePushItem>,
    /// Decimal sequence cursor for the next page of live inbox items, when more may follow.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    /// Current count of unacknowledged live inbox pushes.
    pub pending_count: u64,
    /// Cumulative count of unacknowledged pushes evicted by the 512-entry or 30-day retention limits.
    pub evicted_count: u64,
    /// True when `includeRetained=true` omitted additional pre-switch retained samples because the page limit or scan cap was reached.
    #[serde(default)]
    pub retained_truncated: bool,
}

/// Full decrypted push returned by `GET /v1/accounts/{a}/unsafe/pushes/{id}`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UnsafePushDetailResponse {
    /// Push metadata.
    #[serde(flatten)]
    pub item: UnsafePushItem,
    /// Standard base64-encoded raw push bytes (never written to logs or the official profile).
    pub payload_base64: String,
    /// Always `false` on detail reads (inline omission only applies to SSE stream frames).
    pub payload_omitted: bool,
}

impl fmt::Debug for UnsafePushDetailResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UnsafePushDetailResponse")
            .field("item", &self.item)
            .field("payload_base64", &"<redacted>")
            .field("payload_omitted", &self.payload_omitted)
            .finish()
    }
}

/// Initial `event: hello` payload emitted on `GET /v1/accounts/{a}/unsafe/pushes/stream`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UnsafePushStreamHello {
    /// Number of currently connected unsafe-push SSE listeners for this account (including this one).
    pub listeners: usize,
    /// Number of unacknowledged pushes queued for replay.
    pub pending_count: u64,
    /// Cumulative count of unacknowledged pushes dropped by retention limits.
    pub evicted_count: u64,
}

/// One `event: caught_up` frame emitted after initial replay of pending pushes completes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UnsafePushStreamCaughtUp {
    /// Number of unacknowledged pushes at the end of initial replay.
    pub pending_count: u64,
    /// Sequence number of the last pending push scanned during initial replay, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seq: Option<u64>,
}

/// Chunk of pending SSE push events alongside scan progress so concurrent
/// acknowledgments or evictions never truncate replay.
#[derive(Debug, Clone)]
pub struct UnsafePushStreamBatch {
    /// Pending push events ready to stream in arrival order.
    pub events: Vec<UnsafePushStreamEvent>,
    /// Last pending sequence scanned in this chunk, even if that entry was concurrently acked/evicted.
    pub last_scanned_seq: Option<u64>,
    /// True when more pending rows remain after `last_scanned_seq`.
    pub has_more: bool,
}

/// One `event: push` frame emitted on `GET /v1/accounts/{a}/unsafe/pushes/stream`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UnsafePushStreamEvent {
    /// Push metadata.
    #[serde(flatten)]
    pub item: UnsafePushItem,
    /// Standard base64-encoded raw bytes when `payloadBytes <= 512 KiB`; omitted when `payloadOmitted` is true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload_base64: Option<String>,
    /// True when the raw payload exceeded 512 KiB and must be fetched via `GET /unsafe/pushes/{id}`.
    pub payload_omitted: bool,
}

impl fmt::Debug for UnsafePushStreamEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UnsafePushStreamEvent")
            .field("item", &self.item)
            .field(
                "payload_base64",
                &self.payload_base64.as_ref().map(|_| "<redacted>"),
            )
            .field("payload_omitted", &self.payload_omitted)
            .finish()
    }
}

/// Request body for `POST /v1/accounts/{a}/unsafe/pushes/{id}/ack`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UnsafePushAckRequest {
    /// Outcome recorded on the acknowledged push (`handled`, `projected`, or `ignored`; default `handled`).
    #[serde(default)]
    pub outcome: UnsafePushAckOutcome,
}

/// Response returned by `POST /v1/accounts/{a}/unsafe/pushes/{id}/ack`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UnsafePushAckResponse {
    /// Acknowledged push ID.
    pub id: String,
    /// Resulting push state (`handled`).
    pub state: UnsafePushItemState,
    /// Recorded outcome.
    pub outcome: UnsafePushAckOutcome,
    /// RFC 3339 timestamp when acknowledged.
    pub acknowledged_at: String,
}

/// Raw stored payload of a saved non-call message returned by `GET /v1/accounts/{a}/unsafe/messages/{id}/raw`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UnsafeMessageRawResponse {
    /// Public message ID.
    pub message_id: String,
    /// Thread/chat ID containing the message, when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    /// Sender username, when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender: Option<String>,
    /// Whether the message was sent by this account, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outgoing: Option<bool>,
    /// Base WeChat message type (never type 50 call records).
    pub message_type: i64,
    /// Raw official `local_type` integer as a decimal string.
    pub local_type: String,
    /// WeChat server message ID as a decimal string, when present on the stored row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_id: Option<String>,
    /// Unix creation timestamp in seconds.
    pub create_time: i64,
    /// Raw stored UTF-8 content (such as XML), when stored as text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_text: Option<String>,
    /// Standard base64-encoded raw stored content bytes, when non-UTF-8 or binary bytes are present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_base64: Option<String>,
    /// Raw stored `message_source` XML field, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

impl fmt::Debug for UnsafeMessageRawResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UnsafeMessageRawResponse")
            .field("message_id", &self.message_id)
            .field("thread_id", &self.thread_id)
            .field("message_type", &self.message_type)
            .field("local_type", &self.local_type)
            .field("server_id", &self.server_id)
            .field("create_time", &self.create_time)
            .field(
                "content_text",
                &self.content_text.as_ref().map(|_| "<redacted>"),
            )
            .field(
                "content_base64",
                &self.content_base64.as_ref().map(|_| "<redacted>"),
            )
            .field("source", &self.source.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}
