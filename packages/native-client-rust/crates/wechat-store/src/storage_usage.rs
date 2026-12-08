//! The storage report `GET /storage` returns. Retention fills it in.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Row count and stored bytes of one table or runtime family.
#[derive(Debug, Clone, Serialize, Deserialize, ts_rs::TS, schemars::JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StorageCount {
    /// Table name or runtime key family prefix.
    pub name: String,
    /// Number of stored rows in this table or family.
    #[ts(type = "number")]
    pub rows: i64,
    /// Stored payload bytes across those rows.
    #[ts(type = "number")]
    pub bytes: i64,
}
/// Size of an account sidecar and the unresolved work that keeps records whole.
#[derive(Debug, Clone, Serialize, Deserialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StorageUsage {
    /// Total allocated size of `control.sqlite` in bytes.
    #[ts(type = "number")]
    pub file_bytes: i64,
    /// Unused freelist bytes inside `control.sqlite`.
    #[ts(type = "number")]
    pub free_bytes: i64,
    /// Per-table row and byte counts, largest first.
    pub tables: Vec<StorageCount>,
    /// The largest runtime key families, by stored bytes.
    pub runtime_families: Vec<StorageCount>,
    /// Records retention keeps whole until they finish or expire.
    #[ts(type = "Record<string, number>")]
    pub unresolved: BTreeMap<String, i64>,
    /// Status and system controls (AddMsg types 51 and 10002) recorded by an
    /// earlier version as keeping sync batches blocked, by form. Such
    /// controls are now skipped (see `skipped_controls`), so this only lists
    /// batches no retry has reached yet. Batches waiting on local work, such
    /// as a group refresh, aren't listed.
    pub blocked_controls: Vec<BlockedControlCount>,
    /// Commands this build couldn't apply and skipped as handled, by form.
    /// The labels are kept for good, like the commands' raw bytes, so a later
    /// version can find and apply them.
    pub skipped_controls: Vec<SkippedControlCount>,
    /// Number of retired idempotency key and operation ID digests kept to prevent replay.
    #[ts(type = "number")]
    pub retired_keys: i64,
}
/// Commands of one form that keep sync batches blocked. Labels only: never a
/// peer's identity or the control's contents.
#[derive(Debug, Clone, Serialize, Deserialize, ts_rs::TS, schemars::JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BlockedControlCount {
    /// AddMsg type, such as 51 (status) or 10002 (system).
    #[ts(type = "number | null")]
    pub message_type: Option<i64>,
    /// Status operation IDs, as a JSON array.
    pub operation_ids: Option<String>,
    /// System message kind, such as `dynacfg`.
    pub system_kind: Option<String>,
    /// `group`, `excluded`, `classified` or `ordinary`.
    pub peer_kind: Option<String>,
    /// Why the command is blocked.
    pub reason: Option<String>,
    /// Number of blocked commands matching this form.
    #[ts(type = "number")]
    pub commands: i64,
    /// Number of distinct sync batches blocked by this form.
    #[ts(type = "number")]
    pub batches: i64,
}

/// Commands of one form that were skipped as handled because this build
/// can't apply them. Labels only: never a peer's identity or the command's
/// contents.
#[derive(
    Debug, Clone, Default, Serialize, Deserialize, ts_rs::TS, schemars::JsonSchema, PartialEq, Eq,
)]
#[serde(rename_all = "camelCase")]
pub struct SkippedControlCount {
    /// Sync command ID, such as 5 (AddMsg) or 44.
    #[ts(type = "number | null")]
    pub command_id: Option<i64>,
    /// AddMsg type, such as 51 (status) or 10002 (system).
    #[ts(type = "number | null")]
    pub message_type: Option<i64>,
    /// What kind of command it was, such as `status_notification`.
    pub classification: Option<String>,
    /// Status operation IDs, as a JSON array.
    pub operation_ids: Option<String>,
    /// System message kind, such as `dynacfg`.
    pub system_kind: Option<String>,
    /// `group`, `excluded`, `classified` or `ordinary`.
    pub peer_kind: Option<String>,
    /// Why this build can't apply it.
    pub reason: Option<String>,
    /// Number of skipped commands matching this form.
    #[ts(type = "number")]
    pub commands: i64,
    /// Number of distinct sync batches containing this skipped form.
    #[ts(type = "number")]
    pub batches: i64,
}
