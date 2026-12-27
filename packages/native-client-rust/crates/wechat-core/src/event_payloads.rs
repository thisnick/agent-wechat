//! Payloads of the consumer event kinds that only this crate appends. The
//! kinds themselves, and the payloads the store appends, are in
//! `wechat_store::EventKind` and its payload types. Fields are declared in
//! the order of their JSON names, the order the events had when they were
//! built as JSON maps.
use crate::moments_types::{MomentNotice, MomentNoticeRemoved};
use crate::FavoritesReport;
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use wechat_protocol::favorites::FavoriteSyncScene;
use wechat_store::{EventKind, EventPayload, ProfileProjection};

/// Whether a message was received or sent by this account.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MessageDirection {
    /// Received from someone else.
    Incoming,
    /// Sent by this account, here or on another device.
    Outgoing,
}

impl MessageDirection {
    /// The direction of a message whose `outgoing` flag is `outgoing`.
    pub fn of(outgoing: bool) -> Self {
        if outgoing {
            Self::Outgoing
        } else {
            Self::Incoming
        }
    }
}

/// Data of `message.committed`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MessageCommittedEvent {
    /// Whether the message was received or sent.
    pub direction: MessageDirection,
    /// ID of the saved message.
    pub message_id: String,
    /// How the message arrived, such as `live`, `catchup`, `local_send` or `contact_sync`.
    pub origin: String,
    /// ID of the chat the message is in.
    pub thread_id: String,
}
impl EventPayload for MessageCommittedEvent {
    const KIND: EventKind = EventKind::MessageCommitted;
}

/// Why a saved message changed, sent as `change` in its `message.updated` event.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MessageChange {
    /// An upload notice became the file it announced; the message ID stays.
    FileUploadCompleted,
    /// An upload notice was deleted because its file was already saved or was
    /// recalled first. The message no longer exists.
    FileUploadRemoved,
    /// A transfer or red packet changed status, such as accepted, refused or
    /// expired.
    PaymentStatusChanged,
    /// A voice note that was still being recorded finished.
    VoiceNoteFinished,
    /// A forwarded chat history's full content was fetched and saved.
    ChatHistoryExpanded,
    /// WeChat's safety check of the message was saved or updated.
    SecurityChecked,
}

/// Data of `message.updated`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MessageUpdatedEvent {
    /// Why the message changed, when the daemon reports it. Omitted otherwise; read the message
    /// again to see what changed.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change: Option<MessageChange>,
    /// Whether the message was received or sent.
    pub direction: MessageDirection,
    /// ID of the message.
    pub message_id: String,
    /// How the change arrived, such as `live` or `catchup`.
    pub origin: String,
    /// ID of the chat the message is in.
    pub thread_id: String,
}
impl EventPayload for MessageUpdatedEvent {
    const KIND: EventKind = EventKind::MessageUpdated;
}

/// Data of `thread.updated`. Which fields are present depends on what changed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadUpdatedEvent {
    /// ID of the operation that changed the chat, when one did. Omitted otherwise.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<String>,
    /// How the change arrived, such as `native_mutation`, `contact_sync`, `live` or `catchup`.
    /// Omitted when `source` says it.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    /// True when the chat was marked unread by hand, here or on another device. Omitted otherwise;
    /// a `thread.read-state` event reports that the chat was read, which removes the mark.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub marked_unread: Option<bool>,
    /// The chat's new pin setting, when that changed. Omitted otherwise.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned: Option<bool>,
    /// True when the chat must be read again to see the change. Omitted otherwise.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refetch_required: Option<bool>,
    /// What changed the chat, such as `remote_sync`, `metadata_refresh` or `pat_recall`.
    /// Omitted for changes made here.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// ID of the chat.
    pub thread_id: String,
}
impl EventPayload for ThreadUpdatedEvent {
    const KIND: EventKind = EventKind::ThreadUpdated;
}
impl ThreadUpdatedEvent {
    /// An event for chat `thread` with no other field set.
    pub fn of(thread: &str) -> Self {
        Self {
            operation_id: None,
            origin: None,
            marked_unread: None,
            pinned: None,
            refetch_required: None,
            source: None,
            thread_id: thread.to_owned(),
        }
    }
}

/// Data of `group.updated`. Which fields are present depends on what changed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GroupUpdatedEvent {
    /// The change an operation made, such as `rename` or `add_members`, when an operation made
    /// it. Omitted otherwise.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    /// Whether the group's announcement was fetched again, after a sync. Omitted otherwise.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub announcement_refreshed: Option<bool>,
    /// ID of the group. Null only when an operation finished before WeChat named the group.
    pub group_id: Option<String>,
    /// Whether the group's members were fetched again. Omitted when that was not attempted.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub members_refreshed: Option<bool>,
    /// ID of the operation that changed the group, when one did. Omitted otherwise.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<String>,
    /// How the change arrived, such as `live`, `catchup` or `contact_sync`. Omitted when
    /// `source` says it.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    /// Whether the whole change reached the profile.
    pub profile_projection: ProfileProjection,
    /// How many of the operation's steps WeChat answered, for an operation. Omitted otherwise.
    #[ts(optional, type = "number")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt_count: Option<usize>,
    /// `accepted_steps` when WeChat accepted an operation's steps. Omitted otherwise.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_outcome: Option<String>,
    /// What changed the group: `native_mutation`, `remote_sync`, `remote_sync_refresh` or
    /// `metadata_refresh`.
    pub source: String,
}
impl EventPayload for GroupUpdatedEvent {
    const KIND: EventKind = EventKind::GroupUpdated;
}
impl GroupUpdatedEvent {
    /// An event for group `group`, changed by `source`, with no other optional field set.
    pub fn of(group: &str, source: &str, projection: ProfileProjection) -> Self {
        Self {
            action: None,
            announcement_refreshed: None,
            group_id: Some(group.to_owned()),
            members_refreshed: None,
            operation_id: None,
            origin: None,
            profile_projection: projection,
            receipt_count: None,
            remote_outcome: None,
            source: source.to_owned(),
        }
    }
}

/// Data of `contact.updated`. Which fields are present depends on what changed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ContactUpdatedEvent {
    /// The change an operation made, such as `update_remark` or `mute`, when an operation made
    /// it. Omitted otherwise.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    /// ID of the contact. Null only when an operation did not record it.
    pub contact_id: Option<String>,
    /// ID of the operation that changed the contact, when one did. Omitted otherwise.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<String>,
    /// How the change arrived: `live`, `catchup` or `contact_sync` when it came from WeChat,
    /// `native_mutation` for a mute set here, `lookup` when a lookup that gave up released the
    /// contact's saved settings. Omitted for other edits made here.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    /// The contact's new relationship to this account, such as `removed`, when that changed.
    /// Omitted otherwise.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relationship: Option<String>,
    /// ID of a friend request the operation recorded, for an edit operation such as
    /// `update_remark`. Null when it recorded none; omitted for other changes.
    #[ts(optional)]
    #[schemars(extend("x-sends-null" = true))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<Option<String>>,
    /// Where the change came from, for a change WeChat sent. Omitted otherwise.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<ContactChangeSource>,
}
impl EventPayload for ContactUpdatedEvent {
    const KIND: EventKind = EventKind::ContactUpdated;
}
impl ContactUpdatedEvent {
    /// An event for contact `contact` with no other field set.
    pub fn of(contact: &str) -> Self {
        Self {
            action: None,
            contact_id: Some(contact.to_owned()),
            operation_id: None,
            origin: None,
            relationship: None,
            request_id: None,
            source: None,
        }
    }
}

/// Where a `contact.updated` change WeChat sent came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ContactChangeSource {
    /// A contact record in a sync from WeChat. A contact sync sends many.
    RemoteSync,
    /// A WeChat Work contact change.
    Openim,
}

/// Data of `friend_request.updated`. Which fields are present depends on what
/// changed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FriendRequestUpdatedEvent {
    /// The change an operation made, such as `accept_friend`, when an operation made it.
    /// Omitted otherwise.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    /// ID of the contact the operation recorded, for an operation. Null when it recorded none;
    /// omitted otherwise.
    #[ts(optional)]
    #[schemars(extend("x-sends-null" = true))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contact_id: Option<Option<String>>,
    /// ID of the operation that changed the request, when one did. Omitted otherwise.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<String>,
    /// ID of the friend request. Null only when an operation did not record it.
    pub request_id: Option<String>,
    /// What changed the request: `contact_sync` or `remote_sync`. Omitted for operations.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}
impl EventPayload for FriendRequestUpdatedEvent {
    const KIND: EventKind = EventKind::FriendRequestUpdated;
}

/// Data of `contacts.labels.updated`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ContactLabelsUpdatedEvent {
    /// How many labels the account has now.
    #[ts(type = "number")]
    pub label_count: usize,
}
impl EventPayload for ContactLabelsUpdatedEvent {
    const KIND: EventKind = EventKind::ContactLabelsUpdated;
}

/// What happened to the connection, in `account.connection`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionState {
    /// WeChat issued a new session and the account stays signed in: after it rejected
    /// the session (`source` and `serviceCode` say which request), or on the daemon's
    /// renewal schedule (neither is present).
    Renewed,
    /// WeChat no longer accepts the session. The account must sign in again.
    AuthRequired,
    /// WeChat could not be reached.
    ConnectionUnavailable,
    /// A problem on the computer the daemon runs on stopped it; `code` says
    /// which.
    LocalError,
}

/// How the one renewal attempt after a rejected session ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RenewalOutcome {
    /// WeChat issued a new session.
    Accepted,
    /// WeChat answered the renewal with a service code, such as `-100` after
    /// another device took the account over.
    Rejected,
    /// The renewal was sent but did not complete, its result could not be
    /// saved, or it changed nothing.
    Failed,
    /// The renewal was never sent, so the next rejection may try again.
    NotSent,
    /// The rejected session came from a renewal after this kind of request
    /// was rejected, and that kind has not been accepted since.
    AlreadyRenewed,
}

/// The renewal attempted before an account was signed out.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RenewalReport {
    /// How the renewal ended.
    pub outcome: RenewalOutcome,
    /// The code WeChat answered the renewal with, when it rejected it. Null otherwise.
    pub service_code: Option<i32>,
}

/// Data of `account.connection`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AccountConnectionEvent {
    /// `logged_out` when the account was signed out. Omitted otherwise.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authentication: Option<String>,
    /// The problem on this computer, with the `local_error` state. Omitted otherwise.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<crate::LocalFault>,
    /// The renewal tried before signing out, when one was. Omitted otherwise.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renewal: Option<RenewalReport>,
    /// WeChat's service code, `-13` when it rejected the session. Null when the session was
    /// missing rather than rejected; omitted when unrelated to a rejection.
    #[ts(optional)]
    #[schemars(extend("x-sends-null" = true))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_code: Option<Option<i32>>,
    /// The kind of request WeChat rejected. Omitted when unrelated to a rejection.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// What happened.
    pub state: ConnectionState,
}
impl EventPayload for AccountConnectionEvent {
    const KIND: EventKind = EventKind::AccountConnection;
}

/// Why a Favorites sync ran. Only the schema uses this; the payload carries
/// the protocol's own enum.
#[derive(schemars::JsonSchema)]
#[schemars(rename = "FavoriteSyncScene")]
#[serde(rename_all = "snake_case")]
#[allow(dead_code)]
enum FavoriteSyncSceneSchema {
    /// The Favorites view was opened.
    Opened,
    /// WeChat announced a Favorites change on the persistent connection.
    Notified,
    /// Catching up after sign-in.
    Login,
}

/// Data of `favorites.sync`.
#[derive(Serialize, TS, schemars::JsonSchema)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum FavoritesSyncEvent {
    /// The run finished.
    Complete {
        /// What the run saved.
        report: FavoritesReport,
        /// Why the run started.
        #[ts(type = "\"opened\" | \"notified\" | \"login\"")]
        #[schemars(with = "FavoriteSyncSceneSchema")]
        scene: FavoriteSyncScene,
    },
    /// The run stopped with an error.
    Failed {
        /// Error code of the failure, when it has one. Null otherwise.
        #[serde(rename = "errorCode")]
        error_code: Option<&'static str>,
        /// Why the run started.
        #[ts(type = "\"opened\" | \"notified\" | \"login\"")]
        #[schemars(with = "FavoriteSyncSceneSchema")]
        scene: FavoriteSyncScene,
    },
}
impl EventPayload for FavoritesSyncEvent {
    const KIND: EventKind = EventKind::FavoritesSync;
}

impl EventPayload for MomentNotice {
    const KIND: EventKind = EventKind::MomentNoticeCommitted;
}

impl EventPayload for MomentNoticeRemoved {
    const KIND: EventKind = EventKind::MomentNoticeRemoved;
}

/// Where a `moment_notice.read` change came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MomentNoticeReadOrigin {
    /// Marked read locally through this daemon.
    Local,
    /// Marked read on another device of this account.
    Remote,
}

/// Data of `moment_notice.read`. Local reads emit when at least one stored
/// notice changed from unread to read; remote controls emit once per receipt
/// even when `updated` is 0.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MomentNoticeReadEvent {
    /// Where the read came from: `local` or `remote`.
    pub origin: MomentNoticeReadOrigin,
    /// Read-through cutoff in Unix seconds: for `local` reads, the highest
    /// `create_time` across stored notices (or null when none has a positive
    /// timestamp); for `remote` reads, the cutoff sent by the other device (or
    /// null when the remote control omitted one to clear all unread notices).
    pub up_to: Option<u32>,
    /// How many stored unread notices were marked read.
    #[ts(type = "number")]
    pub updated: usize,
}
impl EventPayload for MomentNoticeReadEvent {
    const KIND: EventKind = EventKind::MomentNoticeRead;
}

/// Data of `moment_feed.updated`: Moments sync observed a newer unread friend
/// post (`SnsTopItem_1`). Self-authored posts do not update `SnsTopItem_1` and
/// emit `moment.published` instead. WeChat coalesces multiple friend posts
/// between syncs into only the latest post and does not deliver them into
/// `SnsTimeLine`, so consumers should call `GET /v1/accounts/{a}/moments` to
/// fetch page 1.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MomentFeedUpdatedEvent {
    /// Latest friend post ID observed in Moments sync, an unsigned 64-bit
    /// number written in decimal.
    pub latest_moment_id: String,
    /// Author's WeChat ID.
    pub author: String,
    /// Author's display name from the sync object, when given.
    pub author_name: Option<String>,
    /// Creation time of that latest post in Unix seconds.
    pub created_at: i64,
}
impl EventPayload for MomentFeedUpdatedEvent {
    const KIND: EventKind = EventKind::MomentFeedUpdated;
}

/// Where a `moment_feed.read` change came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MomentFeedReadOrigin {
    /// Marked read locally through this daemon.
    Local,
    /// Marked read on another device of this account (`MomentsTimelineStatus`).
    Remote,
}

/// Data of `moment_feed.read`. Local reads emit when the stored feed indicator
/// changed from unread to read; remote controls emit once per receipt even when
/// `cleared` is false.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MomentFeedReadEvent {
    /// Where the read came from: `local` or `remote`.
    pub origin: MomentFeedReadOrigin,
    /// Read-through cutoff in Unix seconds: for `local` reads, the value
    /// stored in `SnsTopItem_1` (or null when no feed indicator row is
    /// stored); for `remote` reads, the cutoff sent by the other device (or
    /// the outer status notification timestamp when `<arg>` carried none).
    pub up_to: Option<u32>,
    /// Whether the stored feed indicator changed from unread to read.
    pub cleared: bool,
}
impl EventPayload for MomentFeedReadEvent {
    const KIND: EventKind = EventKind::MomentFeedRead;
}

/// Where a `moment.published` post was first observed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MomentPublishedOrigin {
    /// Recorded locally from this daemon's publish reply
    /// (`POST /v1/accounts/{a}/moments`).
    Local,
    /// First observed in Moments sync (`CmdId 45`), usually from another
    /// device; a post sent through this daemon can occasionally arrive this
    /// way after an early sync echo or a lost publish reply.
    Remote,
}

/// Data of `moment.published`: this account published a Moments post, recorded
/// locally from this daemon's publish reply or first observed via Moments sync.
/// Announced at most once per post ID.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MomentPublishedEvent {
    /// Post ID, an unsigned 64-bit number written in decimal.
    pub moment_id: String,
    /// This account's own WeChat ID.
    pub author: String,
    /// Author's display name from WeChat's post object, when given.
    pub author_name: Option<String>,
    /// Creation time of the post in Unix seconds.
    pub created_at: i64,
    /// Where the publish was first observed: `local` when recorded from this
    /// daemon's publish reply, or `remote` when first observed in Moments sync
    /// (usually from another device, though a post sent through this daemon can
    /// occasionally arrive this way).
    pub origin: MomentPublishedOrigin,
    /// ID of the `moment_post` operation when `origin` is `local`. Omitted
    /// when `origin` is `remote`.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<String>,
}
impl EventPayload for MomentPublishedEvent {
    const KIND: EventKind = EventKind::MomentPublished;
}

/// What marking a chat read changed, as `thread.read-state` reports it.
pub(crate) fn read_effect(
    projection: &wechat_profile::ThreadReadProjection,
) -> wechat_store::ThreadReadEffect {
    wechat_store::ThreadReadEffect {
        last_clear_unread_timestamp: projection.last_clear_unread_timestamp,
        removed_unread_rows: projection.removed_unread_rows,
        session_present: projection.session_present,
        unread_count_after: projection.unread_count_after,
        unread_count_before: projection.unread_count_before,
        whole_thread: projection.whole_thread,
    }
}
