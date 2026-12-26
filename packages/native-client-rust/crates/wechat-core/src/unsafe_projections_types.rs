//! Public wire contracts and input validation for opt-in unsafe local message
//! projections (`POST /v1/accounts/{a}/unsafe/projections/messages` and
//! `DELETE /v1/accounts/{a}/unsafe/projections/{id}`).

use crate::MessageDirection;
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use ts_rs::TS;
use wechat_error::codes;

/// Event origin recorded for messages written or undone through unsafe local projection.
/// Released OpenClaw extensions (4.14+) and `main` ignore any `origin != "live"`.
pub const UNSAFE_LOCAL_ORIGIN: &str = "unsafe_local";

/// Stored WeChat message types admitted by unsafe local message projection.
/// Excludes call records (50), status notifications (51), and raw system controls (10002).
pub const ALLOWED_UNSAFE_PROJECTION_MESSAGE_TYPES: &[u32] =
    &[1, 3, 34, 42, 43, 47, 48, 49, 66, 67, 10000];

/// Maximum UTF-8 content size accepted for one unsafe local message projection (4 MiB).
pub const MAX_UNSAFE_PROJECTION_CONTENT_BYTES: usize = 4 * 1024 * 1024;
/// Maximum chat-list summary length (64 KiB).
pub const MAX_UNSAFE_PROJECTION_SUMMARY_BYTES: usize = 64 * 1024;
/// Maximum optional `<msgsource>` XML size (64 KiB).
pub const MAX_UNSAFE_PROJECTION_SOURCE_BYTES: usize = 64 * 1024;
/// Maximum `sourcePushId` length (128 bytes).
pub const MAX_UNSAFE_PROJECTION_PUSH_ID_BYTES: usize = 128;

/// Request body for `POST /v1/accounts/{a}/unsafe/projections/messages`.
#[derive(Clone, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UnsafeMessageProjectionRequest {
    /// Target chat ID (`wxid_...`, `...@chatroom`, `gh_...`, `...@openim`, etc.).
    pub thread_id: String,
    /// Whether the projected message is outgoing or incoming.
    pub direction: MessageDirection,
    /// Sender username. Defaults to the account's own username for outgoing messages and
    /// `threadId` for 1:1 incoming messages; required for incoming group messages (except type 10000).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub sender_id: Option<String>,
    /// Stored WeChat message type (`1, 3, 34, 42, 43, 47, 48, 49, 66, 67, 10000`).
    /// Type `50` (calls), `51`, and `10002` are refused.
    pub message_type: u32,
    /// Non-zero WeChat server message ID as an unsigned 64-bit decimal string.
    pub server_id: String,
    /// Message creation timestamp in Unix seconds (must be positive).
    #[ts(type = "number")]
    pub create_time: i64,
    /// Stored UTF-8 message content or XML (max 4 MiB; never logged or stored in sidecar).
    /// Call/VoIP signaling XML is refused.
    pub content: String,
    /// Optional chat-list preview summary (max 64 KiB; defaults from content/XML when omitted or empty).
    #[serde(default)]
    pub summary: String,
    /// Optional raw `<msgsource>...</msgsource>` XML (max 64 KiB; call/VoIP XML is refused).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub source: Option<String>,
    /// Optional push ID (`push_...` or `retained_...`) tying this projection to an unrecognized push
    /// so repeating the same handler call is idempotent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub source_push_id: Option<String>,
}

impl std::fmt::Debug for UnsafeMessageProjectionRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UnsafeMessageProjectionRequest")
            .field("thread_id", &self.thread_id)
            .field("direction", &self.direction)
            .field("sender_id", &self.sender_id)
            .field("message_type", &self.message_type)
            .field("server_id", &self.server_id)
            .field("create_time", &self.create_time)
            .field("content_bytes", &self.content.len())
            .field("summary_bytes", &self.summary.len())
            .field("source_bytes", &self.source.as_ref().map(String::len))
            .field("source_push_id", &self.source_push_id)
            .finish()
    }
}

/// Response from `POST /v1/accounts/{a}/unsafe/projections/messages`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UnsafeMessageProjectionResponse {
    /// Stable local projection ID (`uproj_...`) used for `DELETE /unsafe/projections/{id}`.
    pub projection_id: String,
    /// Public message ID in the official profile.
    pub message_id: String,
    /// Chat ID where the message was projected.
    pub thread_id: String,
    /// Server message ID stored on the row.
    pub server_id: String,
    /// Direction of the projected message.
    pub direction: MessageDirection,
    /// Stored WeChat message type.
    pub message_type: u32,
    /// Stored 64-bit `local_type` combining the app subtype and message type as a decimal string.
    pub local_type: String,
    /// Stored creation timestamp in Unix seconds.
    #[ts(type = "number")]
    pub create_time: i64,
    /// Event origin recorded on `message.committed` (`"unsafe_local"`).
    pub origin: String,
    /// Unrecognized push ID linked to this projection, when supplied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub source_push_id: Option<String>,
    /// True when this request wrote the row; false on an idempotent repeat.
    pub created: bool,
}

/// Response from `DELETE /v1/accounts/{a}/unsafe/projections/{id}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UnsafeMessageProjectionUndoResponse {
    /// Projection ID that was undone.
    pub projection_id: String,
    /// Public message ID of the removed row (empty if the row was never written before interruption).
    pub message_id: String,
    /// Chat ID whose session summary was repaired after removal.
    pub thread_id: String,
    /// True when a message row was removed from the official profile; false if it was already absent.
    pub deleted: bool,
    /// Event origin recorded on `thread.updated` (`"unsafe_local"`).
    pub origin: String,
}

pub(crate) fn is_group_chat_id(peer: &str) -> bool {
    peer.ends_with("@chatroom") || peer.ends_with("@im.chatroom")
}

pub(crate) fn validate_identity_field(value: &str) -> Result<()> {
    if value.is_empty() || value.len() > 512 || value.chars().any(char::is_control) {
        bail!(codes::INVALID_UNSAFE_PROJECTION);
    }
    Ok(())
}

pub(crate) fn validate_server_id(raw: &str) -> Result<u64> {
    if raw.is_empty()
        || raw.len() > 20
        || raw.starts_with('0')
        || !raw.bytes().all(|b| b.is_ascii_digit())
    {
        bail!(codes::INVALID_UNSAFE_PROJECTION);
    }
    let parsed = raw
        .parse::<u64>()
        .map_err(|_| anyhow::anyhow!(codes::INVALID_UNSAFE_PROJECTION))?;
    if parsed == 0 || parsed.to_string() != raw {
        bail!(codes::INVALID_UNSAFE_PROJECTION);
    }
    Ok(parsed)
}

pub(crate) fn validate_source_push_id(raw: &str) -> Result<()> {
    if raw.is_empty()
        || raw.len() > MAX_UNSAFE_PROJECTION_PUSH_ID_BYTES
        || !raw.bytes().all(|b| b.is_ascii_graphic())
    {
        bail!(codes::INVALID_UNSAFE_PROJECTION);
    }
    Ok(())
}

pub(crate) fn validate_projection_id(raw: &str) -> Result<()> {
    if !raw.starts_with("uproj_")
        || raw.len() > 64
        || !raw[6..]
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    {
        bail!(codes::INVALID_UNSAFE_PROJECTION);
    }
    Ok(())
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
