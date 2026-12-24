//! Contact discovery, friend request and contact update contracts.
use super::NativePageItem;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

/// Live WeChat contact discovery input. Email and broad nickname search are not supported.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeContactSearchRequest {
    /// Exact WeChat ID query, or the exact ID of a WeCom person (ending in `@openim`). Phone lookup
    /// has not been verified.
    pub query: String,
    /// The `@chatroom` group a WeCom person is a member of, to find them there as the official
    /// client does when their member card opens. Only for an `@openim` query: without it, an
    /// `@openim` query uses the ticket saved for that person, and fails with
    /// `wecom_context_required` when none is saved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub group_id: Option<String>,
}
/// Sanitized discovery preview with a short-lived account/session-bound send reference.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeContactSearch {
    /// Display query for the discovered identity.
    pub display_name: String,
    /// Opaque send reference when verification material is available; null for matches without it.
    pub recipient_ref: Option<String>,
    /// Unix seconds after which a new discovery is required.
    #[ts(type = "number")]
    pub expires_at: i64,
    /// `wecom` for a WeCom (`@openim`) person, `wechat` for anyone else.
    pub source: String,
    /// Existing request conversation for the resolved identity, when retained locally.
    pub request: Option<NativeContactRequest>,
    /// Canonical saved contact ID when membership is established for this identity.
    pub contact_id: Option<String>,
}
/// Send one greeting to a resolved person.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeContactRequestSend {
    /// Exact reference returned by discovery on this account.
    pub recipient_ref: String,
    /// Greeting supplied by the owner; no automatic default is inserted.
    pub message: String,
    /// Initial relationship privacy; omission keeps the supported default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub privacy: Option<NativeContactPrivacySettings>,
}
/// Relationship privacy selected by the account owner.
#[derive(Clone, Debug, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeContactPrivacySettings {
    /// Restrict this relationship to chats.
    pub chats_only: bool,
    /// Hide this account's Moments posts from this person.
    pub hide_my_posts: bool,
    /// Hide this person's Moments posts from this account.
    pub hide_their_posts: bool,
}
/// Update supported contact settings after inspecting their current version.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeContactUpdate {
    /// Desired relationship settings; unrelated contact flags are preserved.
    /// Send one of `privacy`, `remark`, `description`, `labelIds`, `starred`
    /// and `blocked` in one request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub privacy: Option<NativeContactPrivacySettings>,
    /// New personal remark: a string sets it, `null` clears it, and omitting
    /// it keeps the current remark. Outer whitespace is removed. For a WeCom
    /// contact, the operation finishes when contact sync brings the remark.
    #[serde(
        default,
        deserialize_with = "present_value",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional, type = "string | null")]
    #[schemars(with = "Option<String>")]
    pub remark: Option<Option<String>>,
    /// New private description, which only this account sees: a string sets it,
    /// `null` clears it, and omitting it keeps the current one. Outer
    /// whitespace is removed, line breaks are kept, and the text can take 4,096
    /// bytes. Only for ordinary contacts.
    #[serde(
        default,
        deserialize_with = "present_value",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional, type = "string | null")]
    #[schemars(with = "Option<String>")]
    pub description: Option<Option<String>>,
    /// The contact's complete new set of labels, as IDs from
    /// `GET /contact-labels`; `[]` removes all of them. The contact's `labels`
    /// change when WeChat sends the contact back through contact sync. WeCom
    /// contacts take no labels (`wecom_labels_unsupported`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub label_ids: Option<Vec<u32>>,
    /// Star (`true`) or unstar (`false`) the contact, ordinary or WeCom.
    /// Groups can't be starred.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub starred: Option<bool>,
    /// Block (`true`) or unblock (`false`) the contact, ordinary or WeCom. A
    /// blocked contact stays in `GET /contacts` with `blocked: true`; chat
    /// history stays. Groups can't be blocked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub blocked: Option<bool>,
    /// Version from the contact's `privacyVersion` on this account.
    pub expected_version: String,
}
/// Keep an explicit `null` (clear) distinct from an omitted field (unchanged).
fn present_value<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}
/// Accept the inspected request with optional initial relationship privacy.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeContactRequestAccept {
    /// Current request version returned by get/list.
    pub expected_version: String,
    /// Initial relationship privacy; omission keeps the supported default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub privacy: Option<NativeContactPrivacySettings>,
}
/// Precondition for accepting or locally deleting the inspected request.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeContactRequestVersion {
    /// Current request version returned by get/list.
    pub expected_version: String,
}
/// One saved verification-history entry without protocol tickets or XML.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeContactRequestMessage {
    /// Original server ID as a decimal string; sent entries may use zero.
    pub server_id: String,
    /// Verification text, treated as untrusted display data.
    pub message: String,
    /// Original event time in Unix seconds.
    #[ts(type = "number")]
    pub created_at: i64,
    /// Incoming or outgoing.
    pub direction: String,
}
/// One per-peer canonical request conversation with a current action/version.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeContactRequest {
    /// Opaque request identity.
    pub id: String,
    /// Saved peer identity; does not itself establish friendship.
    pub peer_id: String,
    /// Saved contact label or retained peer identity.
    pub display_name: String,
    /// Incoming or outgoing current row direction.
    pub direction: String,
    /// Current verification text.
    pub message: String,
    /// Current row time in Unix seconds.
    #[ts(type = "number")]
    pub updated_at: i64,
    /// Exact version for accept/delete preconditions.
    pub version: String,
    /// Whether current canonical membership establishes a contact.
    pub is_contact: bool,
    /// Whether the current incoming request can be accepted locally.
    pub actionable: bool,
    /// Incoming request needing attention in navigation badges.
    pub attention: bool,
    /// `contact`, `request_received` or `request_sent`; history is not server pending proof.
    pub state: String,
    /// Retained per-message verification history.
    pub history: Vec<NativeContactRequestMessage>,
}
/// One page of per-peer request conversations.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeContactRequestPage {
    /// Canonical request rows in update-time order.
    pub items: Vec<NativePageItem<NativeContactRequest>>,
    /// Opaque continuation, or null after the final page.
    pub next_cursor: Option<String>,
    /// Version of this filtered result collection.
    pub source_generation: String,
    /// Local profile coverage description.
    #[ts(type = "unknown")]
    pub coverage: Value,
    /// Incoming actionable rows needing attention across all filters.
    pub pending_incoming_count: u32,
    /// Event boundary of the retained list, for continuing the existing account event stream.
    pub as_of_event_cursor: String,
}
/// Request-list filters. Both directions are included when omitted.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeContactRequestQuery {
    /// Incoming or outgoing direction.
    pub direction: Option<String>,
    /// Include only current acceptance candidates when true.
    pub actionable: Option<bool>,
    /// Match saved labels, peer identities or verification text.
    pub search: Option<String>,
    /// Page size, from 1 to 200; default 50.
    pub limit: Option<usize>,
    /// Exact continuation from the same query.
    pub cursor: Option<String>,
}
