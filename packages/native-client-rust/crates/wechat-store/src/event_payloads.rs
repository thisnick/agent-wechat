//! Payloads of the consumer event kinds that this crate appends, or that
//! callers in other crates hand to it. Fields are declared in the order of
//! their JSON names, the order the events had when they were built as JSON
//! maps.
use crate::event_catalogue::{EventKind, EventPayload};
use crate::{AccountSettings, MediaJobRecord, SendIntent};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

/// Data of `operation.updated`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OperationUpdatedEvent {
    /// ID of the operation. Read it with the operations route for its result.
    pub id: String,
    /// Kind of operation, such as `login`, `logout`, `recall`, `group_mutation` or `moment_post`.
    pub kind: String,
    /// The operation's new state, such as `running`, `succeeded`, `failed` or `needs_review`.
    pub state: String,
}
impl EventPayload for OperationUpdatedEvent {
    const KIND: EventKind = EventKind::OperationUpdated;
}
impl OperationUpdatedEvent {
    /// The event of an operation's current state.
    pub fn of(op: &crate::Operation) -> Self {
        Self::new(&op.id, &op.kind, &op.state)
    }
    /// The event of operation `id` of `kind` reaching `state`.
    pub fn new(id: &str, kind: &str, state: &str) -> Self {
        Self {
            id: id.to_owned(),
            kind: kind.to_owned(),
            state: state.to_owned(),
        }
    }
}

/// Data of `send.updated`: the text send's record, or for an attachment the
/// same record as its `job.updated` event.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(untagged)]
pub enum SendUpdatedEvent {
    /// A text send.
    Text(SendIntent),
    /// An attachment send, once it reached a final state.
    Media(JobUpdatedEvent),
}
impl EventPayload for SendUpdatedEvent {
    const KIND: EventKind = EventKind::SendUpdated;
}

/// Data of `job.updated`: a media job's state. Fields that the job has not
/// reached yet are null.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobUpdatedEvent {
    /// ID of the account the job belongs to.
    pub account_id: String,
    /// ID of the attachment being downloaded. Null for sends.
    pub asset_id: Option<String>,
    /// How many times the job has been started, not counting a batch's automatic retries.
    pub attempts: u32,
    /// True when a cancel has been requested for the job.
    pub cancel_requested: bool,
    /// Bytes transferred so far, when the job reports progress.
    #[ts(type = "number | null")]
    pub completed_bytes: Option<u64>,
    /// When the job was created, as an RFC 3339 time.
    pub created_at: String,
    /// Job ID.
    pub id: String,
    /// Job ID again, under the name other events use.
    pub job_id: String,
    /// Kind of job, such as `send`, `download` or `sticker_prepare`.
    pub kind: String,
    /// Current step, such as `queued`, `uploading`, `submitting` or `completed`.
    pub phase: String,
    /// Error code of the last failure. Null when there has been none.
    pub reason: Option<String>,
    /// Details of the outcome. Its fields depend on the job; null until there is something to
    /// report.
    #[ts(type = "unknown")]
    pub result: Value,
    /// True when the job can be retried.
    pub retryable: bool,
    /// WeChat's ID of the sent message once WeChat accepted it.
    pub server_message_id: Option<String>,
    /// ID of the uploaded source being sent. Null for downloads.
    pub source_id: Option<String>,
    /// Where the job stands, such as `queued`, `running`, `available`, `accepted`, `failed` or
    /// `needs_review`.
    pub state: String,
    /// ID of the chat a send goes to. Null for downloads.
    pub thread_id: Option<String>,
    /// Total bytes to transfer, when known.
    #[ts(type = "number | null")]
    pub total_bytes: Option<u64>,
    /// When the job last changed, as an RFC 3339 time.
    pub updated_at: String,
}
impl EventPayload for JobUpdatedEvent {
    const KIND: EventKind = EventKind::JobUpdated;
}
impl JobUpdatedEvent {
    /// The event of a job's saved row.
    pub(crate) fn of(account: &str, row: &MediaJobRecord) -> Self {
        let text = |field: &str| row.data[field].as_str().map(str::to_owned);
        Self {
            account_id: account.to_owned(),
            asset_id: text("assetId"),
            attempts: row.attempts,
            cancel_requested: row.cancel_requested,
            completed_bytes: row.data["completedBytes"].as_u64(),
            created_at: row.created_at.clone(),
            id: row.id.clone(),
            job_id: row.id.clone(),
            kind: row.kind.clone(),
            phase: row.phase.clone(),
            reason: row.error_code.clone(),
            result: row.data["result"].clone(),
            retryable: row.retryable,
            server_message_id: text("serverMessageId"),
            source_id: text("sourceId"),
            state: row.state.clone(),
            thread_id: text("threadId"),
            total_bytes: row.data["totalBytes"].as_u64(),
            updated_at: row.updated_at.clone(),
        }
    }
}

/// Data of `media.ready`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MediaReadyEvent {
    /// ID of the account.
    pub account_id: String,
    /// ID of the attachment whose bytes can now be read.
    pub asset_id: String,
    /// ID of the job that fetched it. Null when no job did, such as bytes found in the profile.
    pub job_id: Option<String>,
}
impl EventPayload for MediaReadyEvent {
    const KIND: EventKind = EventKind::MediaReady;
}
impl MediaReadyEvent {
    /// The event of attachment `asset` becoming available, with its metadata.
    pub(crate) fn of(account: &str, asset: &str, metadata: &Value) -> Self {
        Self {
            account_id: account.to_owned(),
            asset_id: asset.to_owned(),
            job_id: metadata["jobId"].as_str().map(str::to_owned),
        }
    }
}

/// Data of `message.recalled`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MessageRecalledEvent {
    /// ID of the recalled message, when it is saved here. Omitted otherwise.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    /// When the daemon saw the recall, as an RFC 3339 time.
    pub observed_at: String,
    /// How the recall arrived, such as `live`, `catchup` or `local_recall`.
    pub origin: String,
    /// When the message was recalled, as an RFC 3339 time, when WeChat said. Omitted otherwise.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recalled_at: Option<String>,
    /// True when the message's row was deleted rather than replaced by a recall notice, as for a
    /// pat. Omitted otherwise.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removed: Option<bool>,
    /// WeChat's ID of the recalled message, as a string.
    pub server_id: String,
    /// ID of the chat.
    pub thread_id: String,
}
impl EventPayload for MessageRecalledEvent {
    const KIND: EventKind = EventKind::MessageRecalled;
}

/// What marking a chat read changed in the profile.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadReadEffect {
    /// When the chat was last marked read, as Unix seconds.
    #[ts(type = "number")]
    pub last_clear_unread_timestamp: i64,
    /// How many unread markers were removed.
    #[ts(type = "number")]
    pub removed_unread_rows: usize,
    /// True when the chat is in the chat list.
    pub session_present: bool,
    /// Unread count after the change.
    #[ts(type = "number")]
    pub unread_count_after: i64,
    /// Unread count before the change.
    #[ts(type = "number")]
    pub unread_count_before: i64,
    /// True when the whole chat was marked read.
    pub whole_thread: bool,
}

/// Data of `thread.read-state`. Which fields are present depends on where the
/// read came from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadReadStateEvent {
    /// False when a sync command marked only part of the chat read. Omitted otherwise.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub complete_control: Option<bool>,
    /// IDs of the messages marked read, when particular messages were. Omitted otherwise.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_ids: Option<Vec<String>>,
    /// Where the read came from, such as `remote_read`, when another device marked the chat read.
    /// Omitted for reads made here.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    /// What the change did in the profile, when another device marked the chat read. Null when
    /// nothing was recorded.
    #[ts(optional)]
    #[schemars(extend("x-sends-null" = true))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub projection: Option<Option<ThreadReadEffect>>,
    /// `thread` when the whole chat up to `throughTime` was marked read. Omitted otherwise.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_scope: Option<String>,
    /// Messages up to this time, in Unix seconds, were marked read. Omitted when particular
    /// messages were.
    #[ts(optional, type = "number")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub through_time: Option<i64>,
    /// ID of the chat.
    pub thread_id: String,
    /// The chat's new `readStateVersion`, when the read was made here. Omitted otherwise.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}
impl EventPayload for ThreadReadStateEvent {
    const KIND: EventKind = EventKind::ThreadReadState;
}

/// Data of `account.updated`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AccountUpdatedEvent {
    /// ID of the account.
    pub account_id: String,
    /// The account's new sign-in state, such as `logged_out` or `saved_unvalidated`, when it
    /// changed. Omitted otherwise.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authentication: Option<String>,
    /// True when signing out also stopped the saved sign-in from being used again. Omitted
    /// otherwise.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_login_suppressed: Option<bool>,
    /// The account's new connection state, `disconnected`, when it changed. Omitted otherwise.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection: Option<String>,
}
impl EventPayload for AccountUpdatedEvent {
    const KIND: EventKind = EventKind::AccountUpdated;
}

/// Data of `account.settings_updated`.
#[derive(Clone, Debug, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AccountSettingsUpdatedEvent {
    /// ID of the account.
    pub account_id: String,
    /// The settings as they were saved.
    pub settings: AccountSettings,
}
impl EventPayload for AccountSettingsUpdatedEvent {
    const KIND: EventKind = EventKind::AccountSettingsUpdated;
}

/// A sticker collection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StickerCollectionId {
    /// The account's saved stickers.
    Saved,
    /// The sticker packs the account added.
    Packs,
}

/// Data of `sticker-collections.changed`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StickerCollectionsChangedEvent {
    /// Which collection changed.
    pub collection_id: StickerCollectionId,
    /// The collection's new revision.
    pub revision: String,
}
impl EventPayload for StickerCollectionsChangedEvent {
    const KIND: EventKind = EventKind::StickerCollectionsChanged;
}

/// How much of a change reached the profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProfileProjection {
    /// Every part of the change was saved.
    Complete,
    /// Some parts were saved; reading the item again shows what is there.
    Partial,
}

/// What a metadata fetch saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MetadataKind {
    /// Contact records.
    Contacts,
    /// A page of the account's groups.
    GroupCatalog,
    /// A page of the account's contacts.
    ContactCatalog,
    /// A group's members.
    Members,
    /// A group's details.
    GroupDetail,
    /// An avatar image.
    Avatar,
}

/// Data of `metadata.changed`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MetadataChangedEvent {
    /// How many fetched items could not be saved.
    #[ts(type = "number")]
    pub failed_items: usize,
    /// What was fetched.
    pub kind: MetadataKind,
    /// Whether everything fetched was saved.
    pub profile_projection: ProfileProjection,
    /// ID of the fetch.
    pub receipt_id: String,
    /// How many records were saved.
    #[ts(type = "number")]
    pub record_count: usize,
}
impl EventPayload for MetadataChangedEvent {
    const KIND: EventKind = EventKind::MetadataChanged;
}
