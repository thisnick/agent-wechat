//! Canonical wire contracts, consumed by response validation and SDK generation.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;
#[path = "contracts_contact.rs"]
mod contact;
#[path = "contracts_contact_labels.rs"]
mod contact_labels;
pub use contact::*;
pub use contact_labels::*;
#[path = "contracts_contact_requests.rs"]
mod contact_requests;
pub use contact_requests::*;

/// Who a message mentions, read from the mention list saved with the message.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeMentions {
    /// `known` when the mention list was read, `unknown` when it is missing or cannot be parsed.
    /// When unknown, `userIds` is empty and the flags are null.
    pub state: String,
    /// IDs of the members mentioned by name, not counting the mention-everyone marker (see `all`).
    pub user_ids: Vec<String>,
    /// True when this account is among the mentioned members, false when it is not, and null when
    /// the mentions are unknown.
    #[serde(rename = "self")]
    pub self_mention: Option<bool>,
    /// True when the message mentions everyone, false when it does not, and null when the mentions
    /// are unknown.
    pub all: Option<bool>,
    /// Where the mentions were read from, currently `msgsource.atuserlist`. Null when there is no
    /// source, for example when `state` is `unknown`.
    pub source: Option<String>,
}
/// A saved message as read from the account's profile. It carries only readable fields and never
/// raw message XML.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeMessage {
    /// Message ID. Pass it back unchanged to routes that take a message ID.
    pub id: String,
    /// ID of the account the message belongs to.
    pub account_id: String,
    /// ID of the chat the message is in.
    pub thread_id: String,
    /// WeChat's own ID for the message, as a string because it can exceed the largest whole number
    /// JavaScript holds exactly. Null when the saved message has none.
    pub server_id: Option<String>,
    /// ID of the sender. Null for system notices and when the sender cannot be determined.
    pub sender_id: Option<String>,
    /// WeChat's numeric message type, such as 1 text, 3 image, 34 voice, 43 video, 47 sticker, 48
    /// location, 49 app message (links, files, quotes) and 10000 system notice.
    #[serde(rename = "type")]
    pub message_type: i32,
    /// For app messages (type 49), the app subtype, such as 5 link, 6 file, 8 shared sticker, 19
    /// forwarded chat and 57 quote reply. Null for other messages.
    #[serde(default)]
    #[ts(optional)]
    pub app_message_type: Option<i32>,
    /// The message this one replies to: for a quote reply, and for a photo, voice note, video or
    /// sticker sent as a reply when the original is found in the same chat. Null otherwise.
    #[serde(default)]
    #[ts(optional)]
    pub quote: Option<NativeQuoteReference>,
    /// Link card details when the message is a shared link, article, music or video card, or a
    /// Channels post. Null otherwise.
    #[serde(default)]
    #[ts(optional)]
    pub link: Option<wechat_core::LinkCard>,
    /// Pin details when the message is a static location. Omitted for other messages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub location: Option<wechat_core::LocationCard>,
    /// Structured read-only summary for supported rich message types: contact cards (`42`,
    /// `49/50`), passive notices (`49/17`, `49/74`, `49/87`) and group notes (`49/53`). Omitted
    /// for other messages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub summary: Option<wechat_core::MessageSummary>,
    /// Read-only Mini Program card (`49/33` and `49/36`) page link metadata. Populated only on
    /// single-message reads (`GET /v1/accounts/{account}/messages/{id}`), omitted on lists,
    /// search, exports, events, quoted/combined cards, and other messages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub mini_program: Option<wechat_core::MiniProgramCard>,
    /// Target chat and message for a due message reminder delivered on the reminders or service
    /// notifications chat. Omitted for other messages and when recalled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reminder: Option<wechat_core::DueMessageReminder>,
    /// The forwarded messages, when this is a Combine and Forward chat history (`49/19`, or a
    /// `49/40` stub that carries one). Omitted for other messages and when the history cannot be
    /// read; `body` then shows its title or an unavailable marker.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub chat_history: Option<wechat_core::ChatHistory>,
    /// The text of a voice note, once it was turned into text in WeChat or with
    /// `POST /v1/accounts/{account}/messages/{id}/transcript`. Omitted for other messages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub transcript: Option<wechat_core::MessageTranscript>,
    /// The message in another language, once it was translated in WeChat or with
    /// `POST /v1/accounts/{account}/messages/{id}/translation`. Omitted when there is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub translation: Option<wechat_core::MessageTranslation>,
    /// Recall details. Present only when the message was recalled, in which case `body` is
    /// `[Message recalled]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub recall: Option<NativeRecallInfo>,
    /// The group of photos and videos this photo or video was sent in, which WeChat shows together
    /// as one collage. Kept when the message is recalled. Omitted for other messages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub media_group: Option<NativeMediaGroup>,
    /// `outgoing` when this account sent the message and `incoming` when someone else did. Null for
    /// system notices and when it cannot be determined.
    pub direction: Option<String>,
    /// Readable text of the message, such as the text itself or a summary of a link, location or
    /// forwarded chat. Null when there is nothing readable, for example for a photo.
    pub body: Option<String>,
    /// When the message was created, as an RFC 3339 time. Null when the saved time is missing.
    pub created_at: Option<String>,
    /// Which members the message mentions.
    pub mentions: NativeMentions,
    /// Fingerprint of the saved profile data this message was read from. It changes whenever the
    /// profile files change, not only when this message changes.
    pub version: String,
    /// Always an empty list today. Use the message's media routes to list its attachments.
    #[ts(type = "unknown[]")]
    pub media: Vec<Value>,
}
/// A group of photos and videos sent together. Each one is its own message; messages of one group
/// share its `id` and follow each other in the chat.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeMediaGroup {
    /// The ID every message of the group shares, as WeChat sent it.
    pub id: String,
    /// How many photos and videos the sender put in the group, or 0 when the message does not say.
    /// Some of them may not have arrived, or may have been recalled.
    pub count: u32,
    /// WeChat's type for the group: 1 for photos and videos sent together, or 0 when the message
    /// does not say.
    #[serde(rename = "type")]
    pub kind: u32,
}
/// Details of a recalled message.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeRecallInfo {
    /// When the daemon first saw the recall, as an RFC 3339 time.
    pub observed_at: String,
    /// When WeChat says the message was recalled, as an RFC 3339 time. Omitted when that time is
    /// not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub recalled_at: Option<String>,
    /// The notice text WeChat saved in place of the message. Omitted or null when there is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub replacement_text: Option<String>,
}
/// The message a reply refers to. Any content comes only from the excerpt carried inside the reply,
/// never from a saved copy of the original. A photo, voice note, video or sticker sent as a reply
/// carries only the original's ID: its `type`, `senderId` and `direction` then come from the single
/// original saved in the same chat with that ID, `state` is `missing`, and no content is given.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeQuoteReference {
    /// WeChat's ID of the quoted message, as a string.
    pub server_id: String,
    /// WeChat's numeric type of the quoted message, with the same values as `type` on a message.
    #[serde(rename = "type")]
    pub message_type: i32,
    /// How much of the quote could be shown: `embedded` when the reply carries readable content,
    /// `missing` when it carries none, `unsupported` for a kind of message that cannot be shown as
    /// a quote, and `recalled` when the original was recalled and its content is hidden.
    #[serde(default)]
    #[ts(optional)]
    pub state: Option<String>,
    /// ID of the quoted message's sender: from the reply when it says who it was, or from the saved
    /// original for a photo, voice note, video or sticker reply.
    #[serde(default)]
    #[ts(optional)]
    pub sender_id: Option<String>,
    /// Sender's display name carried inside the reply, when supplied by WeChat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub sender_name: Option<String>,
    /// `outgoing` when the quoted message was sent by this account and `incoming` when someone else
    /// sent it. Null when that cannot be told.
    #[serde(default)]
    #[ts(optional)]
    pub direction: Option<String>,
    /// App subtype of the quoted message when it is an app message (type 49), such as 5 for a link.
    /// Null for other messages.
    #[serde(default)]
    #[ts(optional)]
    pub app_message_type: Option<i32>,
    /// Readable text of the quoted message, taken from the reply. Null when there is none.
    #[serde(default)]
    #[ts(optional)]
    pub embedded_text: Option<String>,
    /// True when the reply carries the quoted image, so it can be downloaded through the reply's
    /// media routes.
    #[serde(default)]
    #[ts(optional)]
    pub embedded_image: Option<bool>,
    /// Link card of the quoted message when it was a shared link, with the same fields as `link` on
    /// a message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub embedded_link: Option<wechat_core::LinkCard>,
    /// True when the quoted message is a sticker. Omitted otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub embedded_sticker: Option<bool>,
    /// Structured read-only summary of the quoted message when carried inside the reply. Omitted
    /// otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub embedded_summary: Option<wechat_core::MessageSummary>,
    /// Verified partial-text excerpt selected from the quoted message, when the reply carries
    /// valid `<partialtext>` metadata. Omitted otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub partial: Option<NativePartialQuote>,
}

/// Verified partial-text excerpt selected from a quoted message.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativePartialQuote {
    /// Exact verified substring selected from the quoted message.
    pub text: String,
    /// True when the quoted message has text before this excerpt.
    pub truncated_before: bool,
    /// True when the quoted message has text after this excerpt.
    pub truncated_after: bool,
}
/// A chat in the chat list: a direct chat, a group or a built-in chat such as File Transfer.
/// Summaries come from saved history and are not refreshed from WeChat.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeThread {
    /// Chat ID. For a direct chat it is the contact's username, and for a group it ends with
    /// `@chatroom`.
    pub id: String,
    /// ID of the account the chat belongs to.
    pub account_id: String,
    /// ID of the person or group on the other side of the chat. It is the same as `id`.
    pub peer_id: String,
    /// `direct` for a one-to-one chat, `group` for a group, and `system` for a built-in chat such
    /// as File Transfer.
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub classification: Option<wechat_core::PeerClassification>,
    /// Name shown for the chat: your remark if set, else the contact's nickname or the group's
    /// name, else the ID.
    pub display_name: Option<String>,
    /// Number of unread messages as saved in the profile. Null when the saved data does not say.
    #[ts(type = "number | null")]
    pub unread_count: Option<i64>,
    /// True when the chat was marked unread by hand, here or on another device, and has not been
    /// read since. It doesn't change `unreadCount`. Null when the saved data does not say.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub marked_unread: Option<bool>,
    /// Number to show on the chat's unread badge, as the WeChat desktop client counts it:
    /// `unreadCount`, plus one when the chat is marked unread (or 1 when it was empty and has at
    /// most one unread message). Null when `unreadCount` is null.
    #[serde(default)]
    #[ts(optional, type = "number | null")]
    pub badge_count: Option<i64>,
    /// Saved notification preference: true when the chat is muted and false when it is not. Null
    /// means the profile cannot establish it.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub muted: Option<bool>,
    /// Saved pin preference: true when the chat is pinned and false when it is not. Null means the
    /// profile cannot establish it.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub pinned: Option<bool>,
    /// Saved fold setting: true when the chat is folded into "Minimized Groups" and false when it
    /// is not. Null means the profile cannot establish it.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub folded: Option<bool>,
    /// Version of the chat's read state. Send it as `expectedVersion` when marking the chat read;
    /// the request is refused if the chat changed since.
    pub read_state_version: String,
    /// Preview of the latest message. Omitted when local message data is unavailable, and null when
    /// the chat has no messages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub last_message: Option<NativeThreadMessage>,
    /// Up to four cached group members, for drawing the group's picture. Empty for direct chats or
    /// when the member list is unavailable.
    #[serde(default)]
    #[ts(optional)]
    pub avatar_members: Option<Vec<NativeThreadAvatarMember>>,
    /// How complete the saved history is. It currently always reports partial coverage and no local
    /// message count.
    #[ts(type = "unknown")]
    pub history: Value,
}
/// Preview of the latest message in a chat.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeThreadMessage {
    /// ID of the message, the same as `id` on the full message.
    pub id: String,
    /// ID of the sender. Null for system notices and when the sender is unknown.
    pub sender_id: Option<String>,
    /// Name of the sender, taken from the group's cached members or your contacts. Null when the
    /// message has no sender or the name is unknown.
    pub sender_name: Option<String>,
    /// `outgoing` when this account sent the message and `incoming` when someone else did. Null
    /// when it cannot be determined.
    pub direction: Option<String>,
    /// WeChat's numeric message type, with the same values as `type` on a message.
    #[serde(rename = "type")]
    pub message_type: i32,
    /// Plain-text preview of up to 160 characters. Media messages use labels such as Photo and
    /// Sticker, and a recalled message shows its recall notice.
    pub text: String,
    /// Structured read-only summary of the latest message when available. Omitted otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub summary: Option<wechat_core::MessageSummary>,
    /// When the message was created, as an RFC 3339 time. Null when unknown.
    pub created_at: Option<String>,
}
/// A group member shown in the group's picture.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeThreadAvatarMember {
    /// Member ID.
    pub id: String,
    /// Name to show for the member.
    pub display_name: String,
}

/// Messages whose attachments to list without downloading anything.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeMediaBatchRequest {
    /// IDs of the messages to look up, from 1 to 40 per request.
    pub message_ids: Vec<String>,
}
/// The attachments found for one message.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeMediaBatchItem {
    /// ID of the message that was looked up.
    pub message_id: String,
    /// Attachments of the message. Empty when `error` is set.
    pub assets: Vec<wechat_core::MediaAsset>,
    /// Error code when this message's attachments could not be listed, otherwise null.
    pub error: Option<String>,
}
/// The copies of one attachment, such as a forwarded chat-history item's image.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeMediaAssets {
    /// Each copy, with whether its bytes are available. Empty when there is no attachment.
    pub items: Vec<wechat_core::media_types::MediaAsset>,
}
/// Attachments of several messages.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeMediaBatch {
    /// One entry for each requested message.
    pub items: Vec<NativeMediaBatchItem>,
}
/// A group chat saved in the account's profile.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeGroup {
    /// Group ID, ending with `@chatroom`. It is the same as `roomId`.
    pub id: String,
    /// Group ID, the same as `id`.
    pub room_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub classification: Option<wechat_core::PeerClassification>,
    /// Name to show for the group: your remark if set, else the group's name, else the ID.
    pub display_name: Option<String>,
    /// ID of the member who owns the group. Null when the saved data does not say.
    pub owner_id: Option<String>,
    /// IDs of the group's administrators. The owner is not listed unless WeChat lists them too, and
    /// the field is null when the saved data cannot say.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub administrator_ids: Option<Vec<String>>,
    /// Whether new members need approval from the owner or an administrator. Only reading a single
    /// group returns it. Null in a list of groups or when the saved data does not say, and older
    /// servers omit the field.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub join_approval: Option<bool>,
    /// Whether this account may mention everyone: true for the owner and administrators and false
    /// for other members. Null means permission is not established, and older servers omit the
    /// field.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub can_mention_all: Option<bool>,
    /// Text of the group's current announcement. Null when there is none.
    pub announcement: Option<String>,
    /// The group's own shared name. Null when none is saved.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub name: Option<String>,
    /// Your private name for the group. Null when none is saved.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub remark: Option<String>,
    /// True when notifications for the group are muted and false when they are on. Null when the
    /// saved data does not say.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub muted: Option<bool>,
    /// True when the group is minimized (folded) in the chat list and false when it is not. Null
    /// when the saved data does not say.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub minimized: Option<bool>,
    /// True when the group is saved to Contacts, so WeChat lists it under Contacts → Groups, and
    /// false when it is not. Null when the saved data does not say.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub saved_to_contacts: Option<bool>,
    /// True when this account is still a member of the group and false when it is not. Null when
    /// the saved data does not say.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub is_in_group: Option<bool>,
    /// This account's own display name in the group. Null or omitted when it is not known.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub my_display_name: Option<String>,
}
/// A member of a group, as saved in the account's profile.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeGroupMember {
    /// Member ID. It is the same as `username`.
    pub id: String,
    /// The member's WeChat username.
    pub username: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub classification: Option<wechat_core::PeerClassification>,
    /// Name to show for the member: your remark, else their name in this group, else their
    /// nickname, else their username.
    pub display_name: Option<String>,
    /// The member's own display name in this group. Null when none is saved.
    pub room_display_name: Option<String>,
    /// The name the member chose for themselves. Null when none is saved.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub nickname: Option<String>,
    /// The custom WeChat ID the member chose, which they can change. Null when none is saved.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub alias: Option<String>,
    /// Name used for this member in mention text. It comes from their name in the group or their
    /// nickname, never from your private remark, and falls back to the username.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub mention_name: Option<String>,
}
/// Result of looking up one person in a group's saved member list.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeGroupMemberLookup {
    /// ID of the group that was searched.
    pub group_id: String,
    /// Username that was looked up.
    pub username: String,
    /// `present` when the person is in the saved member list and `unconfirmed` when they are not. A
    /// missing row does not prove they left, because the saved list can be incomplete.
    pub state: String,
    /// The member's details when `state` is `present`, otherwise null.
    pub member: Option<NativeGroupMember>,
    /// How the answer was obtained. It is currently always `cached`, meaning saved data only.
    pub coverage: String,
}
/// Request to create a group chat.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeGroupCreateRequest {
    /// IDs of the contacts to add, from 2 to 40, without repeats and without this account's own ID.
    pub members: Vec<String>,
    /// Name for the new group, up to 512 bytes. Optional.
    #[serde(default)]
    #[ts(optional)]
    pub name: Option<String>,
}
/// Change one setting of a group: its shared name, your private remark for
/// it, or whether it is saved to Contacts. Send exactly one field.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeGroupUpdate {
    /// New shared group name that every member sees. It must not be blank and can be up to 512 bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub name: Option<String>,
    /// Your private name for the group, which only this account sees, up to
    /// 256 bytes with no outer whitespace. An empty string clears it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub remark: Option<String>,
    /// True to show the group under Contacts → Groups in WeChat, false to
    /// hide it there. Membership is unchanged either way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub saved_to_contacts: Option<bool>,
}
/// Members to add to or remove from a group.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeGroupMembersRequest {
    /// IDs of the contacts, from 1 to 40, without repeats and without this account's own ID.
    pub members: Vec<String>,
}
/// Request to publish a text-only group announcement.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeGroupAnnouncementRequest {
    /// Announcement text, at most 2000 characters. Outer spaces and line breaks are removed; line
    /// breaks inside are kept.
    pub text: String,
}
/// Request to change this account's display name in a group.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeGroupMyNameRequest {
    /// The new display name, up to 512 bytes.
    pub display_name: String,
}
/// Request to mute or unmute notifications for a chat.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeThreadNotificationsRequest {
    /// True to mute the chat and false to turn its notifications back on.
    pub muted: bool,
}
/// Request to pin or unpin a chat.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeThreadPinRequest {
    /// True to pin the chat and false to unpin it.
    pub pinned: bool,
}
/// Request to fold a chat into "Minimized Groups" or take it out.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeThreadFoldRequest {
    /// True to fold the chat, which must be muted, and false to unfold it.
    pub folded: bool,
}
/// Stands in for a resource that was in the list when it was first read but is no longer in the
/// saved profile. It keeps the resource's place in the list.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeTombstone {
    /// ID of the removed resource.
    pub id: String,
    /// Always true, marking the resource as removed.
    #[serde(deserialize_with = "true_only")]
    #[ts(type = "true")]
    pub deleted: bool,
    /// Fingerprint of the saved profile data in which the resource is missing, the same value as
    /// `sourceGeneration` on the page.
    pub version: String,
}
fn true_only<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<bool, D::Error> {
    let value = bool::deserialize(deserializer)?;
    if !value {
        return Err(serde::de::Error::custom("tombstone must be deleted"));
    }
    Ok(value)
}
/// One entry on a page: the resource itself, or a tombstone when the resource has been removed
/// since the list was first read.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(untagged)]
#[schemars(rename = "NativePageItemOf{T}")]
pub enum NativePageItem<T> {
    Resource(T),
    Tombstone(NativeTombstone),
}
/// One page of a list. `items` holds the resources, `nextCursor` continues the list, and the other
/// fields describe the saved data the list was read from.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(rename = "NativePageOf{T}")]
pub struct NativePage<T> {
    /// The entries on this page, in list order.
    pub items: Vec<NativePageItem<T>>,
    /// Pass it as `cursor` with the same query to get the next page. Null on the last page.
    pub next_cursor: Option<String>,
    /// Which saved databases the read covered, as `partial` (true when some could not be read) and
    /// `databases` (each one with its state). It describes local data, not completeness on WeChat's
    /// servers.
    #[ts(type = "unknown")]
    pub coverage: Value,
    /// Fingerprint of the saved profile data the page was read from. It changes when the profile
    /// files change.
    pub source_generation: String,
    /// Event cursor that was current when the list was first read. Resume the event stream from it
    /// to catch changes made after the read.
    #[serde(default)]
    #[ts(optional)]
    pub as_of_event_cursor: Option<String>,
    /// For streaming message search, `true` when all older matching history has been scanned and
    /// `false` when older history remains (pass `nextCursor` with the same query to scan older
    /// messages, even if this page returned fewer than `limit` items after reaching the scan
    /// budget). Omitted on non-streaming list routes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub scan_complete: Option<bool>,
}
/// A background operation such as signing in or out, refreshing contacts or changing a group. Poll
/// it by ID until it finishes.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeOperation {
    /// Operation ID.
    pub id: String,
    /// ID of the account the operation belongs to.
    pub account_id: String,
    /// What the operation does, such as `login`, `logout`, `sync`, `metadata`, `group_mutation`,
    /// `message_recall` or `media-writeback`.
    pub kind: String,
    /// Where the operation stands, such as `queued`, `running`, `succeeded`, `failed` or
    /// `cancelled`. Some kinds report more states, for example `needs_review`, or `awaiting_scan`
    /// and `awaiting_approval` during a login.
    pub state: String,
    /// Details of the outcome. Its fields depend on `kind`, and it is empty until the operation has
    /// something to report.
    #[ts(type = "unknown")]
    pub result: Value,
    /// When the operation was created, as an RFC 3339 time.
    pub created_at: String,
    /// When the operation last changed, as an RFC 3339 time.
    pub updated_at: String,
}
/// A text or share-card send and how far it got. Media sends are reported as media jobs instead.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeSendIntent {
    /// Send ID, used to look the send up or cancel it.
    pub id: String,
    /// ID of the account that is sending.
    pub account_id: String,
    /// ID of the chat the message is sent to.
    pub destination: String,
    /// `queued`, `submitting`, `accepted` (WeChat took it), `failed` (WeChat refused it),
    /// `needs_review` (the outcome is unknown, so check the chat before sending again) or
    /// `cancelled`.
    pub state: String,
    /// ID the daemon gave the message when it submitted it to WeChat.
    pub client_id: Option<String>,
    /// WeChat's ID of the message once it was accepted, as a string. Null until then.
    pub server_id: Option<String>,
    /// Why the send failed or needs review. Null otherwise.
    pub error_code: Option<String>,
    /// WeChat's own result code when it refused the send (`service_rejected`), such as -24.
    /// Omitted otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub service_code: Option<i32>,
    /// ID of the saved message that represents this send, once it appears in the profile. Omitted
    /// until then.
    #[serde(default)]
    #[ts(optional)]
    pub local_message_id: Option<String>,
    /// When the send was created, as an RFC 3339 time.
    pub created_at: String,
}
/// An entry in the account's event log, which keeps only about the most recent 10,000 events.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeEvent {
    /// Position of the event in the log, a decimal number written as a string that only increases.
    /// Pass the last one you handled as `after` to resume.
    pub cursor: String,
    /// Kind of event, such as `message.committed`, `message.updated`, `thread.updated`,
    /// `group.updated`, `operation.updated` or `send.updated`. `interfaces/http/events.txt` lists
    /// every kind; a kind not listed there may appear in a newer daemon.
    pub kind: String,
    /// Details of the event. The fields depend on `kind`: `interfaces/http/events.txt` lists them
    /// for each consumer kind, and `NativeEventOf` types them in TypeScript.
    #[ts(type = "Record<string, unknown>")]
    pub data: Value,
    /// When the event was recorded, as an RFC 3339 time.
    pub created_at: String,
}
/// Which daemon is running and what it supports.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeIdentity {
    /// Product name, `agent-wechat`.
    pub product: String,
    /// Backend in use, normally `native`.
    pub backend: String,
    /// Version of the daemon.
    pub version: String,
    /// Version of this HTTP API, currently 1.
    pub api_version: u32,
    /// Platform the daemon was built for, as a Rust target triple such as
    /// `x86_64-unknown-linux-gnu`.
    #[serde(default)]
    #[ts(optional)]
    pub target: Option<String>,
    /// Names of the features this daemon supports, such as `text-send` and `events`.
    pub capabilities: Vec<String>,
}
/// Identity and state of the running daemon.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeStatus {
    /// ID of this daemon's data directory. It is created once and kept across restarts.
    pub server_id: String,
    /// Path of the data directory on the daemon's host.
    pub data_dir: String,
    /// Process ID of the daemon.
    pub pid: u32,
    /// Random ID created each time the daemon starts. A shutdown request must repeat it.
    pub ownership_generation: String,
    /// Identity and build of the daemon.
    pub version: NativeIdentity,
    /// Daemon state. It is `ready` while the daemon is serving requests.
    pub state: String,
    /// Capabilities and identity of the bearer token authenticating this request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub auth: Option<crate::tokens::NativeAuthContext>,
}
/// Request to send a text message, optionally as a quote reply or with mentions.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeTextSendRequest {
    /// ID of the chat to send to.
    pub thread_id: String,
    /// The message text. A quote reply can hold up to 16 KiB and other text up to 64 KiB, including
    /// mention names.
    pub text: String,
    /// The saved message this text replies to. The token also needs the `read` scope.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub quote: Option<wechat_core::QuoteSendReference>,
    /// Group members to mention. Only allowed when sending to a group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub mentions: Option<wechat_core::TextMentions>,
}
/// Request to recall a message this account sent.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeRecallRequest {
    /// The message's `serverId`, copied as a string. The recall is refused if it does not match the
    /// message in the URL.
    pub server_id: String,
}
/// Pending-transfer filters. Both directions are included when omitted.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeTransferQuery {
    /// Only transfers this account sent, or only those sent to it.
    pub direction: Option<wechat_core::TransferDirection>,
}
/// One transfer still waiting for its receiver.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeTransfer {
    /// Whether this account sent the transfer or received it.
    pub direction: wechat_core::TransferDirection,
    /// When the transfer stops being claimable and goes back to the payer. Null when unknown.
    pub expires_at: Option<String>,
    /// The transfer's request message, with its amount and memo in the summary. Accept or refuse a
    /// received transfer through this message's ID.
    pub message: NativeMessage,
}
/// Transfers still waiting for their receiver, newest first, at most 200.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeTransferPage {
    /// The pending transfers.
    pub items: Vec<NativeTransfer>,
}
/// Request to mark a chat as read.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeReadRequest {
    /// The chat's `readStateVersion` from when you read it. The request is refused if the chat has
    /// changed since.
    pub expected_version: String,
}

/// Request to delete the account's saved login credentials.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeForgetRequest {
    /// Must be true. It confirms that the credentials should be deleted.
    pub confirm: bool,
}
/// Request to repair saved media records from bytes the daemon already holds. It never downloads or
/// sends anything.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeMediaWritebackRequest {
    /// How many saved media records to repair in this request, from 1 to 100.
    #[ts(type = "number")]
    pub limit: usize,
}

/// Validate the public response before serializing it, so generated clients and
/// Value-producing profile adapters cannot silently develop incompatible shapes.
pub fn checked<T: serde::de::DeserializeOwned>(value: Value) -> anyhow::Result<Value> {
    let _: T = serde_json::from_value(value.clone())?;
    Ok(value)
}

/// Options for retrying a media job.
#[derive(Default, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeMediaJobRetryRequest {
    /// True to reuse the upload a send job already finished instead of uploading again. The
    /// retry-completed-upload route requires true here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reuse_completed_upload: Option<bool>,
}

/// Request to remove a signed-out account.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeAccountRemovalRequest {
    /// Must repeat the account ID from the URL, to confirm the removal.
    pub confirm_account_id: String,
}
/// Result of removing an account.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeAccountRemoval {
    /// ID of the account that was removed.
    pub account_id: String,
    /// True when the account was removed.
    pub removed: bool,
    /// True when the account's local files were kept. They are always kept.
    pub files_retained: bool,
}

/// Result of deleting an upload.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeUploadRelease {
    /// True when this request deleted the upload; false when it was already gone.
    pub released: bool,
}

#[expect(clippy::too_many_lines)]
pub fn typescript() -> String {
    let declarations = [
        wechat_core::StickerPreparationRequest::decl(),
        wechat_core::StickerPreparationTrim::decl(),
        wechat_core::PreparedSticker::decl(),
        wechat_core::CustomSticker::decl(),
        wechat_core::CustomStickerList::decl(),
        wechat_core::StickerCollection::decl(),
        wechat_core::StickerCollections::decl(),
        wechat_core::StickerPack::decl(),
        wechat_core::StickerPackList::decl(),
        wechat_core::StickerPackSticker::decl(),
        wechat_core::StickerPackStickers::decl(),
        wechat_core::CustomStickerSource::decl(),
        wechat_core::AddCustomStickerRequest::decl(),
        wechat_core::CustomStickerPosition::decl(),
        wechat_core::MoveCustomStickerRequest::decl(),
        wechat_core::StickerDownloadRequest::decl(),
        wechat_core::StickerSendKind::decl(),
        wechat_core::StickerSendSource::decl(),
        wechat_core::StickerSendRequest::decl(),
        wechat_core::GroupNoteSendRequest::decl(),
        wechat_core::GroupAdministrators::decl(),
        wechat_core::GroupJoinApproval::decl(),
        wechat_core::GroupPin::decl(),
        wechat_core::GroupPinList::decl(),
        wechat_core::GroupPinRequest::decl(),
        wechat_core::StickerSyncRequest::decl(),
        wechat_core::StickerSyncScope::decl(),
        wechat_core::FavoriteType::decl(),
        wechat_core::FavoriteDataType::decl(),
        wechat_core::FavoriteStatus::decl(),
        wechat_core::FavoriteTagRef::decl(),
        wechat_core::FavoriteSource::decl(),
        wechat_core::FavoriteSummary::decl(),
        wechat_core::FavoriteUsage::decl(),
        wechat_core::FavoriteList::decl(),
        wechat_core::FavoriteLink::decl(),
        wechat_core::FavoriteLocation::decl(),
        wechat_core::FavoriteDataItem::decl(),
        wechat_core::FavoriteChatMessage::decl(),
        wechat_core::FavoriteChannelsKind::decl(),
        wechat_core::FavoriteChannels::decl(),
        wechat_core::Favorite::decl(),
        wechat_core::FavoriteTag::decl(),
        wechat_core::FavoriteTags::decl(),
        wechat_core::FavoriteTagName::decl(),
        wechat_core::FavoriteChangeOutcome::decl(),
        wechat_core::FavoriteChange::decl(),
        wechat_core::FavoriteNoteBlock::decl(),
        wechat_core::FavoriteNoteInput::decl(),
        wechat_core::OwnProfileGender::decl(),
        wechat_core::OwnProfileRegion::decl(),
        wechat_core::OwnProfileCover::decl(),
        wechat_core::OwnProfileView::decl(),
        wechat_core::OwnProfilePatchInput::decl(),
        wechat_core::OwnQrCodeStyle::decl(),
        wechat_core::TextStatusVisibility::decl(),
        wechat_core::SetOwnTextStatusInput::decl(),
        wechat_core::OwnTextStatus::decl(),
        wechat_core::OwnTextStatusView::decl(),
        wechat_core::OwnTextStatusClearResult::decl(),
        wechat_core::TextStatusIcon::decl(),
        wechat_core::TextStatusIconGroup::decl(),
        wechat_core::TextStatusIconCatalog::decl(),
        wechat_core::FavoriteNoteChangeOutcome::decl(),
        wechat_core::FavoriteNoteChange::decl(),
        wechat_core::FavoriteTagAction::decl(),
        wechat_core::FavoriteTagEdit::decl(),
        wechat_core::FavoriteTagsChange::decl(),
        wechat_core::FavoriteAdd::decl(),
        wechat_core::call_types::CallClientHello::decl(),
        wechat_core::call_types::CallParticipant::decl(),
        wechat_core::call_types::CallMembership::decl(),
        wechat_core::call_types::CallParticipantStatus::decl(),
        wechat_core::call_types::CallParticipantStatusKind::decl(),
        wechat_core::call_types::CallConferenceInvitation::decl(),
        wechat_core::call_types::CallInvitationResult::decl(),
        wechat_core::call_types::CallInvitationStatus::decl(),
        wechat_core::call_types::CallProtocolErrorCode::decl(),
        wechat_core::call_types::CallCapabilities::decl(),
        wechat_core::call_types::CallAudioFormat::decl(),
        wechat_core::call_types::CallVideoCodec::decl(),
        wechat_core::call_types::CallVideoMode::decl(),
        wechat_core::call_types::CallVideoCapabilities::decl(),
        wechat_core::call_types::CallVideoFormat::decl(),
        wechat_core::call_types::CallTicketSocket::decl(),
        wechat_core::call_types::CallTicketRequest::decl(),
        wechat_core::call_types::CallTicketResponse::decl(),
        wechat_core::call_types::CallTarget::decl(),
        wechat_core::call_types::CallKind::decl(),
        wechat_core::call_types::CallType::decl(),
        wechat_core::call_types::CallDirection::decl(),
        wechat_core::call_types::CallState::decl(),
        wechat_core::call_types::CallOffer::decl(),
        wechat_core::call_types::CallPendingPhase::decl(),
        wechat_core::call_types::CallPendingOffer::decl(),
        wechat_core::call_types::CallReadyScope::decl(),
        wechat_core::call_types::CallView::decl(),
        wechat_core::call_types::CallControl::decl(),
        wechat_core::call_types::CallParticipantControl::decl(),
        wechat_core::call_types::CallsAvailability::decl(),
        wechat_core::call_types::CallSnapshot::decl(),
        wechat_core::call_types::CallCommand::decl(),
        wechat_core::call_types::CallCommandStatus::decl(),
        wechat_core::call_types::CallErrorCode::decl(),
        wechat_core::call_types::CallTrackDirection::decl(),
        wechat_core::call_types::CallTrack::decl(),
        wechat_core::call_types::CallEvent::decl(),
        wechat_core::call_types::CallMediaSyncMode::decl(),
        wechat_core::call_types::CallMediaCommand::decl(),
        NativeMentions::decl(),
        NativePartialQuote::decl(),
        NativeQuoteReference::decl(),
        wechat_core::LinkCard::decl(),
        wechat_core::LinkMusic::decl(),
        wechat_core::LocationCoordinateSystem::decl(),
        wechat_core::LocationCard::decl(),
        wechat_core::ChatHistoryItemKind::decl(),
        wechat_core::ChatHistoryUnavailable::decl(),
        wechat_core::ChatHistoryItem::decl(),
        wechat_core::ChatHistory::decl(),
        wechat_core::ContactCardKind::decl(),
        wechat_core::CallMedia::decl(),
        wechat_core::CallOutcome::decl(),
        wechat_core::ChannelsLiveStatus::decl(),
        wechat_core::TransferStatus::decl(),
        wechat_core::RedPacketScene::decl(),
        wechat_core::RedPacketStatus::decl(),
        wechat_core::SplitBillInvolvement::decl(),
        wechat_core::GroupNoteEntry::decl(),
        wechat_core::OfficialAccountArticleItem::decl(),
        wechat_core::TemplateNotificationField::decl(),
        wechat_core::MessageSummary::decl(),
        wechat_core::MiniProgramCard::decl(),
        wechat_core::DueMessageReminder::decl(),
        NativeRecallInfo::decl(),
        NativeMediaGroup::decl(),
        NativeMessage::decl(),
        wechat_core::PeerCategory::decl(),
        wechat_core::PeerNamespace::decl(),
        wechat_core::PeerBusinessKind::decl(),
        wechat_core::PeerWording::decl(),
        wechat_core::PeerApplication::decl(),
        wechat_core::PeerOpenImAction::decl(),
        wechat_core::PeerOpenImCustomInfo::decl(),
        wechat_core::PeerOpenIm::decl(),
        wechat_core::ContactGender::decl(),
        wechat_core::PeerClassification::decl(),
        NativeThread::decl(),
        NativeThreadMessage::decl(),
        NativeThreadAvatarMember::decl(),
        wechat_core::ContactRegion::decl(),
        wechat_core::ContactSourceKind::decl(),
        wechat_core::ContactSource::decl(),
        NativeContact::decl(),
        NativeContactLabelRef::decl(),
        NativeContactLabel::decl(),
        NativeContactLabelList::decl(),
        NativeContactLabelName::decl(),
        NativeGroup::decl(),
        NativeGroupMember::decl(),
        NativeGroupMemberLookup::decl(),
        NativeGroupCreateRequest::decl(),
        NativeContactSearchRequest::decl(),
        NativeContactSearch::decl(),
        NativeContactPrivacySettings::decl(),
        NativeContactUpdate::decl(),
        NativeContactRequestAccept::decl(),
        NativeContactRequestSend::decl(),
        NativeContactRequestVersion::decl(),
        NativeContactRequestMessage::decl(),
        NativeContactRequest::decl(),
        NativeContactRequestPage::decl(),
        NativeContactRequestQuery::decl(),
        NativeGroupUpdate::decl(),
        NativeGroupMembersRequest::decl(),
        NativeGroupMyNameRequest::decl(),
        NativeGroupAnnouncementRequest::decl(),
        NativeThreadNotificationsRequest::decl(),
        NativeThreadPinRequest::decl(),
        NativeThreadFoldRequest::decl(),
        NativeTombstone::decl(),
        NativePageItem::<String>::decl(),
        NativePage::<String>::decl(),
        NativeOperation::decl(),
        NativeSendIntent::decl(),
        NativeEvent::decl(),
        NativeIdentity::decl(),
        NativeStatus::decl(),
        wechat_store::AccountSettings::decl(),
        wechat_store::StorageUsage::decl(),
        wechat_store::TokenScope::decl(),
        crate::tokens::NativeTokenKind::decl(),
        crate::tokens::NativeAuthContext::decl(),
        crate::tokens::TokenRequest::decl(),
        crate::tokens::NativeAccessToken::decl(),
        crate::tokens::NativeAccessTokenList::decl(),
        crate::tokens::NativeIssuedAccessToken::decl(),
        crate::tokens::NativeRevokedAccessToken::decl(),
        crate::moments::MomentsQuery::decl(),
        crate::moments::MomentQuery::decl(),
        crate::moments::MomentMediaQuery::decl(),
        crate::moments::MomentMediaVariant::decl(),
        crate::media::ContentRepresentation::decl(),
        crate::media_tickets::NativeMediaTicketRequest::decl(),
        crate::media_tickets::NativeMediaTicket::decl(),
        wechat_store::StorageCount::decl(),
        wechat_store::BlockedControlCount::decl(),
        wechat_store::SkippedControlCount::decl(),
        NativeAccountRemovalRequest::decl(),
        NativeAccountRemoval::decl(),
        NativeUploadRelease::decl(),
        wechat_core::QuotePartialSelection::decl(),
        wechat_core::QuoteSendReference::decl(),
        wechat_core::TextMentionPosition::decl(),
        wechat_core::TextMentions::decl(),
        NativeTextSendRequest::decl(),
        wechat_core::ShareSendRequest::decl(),
        wechat_core::MusicSendRequest::decl(),
        wechat_core::ContactCardSendRequest::decl(),
        wechat_core::LocationSendRequest::decl(),
        wechat_core::PatSendRequest::decl(),
        wechat_core::MessageForwardMode::decl(),
        wechat_core::MessageForwardRequest::decl(),
        wechat_core::MessageForwardItemOutcome::decl(),
        wechat_core::MessageForwardResult::decl(),
        wechat_core::DownloadQuality::decl(),
        wechat_core::DownloadPackaging::decl(),
        wechat_core::DownloadBundleState::decl(),
        wechat_core::DownloadBundleReason::decl(),
        wechat_core::DownloadItemKind::decl(),
        wechat_core::DownloadVariant::decl(),
        wechat_core::DownloadItemState::decl(),
        wechat_core::DownloadItemReason::decl(),
        wechat_core::DownloadFallbackReason::decl(),
        wechat_core::MessageDownloadRequest::decl(),
        wechat_core::MessageDownloadItem::decl(),
        wechat_core::MessageDownloadSummary::decl(),
        wechat_core::DownloadOriginalUpgrade::decl(),
        wechat_core::MessageDownloadPreview::decl(),
        wechat_core::MessageDownload::decl(),
        NativeRecallRequest::decl(),
        wechat_core::RecallTarget::decl(),
        crate::recalls::NativeRecallBatchRequest::decl(),
        crate::recalls::NativeRecallBatch::decl(),
        wechat_core::TransferActionOutcome::decl(),
        wechat_core::TransferActionResult::decl(),
        wechat_core::TransferRefusal::decl(),
        wechat_core::RedPacketKind::decl(),
        wechat_core::RedPacketOpenOutcome::decl(),
        wechat_core::RedPacketRefusal::decl(),
        wechat_core::RedPacketQuery::decl(),
        wechat_core::RedPacketClaimRecord::decl(),
        wechat_core::RedPacketDetail::decl(),
        wechat_core::RedPacketView::decl(),
        wechat_core::RedPacketOpenResult::decl(),
        wechat_core::MessageReminder::decl(),
        wechat_core::MessageReminderList::decl(),
        wechat_core::MessageReminderRemoval::decl(),
        wechat_core::MessageReminderRequest::decl(),
        wechat_core::MessageTranslationRequest::decl(),
        wechat_core::MessageTranslation::decl(),
        wechat_core::MessageTranslationRemoval::decl(),
        wechat_core::TranscriptStatus::decl(),
        wechat_core::MessageTranscript::decl(),
        NativeTransferQuery::decl(),
        NativeTransfer::decl(),
        NativeTransferPage::decl(),
        wechat_core::TransferDirection::decl(),
        NativeReadRequest::decl(),
        wechat_core::ThreadUnreadSyncState::decl(),
        wechat_core::ThreadUnreadMark::decl(),
        wechat_core::TypingMode::decl(),
        wechat_core::TypingSendRequest::decl(),
        wechat_core::TypingDeliveryStatus::decl(),
        wechat_core::TypingUpdate::decl(),
        NativeForgetRequest::decl(),
        NativeMediaWritebackRequest::decl(),
        NativeMediaJobRetryRequest::decl(),
        wechat_core::OfficialProfileRequest::decl(),
        wechat_core::OfficialProfileSelection::decl(),
        wechat_core::LoginStrategy::decl(),
        wechat_core::QrRefreshMode::decl(),
        wechat_core::QrRefresh::decl(),
        wechat_core::LoginRequest::decl(),
        wechat_core::media_types::MediaKind::decl(),
        wechat_core::media_types::MediaVariant::decl(),
        wechat_core::media_types::VideoSendQuality::decl(),
        wechat_core::media_types::ImageSendQuality::decl(),
        wechat_core::media_types::MediaTransferRequest::decl(),
        wechat_core::media_types::FavoriteMediaTransferRequest::decl(),
        wechat_core::media_types::MediaSendRequest::decl(),
        wechat_core::media_types::MediaBatchSendKind::decl(),
        wechat_core::media_types::MediaBatchSendRequest::decl(),
        wechat_core::media_types::MediaBatchItem::decl(),
        wechat_core::media_types::MediaBatchResult::decl(),
        wechat_core::media_types::MediaBatchGroup::decl(),
        wechat_core::media_types::MediaBatchItemOutcome::decl(),
        wechat_core::media_types::MediaBatchItemState::decl(),
        wechat_core::media_types::MediaImagePreview::decl(),
        wechat_core::media_types::MediaAsset::decl(),
        NativeMediaBatchRequest::decl(),
        NativeMediaBatchItem::decl(),
        NativeMediaAssets::decl(),
        NativeMediaBatch::decl(),
        wechat_core::media_types::MediaJob::decl(),
        wechat_store::OwnedMediaSource::decl(),
    ];
    let mut output=format!("// Generated from wechat-api/src/contracts.rs. Do not edit.\nexport const NATIVE_MAX_SOURCE_BYTES = {} as const;\nexport const NATIVE_MAX_ORDINARY_SOURCE_BYTES = {} as const;\nexport const NATIVE_MAX_VIDEO_SOURCE_BYTES = {} as const;\n",wechat_core::MAX_SOURCE_BYTES,wechat_core::MAX_ORDINARY_SOURCE_BYTES,wechat_core::MAX_VIDEO_SOURCE_BYTES);
    let moments = crate::moments::declarations();
    let article = crate::article::declarations();
    let mini_programs = crate::mini_programs::declarations();
    let official_accounts = crate::official_accounts::declarations();
    let events = crate::event_catalogue::declarations();
    for declaration in declarations
        .into_iter()
        .chain(moments)
        .chain(article)
        .chain(mini_programs)
        .chain(official_accounts)
        .chain(events)
    {
        output.push_str("export ");
        output.push_str(&declaration);
        output.push('\n');
    }
    output.push_str(&crate::event_catalogue::typed_events());
    output
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;
    /// The generated TypeScript without doc comments and with whitespace
    /// collapsed, so shape checks do not depend on documentation.
    fn typescript_shapes() -> String {
        let mut text = typescript();
        while let Some(start) = text.find("/**") {
            let end = text[start..].find("*/").expect("closed doc comment") + start + 2;
            text.replace_range(start..end, "");
        }
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    }
    #[test]
    fn thread_mute_contract_preserves_unknown_and_boolean_preferences() {
        let mut thread = serde_json::json!({"id":"peer","accountId":"one","peerId":"peer","kind":"direct","displayName":null,"unreadCount":0,"readStateVersion":"v","history":{}});
        assert!(serde_json::from_value::<NativeThread>(thread.clone())
            .unwrap()
            .muted
            .is_none());
        for value in [Value::Null, Value::Bool(false), Value::Bool(true)] {
            thread["muted"] = value.clone();
            let parsed: NativeThread = serde_json::from_value(thread.clone()).unwrap();
            assert_eq!(serde_json::to_value(parsed).unwrap()["muted"], value);
        }
        thread["muted"] = serde_json::json!("false");
        assert!(serde_json::from_value::<NativeThread>(thread).is_err());
        assert!(typescript().contains("muted?: boolean | null"));
    }
    #[test]
    fn thread_pin_contract_preserves_unknown_and_requires_a_boolean_desired_state() {
        let mut thread = serde_json::json!({"id":"peer","accountId":"one","peerId":"peer","kind":"direct","displayName":null,"unreadCount":0,"readStateVersion":"v","history":{}});
        assert!(serde_json::from_value::<NativeThread>(thread.clone())
            .unwrap()
            .pinned
            .is_none());
        for value in [Value::Null, Value::Bool(false), Value::Bool(true)] {
            thread["pinned"] = value.clone();
            let parsed: NativeThread = serde_json::from_value(thread.clone()).unwrap();
            assert_eq!(serde_json::to_value(parsed).unwrap()["pinned"], value);
        }
        for value in [serde_json::json!("false"), serde_json::json!(1)] {
            thread["pinned"] = value;
            assert!(serde_json::from_value::<NativeThread>(thread.clone()).is_err());
        }
        for pinned in [false, true] {
            let input: NativeThreadPinRequest =
                serde_json::from_value(serde_json::json!({"pinned":pinned})).unwrap();
            assert_eq!(input.pinned, pinned);
        }
        for input in [
            serde_json::json!({}),
            serde_json::json!({"pinned":null}),
            serde_json::json!({"pinned":"false"}),
            serde_json::json!({"pinned":true,"toggle":true}),
        ] {
            assert!(serde_json::from_value::<NativeThreadPinRequest>(input).is_err());
        }
        let generated = typescript_shapes();
        assert!(generated.contains("pinned?: boolean | null"));
        assert!(generated.contains("NativeThreadPinRequest = { pinned: boolean, }"));
    }
    #[test]
    fn peer_classification_contract_is_additive_and_keeps_unknown_values() {
        let mut contact = serde_json::json!({"id":"peer","username":"peer","displayName":null,"nickname":null,"remark":null,"alias":null,"relation":"unknown"});
        assert!(serde_json::from_value::<NativeContact>(contact.clone())
            .unwrap()
            .classification
            .is_none());
        contact["classification"] = serde_json::json!({"category":"business","namespace":"wechat","businessType":0,"businessKind":"official_account","openIm":null});
        let parsed = serde_json::from_value::<NativeContact>(contact.clone()).unwrap();
        assert_eq!(parsed.classification.unwrap().business_type, Some(0));
        contact["classification"]["category"] = serde_json::json!("unknown");
        contact["classification"]["businessType"] = Value::Null;
        let parsed = serde_json::from_value::<NativeContact>(contact.clone()).unwrap();
        assert_eq!(
            parsed.classification.unwrap().category,
            wechat_core::PeerCategory::Unknown
        );
        contact["classification"]["businessType"] = serde_json::json!("0");
        assert!(serde_json::from_value::<NativeContact>(contact).is_err());
        assert!(typescript().contains("classification?: PeerClassification"));
    }
    #[test]
    fn contact_gender_and_wecom_details_are_typed() {
        let mut contact = serde_json::json!({"id":"p@openim","username":"p@openim","displayName":null,"nickname":null,"remark":null,"alias":null,"relation":"non_contact","gender":"female",
            "classification":{"category":"openim","namespace":"openim","businessType":null,"businessKind":null,"openIm":{"appId":null,"wordingId":null,"wordings":[],"applications":[],
            "customInfo":[{"title":"Phone","text":"+1 555 0100","iconUrl":null,"action":{"type":1,"url":null,"tel":"+15550100","mailTo":null,"name":null,"pagePath":null},"imageUrls":[]}],
            "channelsUsername":"finder-example"}}});
        let parsed = serde_json::from_value::<NativeContact>(contact.clone()).unwrap();
        assert_eq!(parsed.gender, Some(wechat_core::ContactGender::Female));
        let openim = parsed.classification.unwrap().open_im.unwrap();
        assert_eq!(openim.custom_info[0].action.as_ref().unwrap().kind, Some(1));
        contact["gender"] = serde_json::json!("other");
        assert!(serde_json::from_value::<NativeContact>(contact).is_err());
        let generated = typescript();
        assert!(generated.contains("gender: ContactGender | null"));
        assert!(generated.contains("groupId?: string"));
    }
    #[test]
    fn wire_contract_rejects_numeric_remote_ids_and_bad_scope_shapes() {
        assert!(serde_json::from_value::<NativeMessage>(serde_json::json!({"id":"m","accountId":"a","threadId":"t","serverId":9007199254740992u64,"senderId":null,"type":1,"direction":null,"body":null,"createdAt":null,"mentions":{"state":"unknown","userIds":[],"self":null,"all":null,"source":null},"version":"1","media":[]})).is_err());
    }
    #[test]
    fn recall_notice_is_optional_nullable_and_keeps_text() {
        for value in [
            serde_json::json!({"observedAt":"2026-10-23T00:00:00Z"}),
            serde_json::json!({"observedAt":"2026-10-23T00:00:00Z","replacementText":null}),
            serde_json::json!({"observedAt":"2026-10-23T00:00:00Z","replacementText":"Server notice"}),
        ] {
            assert!(serde_json::from_value::<NativeRecallInfo>(value).is_ok());
        }
        assert!(serde_json::from_value::<NativeRecallInfo>(
            serde_json::json!({"observedAt":"2026-10-23T00:00:00Z","replacementText":42})
        )
        .is_err());
        let generated = typescript();
        assert!(generated.contains("replacementText?: string | null"));
        assert!(!generated.contains("originalSenderId"));
        assert!(!generated.contains("originalDirection"));
    }
    #[test]
    fn deleted_members_preserve_position_without_fabricated_resources() {
        let page = serde_json::json!({"items":[{"id":"gone","deleted":true,"version":"2"}],"nextCursor":null,"coverage":{},"sourceGeneration":"g"});
        assert!(checked::<NativePage<NativeMessage>>(page).is_ok());
        let streaming = serde_json::json!({"items":[],"nextCursor":"c1","coverage":{},"sourceGeneration":"g","scanComplete":false});
        let parsed: NativePage<NativeMessage> = serde_json::from_value(streaming).unwrap();
        assert_eq!(parsed.scan_complete, Some(false));
        assert!(typescript().contains("scanComplete?: boolean"));
        assert!(serde_json::from_value::<NativeTombstone>(
            serde_json::json!({"id":"x","deleted":false,"version":"1"})
        )
        .is_err());
    }
    #[test]
    fn quoted_sender_name_is_optional_and_preserved_in_contracts() {
        let mut value = serde_json::json!({"serverId":"123","type":1,"senderId":"123456@openim"});
        let without_name: NativeQuoteReference = serde_json::from_value(value.clone()).unwrap();
        assert!(serde_json::to_value(without_name)
            .unwrap()
            .get("senderName")
            .is_none());
        value["senderName"] = serde_json::json!("Example member");
        let with_name: NativeQuoteReference = serde_json::from_value(value).unwrap();
        assert_eq!(
            serde_json::to_value(with_name).unwrap()["senderName"],
            "Example member"
        );
        assert!(typescript().contains("senderName?: string"));
    }
    #[test]
    fn generated_contract_uses_lossless_strings_and_nullable_metadata() {
        let generated = typescript_shapes();
        assert!(generated.contains("NATIVE_MAX_SOURCE_BYTES = 536870912 as const"));
        assert!(generated.contains("NATIVE_MAX_ORDINARY_SOURCE_BYTES = 26214383 as const"));
        assert!(generated.contains("NATIVE_MAX_VIDEO_SOURCE_BYTES = 536870912 as const"));
        assert!(generated.contains("videoQuality?: VideoSendQuality"));
        assert!(generated.contains("imageQuality?: ImageSendQuality"));
        assert!(generated.contains("serverId: string | null"));
        assert!(generated.contains("unreadCount: number | null"));
        assert!(generated.contains("type NativePage<T>"));
        assert!(generated.contains("quote?: QuoteSendReference"));
        assert!(generated
            .contains("type QuoteSendReference = { messageId?: string, serverId?: string,"));
    }
    #[test]
    fn text_mentions_contract_has_optional_fields_without_accepting_raw_source() {
        for mentions in [
            serde_json::json!({"userIds":["member_a"]}),
            serde_json::json!({"all":true}),
        ] {
            let body =
                serde_json::json!({"threadId":"room@chatroom","text":"Hello","mentions":mentions});
            let parsed: NativeTextSendRequest = serde_json::from_value(body.clone()).unwrap();
            parsed.mentions.as_ref().unwrap().validate().unwrap();
            assert_eq!(serde_json::to_value(parsed).unwrap(), body);
        }
        for invalid in [
            serde_json::json!({"userIds":"a"}),
            serde_json::json!({"all":"true"}),
            serde_json::json!({"userIds":["a"],"source":"xml"}),
        ] {
            assert!(serde_json::from_value::<NativeTextSendRequest>(
                serde_json::json!({"threadId":"room@chatroom","text":"Hello","mentions":invalid})
            )
            .is_err());
        }
        let generated = typescript();
        assert!(generated.contains("mentions?: TextMentions"));
        assert!(generated.contains("userIds?: Array<string>"));
        assert!(generated.contains("all?: boolean"));
    }
    #[test]
    fn text_send_contract_accepts_either_or_both_quote_ids_and_rejects_untrusted_content() {
        for quote in [
            serde_json::json!({"messageId":"opaque/source","serverId":"18446744073709551615"}),
            serde_json::json!({"messageId":"opaque/source"}),
            serde_json::json!({"serverId":"18446744073709551615"}),
        ] {
            let request = serde_json::json!({"threadId":"peer","text":"Reply","quote":quote});
            let parsed: NativeTextSendRequest = serde_json::from_value(request.clone()).unwrap();
            assert_eq!(serde_json::to_value(parsed).unwrap(), request);
        }
        let plain = serde_json::json!({"threadId":"peer","text":"Reply"});
        let parsed: NativeTextSendRequest = serde_json::from_value(plain.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), plain);
        for quote in [
            serde_json::json!({"messageId":"source","serverId":9007199254740993u64}),
            serde_json::json!({"messageId":42}),
            serde_json::json!({"serverId":42}),
            serde_json::json!({"messageId":"source","serverId":"42","content":"caller text"}),
            serde_json::json!({"serverId":"42","content":"caller text"}),
        ] {
            let invalid = serde_json::json!({"threadId":"peer","text":"Reply","quote":quote});
            assert!(serde_json::from_value::<NativeTextSendRequest>(invalid).is_err());
        }
        let schema =
            serde_json::to_value(schemars::schema_for!(wechat_core::QuoteSendReference)).unwrap();
        assert_eq!(schema["additionalProperties"], false);
        assert!(schema.get("required").is_none());
        assert!(schema["properties"]["messageId"].is_object());
        assert!(schema["properties"]["serverId"].is_object());
    }
}

#[cfg(test)]
mod read_contract_tests {
    use super::*;
    #[test]
    fn location_is_additive_and_names_its_coordinate_system() {
        let mut value = serde_json::json!({"id":"pin","accountId":"a","threadId":"t","serverId":"42",
            "senderId":"u","type":48,"direction":"incoming","body":"[Location]",
            "createdAt":null,"mentions":{"state":"unknown","userIds":[],"self":null,"all":null,"source":null},"version":"v","media":[]});
        let old: NativeMessage = serde_json::from_value(value.clone()).unwrap();
        assert!(old.location.is_none());
        value["location"] = serde_json::json!({"latitude":12.5,"longitude":-45.25,"wechatLatitude":12.5,"wechatLongitude":-45.25,"name":"Example park","address":null,"scale":-2,"mapType":"supplied","poiId":null,"coordinateSystem":"wgs84"});
        let parsed: NativeMessage = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(
            serde_json::to_value(parsed).unwrap()["location"],
            value["location"]
        );
        value["location"]["coordinateSystem"] = serde_json::json!("unknown");
        assert!(serde_json::from_value::<NativeMessage>(value).is_err());
    }
    #[test]
    fn chat_history_is_additive_and_round_trips_nested_items() {
        let mut value = serde_json::json!({"id":"fwd","accountId":"a","threadId":"t","serverId":"42",
            "senderId":"u","type":49,"appMessageType":19,"direction":"incoming","body":"[Chat History] Team",
            "createdAt":null,"mentions":{"state":"unknown","userIds":[],"self":null,"all":null,"source":null},"version":"v","media":[]});
        let old: NativeMessage = serde_json::from_value(value.clone()).unwrap();
        assert!(old.chat_history.is_none());
        value["chatHistory"] = serde_json::json!({"title":"Team","truncated":false,"items":[
            {"id":"0","kind":"image","dataType":2,"senderName":"Alice","advertisedByteLength":2048},
            {"id":"1","kind":"chat_history","dataType":17,"title":"Inner","items":[{"id":"1_0","kind":"text","dataType":1,"text":"hi"}]},
            {"id":"2","kind":"chat_history","dataType":17,"unavailable":"depth_limit"}]});
        let parsed: NativeMessage = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(
            serde_json::to_value(parsed).unwrap()["chatHistory"],
            value["chatHistory"]
        );
        value["chatHistory"]["items"][0]["kind"] = serde_json::json!("hologram");
        assert!(serde_json::from_value::<NativeMessage>(value).is_err());
    }
    #[test]
    fn message_contract_keeps_embedded_quote_content_without_an_original_local_id() {
        let value = serde_json::json!({"id":"reply","accountId":"a","threadId":"t","serverId":"42",
            "senderId":"u","type":49,"appMessageType":57,"direction":"incoming","body":"Current comment",
            "createdAt":null,"mentions":{"state":"unknown","userIds":[],"self":null,"all":null,"source":null},"version":"v","media":[],
            "quote":{"serverId":"18446744073709551615","type":49,"state":"embedded","senderId":"other",
                "direction":"incoming","appMessageType":5,"embeddedText":"[Link] Article\nhttps://example.com/article","embeddedImage":false}});
        let parsed: NativeMessage = serde_json::from_value(value.clone()).unwrap();
        let result = serde_json::to_value(parsed).unwrap();
        assert_eq!(result["quote"], value["quote"]);
        assert!(result["quote"].get("id").is_none());
        let mut suppressed = value;
        suppressed["quote"] =
            serde_json::json!({"serverId":"18446744073709551615","type":49,"state":"recalled"});
        let parsed: NativeMessage = serde_json::from_value(suppressed).unwrap();
        let result = serde_json::to_value(parsed).unwrap();
        assert_eq!(result["body"], "Current comment");
        assert_eq!(result["quote"]["state"], "recalled");
        assert!(result["quote"]["embeddedText"].is_null());
    }
    #[test]
    fn thread_read_rejects_retired_message_selection_instead_of_broadening_it() {
        assert!(serde_json::from_value::<NativeReadRequest>(
            serde_json::json!({"expectedVersion":"v"})
        )
        .is_ok());
        for field in ["messageIds", "throughMessageId"] {
            let mut value = serde_json::json!({"expectedVersion":"v"});
            value[field] = serde_json::json!("retired-boundary");
            assert!(serde_json::from_value::<NativeReadRequest>(value).is_err());
        }
    }
}
