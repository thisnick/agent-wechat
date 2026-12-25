//! Structured read-only summaries for rich WeChat message types.
//!
//! Each variant carries only bounded, display-safe fields extracted from canonical
//! profile XML. Private transport identifiers, payment tokens, tickets and
//! unverified URLs are never exposed.
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Category of a shared WeChat contact card.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ContactCardKind {
    /// Ordinary personal WeChat contact card.
    Personal,
    /// Official Account or Service Account card.
    OfficialAccount,
    /// WeCom (OpenIM) business contact card.
    Wecom,
    /// WeCom Customer Support contact card.
    CustomerSupport,
    /// Photo Account contact card.
    PhotoAccount,
    /// Channels (视频号) account card (type 49, subtype 50).
    Channels,
}

/// Media type of a stored VoIP call record.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CallMedia {
    /// Video call record.
    Video,
    /// Voice-only call record.
    Voice,
    /// Call record whose media type could not be established.
    Unknown,
}

/// Outcome recorded on a stored VoIP call record.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CallOutcome {
    /// Call connected and recorded a duration.
    Connected,
    /// Call did not connect.
    NotConnected,
    /// Caller canceled before pickup.
    Canceled,
    /// Other user canceled before pickup.
    CanceledByPeer,
    /// Call was declined locally.
    Declined,
    /// Call was declined by the other user.
    DeclinedByPeer,
    /// Local line was busy.
    Busy,
    /// Other user's line was busy.
    BusyPeer,
    /// Call was not answered locally.
    NotAnswered,
    /// Other user did not answer.
    NotAnsweredByPeer,
    /// Call was already answered on another device.
    AnsweredElsewhere,
    /// Call was declined on another device.
    DeclinedElsewhere,
    /// Call ended or disconnected.
    Ended,
    /// Other user's client cannot accept calls.
    UnsupportedByPeer,
    /// Outcome could not be determined from stored metadata.
    Unknown,
}

/// Live-stream status carried on a Channels Live share card.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ChannelsLiveStatus {
    /// Stream was reported live when the card was stored.
    Live,
    /// Stream was reported ended when the card was stored.
    Ended,
    /// Live status was absent or unrecognized.
    Unknown,
}

/// Status carried inside a WeChat Transfer message row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TransferStatus {
    /// Transfer is awaiting recipient confirmation.
    Pending,
    /// Delayed-arrival transfer is awaiting recipient confirmation.
    PendingDelayed,
    /// Transfer was accepted and settled.
    Accepted,
    /// Delayed-arrival transfer was accepted and awaits deposit.
    AcceptedDelayed,
    /// Transfer was rejected or refunded.
    Rejected,
    /// Transfer expired before acceptance.
    Expired,
    /// Transfer status was absent or unrecognized.
    Unknown,
}

/// Red-packet scene category carried on subtype 2001 messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RedPacketScene {
    /// Ordinary direct or group red packet.
    Ordinary,
    /// Enterprise or OpenIM red packet.
    Enterprise,
    /// Other red-packet scene.
    Other,
}

/// Claim status of a red packet when known from canonical evidence.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RedPacketStatus {
    /// Red packet is unopened.
    Unopened,
    /// Red packet has been opened.
    Opened,
    /// All shares of the red packet have been claimed.
    AllOpened,
    /// Red packet expired before being claimed.
    Expired,
    /// Status is not established from the stored message row alone.
    Unknown,
}

/// Whether this account created or owes payment on a group split-bill request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SplitBillInvolvement {
    /// This account created the split-bill request.
    Creator,
    /// This account is listed as a payer.
    Payer,
    /// This account does not need to pay.
    NotInvolved,
    /// Involvement could not be determined from the stored message.
    Unknown,
}

/// Structured read-only summary for a rich message type.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MessageSummary {
    /// Shared contact card (personal, Official Account, WeCom, Customer Support, Photo Account or Channels).
    ContactCard {
        /// Category of the shared contact card.
        #[serde(rename = "cardKind")]
        card_kind: ContactCardKind,
        /// Display name on the contact card. Omitted when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        nickname: Option<String>,
        /// Contact username carried on the card. Opaque `@stranger` tokens are omitted.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        username: Option<String>,
        /// Public WeChat alias carried on the card. Omitted when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        alias: Option<String>,
        /// Organization or company description for a WeCom contact card. Omitted when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        organization: Option<String>,
        /// True when Official Account verification flags are set on the card. Omitted otherwise.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        verified: Option<bool>,
        /// Certification description carried on an Official Account card. Omitted when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[serde(rename = "certInfo")]
        cert_info: Option<String>,
        /// Region text formatted from city and province when carried on the card. Omitted when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        region: Option<String>,
        /// Resolved canonical local contact ID when the card matches a saved contact or the signed-in account.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[serde(rename = "contactId")]
        contact_id: Option<String>,
        /// True when the card represents the signed-in account itself. Omitted otherwise.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[serde(rename = "isSelf")]
        is_self: Option<bool>,
        /// True when an avatar image is available through the message card-avatar or contact avatar route.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[serde(rename = "avatarAvailable")]
        avatar_available: Option<bool>,
        /// Account-bound opaque handle accepted by `POST /contact-requests` for adding the
        /// person on an unsaved personal or WeCom (`@openim`) card. Populated on single-message
        /// reads when the card carries a friend-request ticket.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[serde(rename = "recipientRef")]
        recipient_ref: Option<String>,
    },
    /// Stored voice or video call record (type 50).
    Call {
        /// Whether the call record represents a video or voice call.
        media: CallMedia,
        /// Server-supplied or locally saved call bubble text. When present, official clients show this verbatim.
        #[serde(rename = "displayText")]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        display_text: Option<String>,
        /// Structured call outcome parsed from local wording metadata, when available.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        outcome: Option<CallOutcome>,
        /// Call duration in whole seconds when recorded and greater than zero.
        #[serde(rename = "durationSeconds")]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        duration_seconds: Option<u32>,
    },
    /// Shared WeChat favorite note (type 49, subtype 24).
    Note {
        /// Note title when present.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        title: Option<String>,
        /// Short plain-text excerpt of the note when present.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        excerpt: Option<String>,
    },
    /// Shared Mini Program card or Mini Program profile card (type 49, subtypes 33 and 36).
    MiniProgram {
        /// Card title when present.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        title: Option<String>,
        /// Card description when present and distinct from the title.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        description: Option<String>,
        /// Mini Program display name when present.
        #[serde(rename = "appName")]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        app_name: Option<String>,
        /// True when subtype 33 carries a Mini Program profile card instead of a page share.
        #[serde(rename = "isProfileCard")]
        is_profile_card: bool,
    },
    /// Shared WeChat Channels live stream card (type 49, subtype 63).
    ChannelsLive {
        /// Stream title or description when present.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        title: Option<String>,
        /// Host or channel display name when present.
        #[serde(rename = "hostName")]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        host_name: Option<String>,
        /// Live status reported on the card when known.
        #[serde(rename = "liveStatus")]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        live_status: Option<ChannelsLiveStatus>,
    },
    /// Read-only WeChat Transfer record (type 49, subtype 2000).
    Transfer {
        /// Status recorded on this transfer message row.
        status: TransferStatus,
        /// Formatted transfer amount text as stored by WeChat, such as `￥0.01`. Omitted when absent.
        #[serde(rename = "amountText")]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        amount_text: Option<String>,
        /// Transfer note or memo supplied by the sender. Omitted when empty.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        memo: Option<String>,
        /// True when the transfer belongs to a group chat.
        #[serde(rename = "isGroup")]
        is_group: bool,
        /// Payer username when explicitly carried on the transfer payload.
        #[serde(rename = "payerId")]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        payer_id: Option<String>,
        /// Targeted recipient username when explicitly carried on the transfer payload.
        #[serde(rename = "recipientId")]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        recipient_id: Option<String>,
    },
    /// Read-only WeChat Red Packet record (type 49, subtype 2001 with non-split-bill scene).
    RedPacket {
        /// Scene category of the red packet.
        scene: RedPacketScene,
        /// Known status of the red packet; `unknown` when the stored row does not establish claim state.
        status: RedPacketStatus,
        /// Greeting or title displayed on the red packet. Omitted when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        greeting: Option<String>,
        /// Secondary prompt text carried on the red packet. Omitted when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        description: Option<String>,
        /// Exclusive recipient username for targeted group red packets. Omitted when absent.
        #[serde(rename = "recipientId")]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        recipient_id: Option<String>,
    },
    /// Read-only group split-bill request (type 49, subtype 2001 with scene 1001).
    SplitBill {
        /// Split-bill title or note when present.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        title: Option<String>,
        /// Whether this account created or owes payment on the split bill.
        involvement: SplitBillInvolvement,
    },
    /// Passive live-location sharing notice (type 49, subtype 17).
    LocationSharing {
        /// Supplied notice title when present.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        title: Option<String>,
    },
    /// Upload notice the sender's client posts while it uploads a file (type 49, subtype 74, or
    /// its variant 131). The file that follows replaces it: the same message ID becomes the file.
    FileUpload {
        /// Supplied filename when present.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        filename: Option<String>,
        /// Size in bytes of the file being uploaded, from the notice. Omitted when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional, type = "number")]
        size: Option<u64>,
    },
    /// Plain-text group announcement notice (type 49, subtype 87).
    GroupAnnouncement {
        /// Plain-text announcement body.
        text: String,
    },
    /// Group Note (接龙) with its entries (type 49, subtype 53).
    GroupNote {
        /// Identity shared by every copy of the same Group Note in this chat.
        #[serde(rename = "noteId")]
        note_id: String,
        /// Title the author gave the note. Omitted when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        title: Option<String>,
        /// Example line for entries, such as `name - note`. Omitted when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        format: Option<String>,
        /// Additional text after the entries. Omitted when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        extra: Option<String>,
        /// Account ID of the member who started the note. Omitted when absent.
        #[serde(rename = "authorId")]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        author_id: Option<String>,
        /// Entries in order, at most 200. Empty in a chat's `lastMessage`.
        entries: Vec<GroupNoteEntry>,
    },
    /// Pat line (拍一拍; type 49, subtype 62).
    Pat {
        /// Account ID of the member who patted.
        #[serde(rename = "fromId")]
        from_id: String,
        /// Account ID of the member who was patted.
        #[serde(rename = "pattedId")]
        patted_id: String,
        /// True when this account was patted.
        #[serde(rename = "targetsSelf")]
        targets_self: bool,
        /// The server's sentence with `${id}` placeholders. `body` holds it
        /// filled in with current names.
        template: String,
        /// The patted member's pat suffix, when the server supplies one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        suffix: Option<String>,
    },
    /// Official Account single- or multi-article push (`<mmreader><category><item>`).
    OfficialAccountArticles {
        /// Display name of the Official Account that sent the push, when carried in the message.
        #[serde(rename = "accountName")]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        account_name: Option<String>,
        /// Username of the Official Account that sent the push, when carried in the message.
        #[serde(rename = "accountId")]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        account_id: Option<String>,
        /// Total article count when `items` is truncated for thread previews.
        #[serde(rename = "totalCount")]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        total_count: Option<u32>,
        /// Articles in this push in order (`0` is the cover article; `1..N-1` are secondary items).
        items: Vec<OfficialAccountArticleItem>,
    },
    /// Official Account or Service Notification template card (`<mmreader><template_detail>`).
    TemplateNotification {
        /// Card title when present.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        title: Option<String>,
        /// Secondary description when present and distinct from `title`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        subtitle: Option<String>,
        /// Publishing account display name when present.
        #[serde(rename = "accountName")]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        account_name: Option<String>,
        /// Ordered key/value detail rows carried on the template card.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[ts(optional, as = "Option<_>")]
        fields: Vec<TemplateNotificationField>,
        /// Destination `http` or `https` URL when carried on the card.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        url: Option<String>,
    },
}

/// One article entry inside an Official Account `<mmreader>` push message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OfficialAccountArticleItem {
    /// Zero-based position of this article within the push (`0` is the cover article).
    pub index: u32,
    /// Article title. May be empty when the push only carries a link or digest.
    pub title: String,
    /// Short summary text carried on the item. Omitted when absent or identical to `title`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub digest: Option<String>,
    /// Validated `http` or `https` address of the article. Omitted when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub url: Option<String>,
    /// Validated `http` or `https` cover image address. Omitted when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cover_url: Option<String>,
    /// Publication timestamp as RFC 3339 when supplied in `<pub_time>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub published_at: Option<String>,
    /// True when `url` points at `mp.weixin.qq.com` and can be read via `GET /messages/{id}/article?item=<index>`.
    pub article_readable: bool,
}

/// One label/value row inside a WeChat template notification card.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TemplateNotificationField {
    /// Field label (may be empty for standalone value rows).
    pub label: String,
    /// Field value.
    pub value: String,
}

/// One entry of a Group Note.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
pub struct GroupNoteEntry {
    /// Account ID of the member who added the entry. Omitted when absent.
    #[serde(rename = "senderId")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub sender_id: Option<String>,
    /// Entry text.
    pub text: String,
    /// When the entry was added, as an RFC 3339 time. Omitted when absent.
    #[serde(rename = "createdAt")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub created_at: Option<String>,
}

pub(crate) fn strip_group_sender_prefix<'a>(
    peer: Option<&str>,
    sender: Option<&str>,
    content: &'a str,
) -> &'a str {
    if peer.is_some_and(|s| s.ends_with("@chatroom") || s.ends_with("@im.chatroom")) {
        if let Some(sender) = sender {
            if let Some(rest) = content.strip_prefix(&format!("{sender}:\n")) {
                return rest;
            }
        }
    }
    content
}

pub(crate) fn parse_basic_contact_card(content: &str) -> Option<MessageSummary> {
    crate::contact_cards::parse_contact_card(42, content)
}

pub(crate) fn parse_app_notice_summary(
    app: roxmltree::Node<'_, '_>,
    subtype: i32,
    _title: Option<&str>,
) -> Option<MessageSummary> {
    match subtype {
        // Supplied notice text only; this does not join live-location sharing.
        17 => crate::links::text(app, "title", 16384)
            .map(|title| MessageSummary::LocationSharing { title: Some(title) }),
        // A retained notice does not establish the current transfer state.
        crate::app_subtypes::FILE_UPLOAD_NOTICE
        | crate::app_subtypes::FILE_UPLOAD_NOTICE_VARIANT => {
            crate::upload_notices::notice_summary(app)
        }
        // The companion announcement field contains editor HTML. Read only
        // the plain-text field rather than exposing that document as markup.
        87 => crate::links::text(app, "textannouncement", 16384)
            .map(|text| MessageSummary::GroupAnnouncement { text }),
        crate::app_subtypes::LINK => {
            crate::official_account_messages::parse_mmreader_summary(app, subtype)
        }
        _ => None,
    }
}

/// Contact-card parser hook (`42`, `66`, and `67`).
pub(crate) fn parse_contact_card_summary(kind: i64, content: &str) -> Option<MessageSummary> {
    crate::contact_cards::parse_contact_card(kind, content)
}

/// Quotable contact-card message types (`42` and `66`; type `67` is not quotable).
pub(crate) fn is_supported_quoted_contact_card_type(kind: i32) -> bool {
    matches!(kind, 42 | 66)
}

/// Extension point for non-app message summaries (`42`/`66`/`67` contact cards and `50` calls).
pub(crate) fn parse_non_app_message_summary(
    msg: &wechat_profile::Message,
    _own: Option<&str>,
) -> Option<MessageSummary> {
    let content = msg.content.text.as_deref()?;
    if matches!(msg.message_type, 42 | 66 | 67) {
        let stripped = crate::contact_cards::strip_card_sender_prefix(
            msg.peer.as_deref(),
            msg.sender.as_deref(),
            content,
        );
        return parse_contact_card_summary(msg.message_type, stripped);
    }
    let content = strip_group_sender_prefix(msg.peer.as_deref(), msg.sender.as_deref(), content);
    parse_call_message_summary(msg.message_type, content)
}

/// Extension point for quoted non-app message summaries (`42` and `66`).
pub(crate) fn parse_quoted_non_app_summary(kind: i32, content: &str) -> Option<MessageSummary> {
    if is_supported_quoted_contact_card_type(kind) {
        return parse_contact_card_summary(i64::from(kind), content);
    }
    None
}

/// Extension point for VoIP call message summaries (type `50`).
pub(crate) fn parse_call_message_summary(kind: i64, content: &str) -> Option<MessageSummary> {
    crate::readonly_summaries::parse_call_message(kind, content)
}

/// Quotable extended app-message subtypes (`24`, `33`, `36`, `50`, `53`, `63`, `2000`, `2001`).
pub(crate) fn is_supported_extended_quoted_app_subtype(subtype: i32) -> bool {
    crate::readonly_summaries::is_supported_quoted_subtype(subtype)
}

/// Extension point for additional app-message subtypes (`24`, `33`, `36`, `50`, `53`, `63`, `2000`, `2001`).
pub(crate) fn parse_extended_app_summary(
    content: &str,
    app: roxmltree::Node<'_, '_>,
    subtype: i32,
    title: Option<&str>,
    own: Option<&str>,
    outgoing: Option<bool>,
    is_group: bool,
) -> Option<MessageSummary> {
    crate::readonly_summaries::parse_extended_app_message(
        content, app, subtype, title, own, outgoing, is_group,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_body_and_thread_text_preserve_plain_text_compatibility() {
        let card = MessageSummary::ContactCard {
            card_kind: ContactCardKind::Personal,
            nickname: Some("Alice".into()),
            username: Some("wxid_alice".into()),
            alias: None,
            organization: None,
            verified: None,
            cert_info: None,
            region: None,
            contact_id: None,
            is_self: None,
            avatar_available: None,
            recipient_ref: None,
        };
        assert_eq!(card.fallback_body(), "[Shared contact]\nAlice");
        assert_eq!(card.fallback_thread_text(), "Shared contact");

        let transfer = MessageSummary::Transfer {
            status: TransferStatus::Pending,
            amount_text: Some("￥0.01".into()),
            memo: Some("Lunch".into()),
            is_group: false,
            payer_id: None,
            recipient_id: None,
        };
        assert_eq!(
            transfer.fallback_body(),
            "[Transfer]\n￥0.01 · Pending\nLunch"
        );
        assert_eq!(
            transfer.fallback_thread_text(),
            "[Transfer] ￥0.01 · Pending"
        );

        let call = MessageSummary::Call {
            media: CallMedia::Video,
            display_text: None,
            outcome: Some(CallOutcome::Connected),
            duration_seconds: Some(134),
        };
        assert_eq!(call.fallback_body(), "[Video call]\nDuration 02:14");
        assert_eq!(call.fallback_thread_text(), "Video call");
    }

    #[test]
    fn notice_subtypes_populate_structured_summaries_and_legacy_fallback_bodies() {
        for (xml, expected_kind, expected_body) in [
            (
                "<msg><appmsg><type>17</type><title>Sharing live location</title></appmsg></msg>",
                "location_sharing",
                "[Location sharing notice]\nSharing live location",
            ),
            (
                "<msg><appmsg><type>74</type><title>report.pdf</title></appmsg></msg>",
                "file_upload",
                "[File uploading] report.pdf",
            ),
            (
                "<msg><appmsg><type>131</type><title>slides.key</title><appattach><totallen>4096</totallen></appattach></appmsg></msg>",
                "file_upload",
                "[File uploading] slides.key",
            ),
            (
                "<msg><appmsg><type>87</type><textannouncement>Meeting at 3pm</textannouncement></appmsg></msg>",
                "group_announcement",
                "[Group announcement]\nMeeting at 3pm",
            ),
        ] {
            let app = crate::quotes::app_message(xml).unwrap();
            let summary = app.summary.expect("expected summary");
            assert_eq!(serde_json::to_value(&summary).unwrap()["kind"], expected_kind);
            assert_eq!(app.text.as_deref(), Some(expected_body));
        }
        // Control characters in subtype 74 title must be rejected.
        let bad_74 = crate::quotes::app_message(
            "<msg><appmsg><type>74</type><title>bad\u{0085}file.pdf</title></appmsg></msg>",
        );
        assert!(bad_74.and_then(|app| app.summary).is_none());

        // Thread previews bound oversized summary strings and strip control characters.
        let huge = MessageSummary::GroupAnnouncement {
            text: format!("{}end", "a".repeat(300)),
        };
        let bounded = huge.bounded_for_thread_preview();
        match bounded {
            MessageSummary::GroupAnnouncement { text } => assert_eq!(text.chars().count(), 240),
            other => panic!("unexpected summary: {other:?}"),
        }
    }
}
