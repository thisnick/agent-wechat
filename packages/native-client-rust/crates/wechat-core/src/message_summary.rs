//! Structured read-only summaries for rich WeChat message types.
//!
//! Each variant carries only bounded, display-safe fields extracted from canonical
//! profile XML. Private transport identifiers, payment tokens, tickets and
//! unverified URLs are never exposed.
use serde::{Deserialize, Serialize};

/// Category of a shared WeChat contact card.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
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
}

/// Media type of a stored VoIP call record.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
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
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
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
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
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
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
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
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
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
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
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
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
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
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MessageSummary {
    /// Shared contact card (personal, Official Account, WeCom, Customer Support or Photo Account).
    ContactCard {
        /// Category of the shared contact card.
        #[serde(rename = "cardKind")]
        card_kind: ContactCardKind,
        /// Display name on the contact card. Omitted when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "typescript", ts(optional))]
        nickname: Option<String>,
        /// Contact username carried on the card. Opaque `@stranger` tokens are omitted.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "typescript", ts(optional))]
        username: Option<String>,
        /// Public WeChat alias carried on the card. Omitted when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "typescript", ts(optional))]
        alias: Option<String>,
        /// Organization or company description for a WeCom contact card. Omitted when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "typescript", ts(optional))]
        organization: Option<String>,
        /// True when Official Account verification flags are set on the card. Omitted otherwise.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "typescript", ts(optional))]
        verified: Option<bool>,
        /// Certification description carried on an Official Account card. Omitted when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "typescript", ts(optional))]
        #[serde(rename = "certInfo")]
        cert_info: Option<String>,
        /// Region text formatted from city and province when carried on the card. Omitted when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "typescript", ts(optional))]
        region: Option<String>,
        /// Resolved canonical local contact ID when the card matches a saved contact or the signed-in account.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "typescript", ts(optional))]
        #[serde(rename = "contactId")]
        contact_id: Option<String>,
        /// True when the card represents the signed-in account itself. Omitted otherwise.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "typescript", ts(optional))]
        #[serde(rename = "isSelf")]
        is_self: Option<bool>,
        /// True when an avatar image is available through the message card-avatar or contact avatar route.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "typescript", ts(optional))]
        #[serde(rename = "avatarAvailable")]
        avatar_available: Option<bool>,
        /// Account-bound opaque handle accepted by `POST /contacts/requests` for adding an unsaved personal card. Populated on single-message reads when eligible.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "typescript", ts(optional))]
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
        #[cfg_attr(feature = "typescript", ts(optional))]
        display_text: Option<String>,
        /// Structured call outcome parsed from local wording metadata, when available.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "typescript", ts(optional))]
        outcome: Option<CallOutcome>,
        /// Call duration in whole seconds when recorded and greater than zero.
        #[serde(rename = "durationSeconds")]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "typescript", ts(optional))]
        duration_seconds: Option<u32>,
    },
    /// Shared WeChat favorite note (type 49, subtype 24).
    Note {
        /// Note title when present.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "typescript", ts(optional))]
        title: Option<String>,
        /// Short plain-text excerpt of the note when present.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "typescript", ts(optional))]
        excerpt: Option<String>,
    },
    /// Shared Mini Program card or Mini Program profile card (type 49, subtypes 33 and 36).
    MiniProgram {
        /// Card title when present.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "typescript", ts(optional))]
        title: Option<String>,
        /// Card description when present and distinct from the title.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "typescript", ts(optional))]
        description: Option<String>,
        /// Mini Program display name when present.
        #[serde(rename = "appName")]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "typescript", ts(optional))]
        app_name: Option<String>,
        /// True when subtype 33 carries a Mini Program profile card instead of a page share.
        #[serde(rename = "isProfileCard")]
        is_profile_card: bool,
    },
    /// Shared WeChat Channels live stream card (type 49, subtype 63).
    ChannelsLive {
        /// Stream title or description when present.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "typescript", ts(optional))]
        title: Option<String>,
        /// Host or channel display name when present.
        #[serde(rename = "hostName")]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "typescript", ts(optional))]
        host_name: Option<String>,
        /// Live status reported on the card when known.
        #[serde(rename = "liveStatus")]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "typescript", ts(optional))]
        live_status: Option<ChannelsLiveStatus>,
    },
    /// Read-only WeChat Transfer record (type 49, subtype 2000).
    Transfer {
        /// Status recorded on this transfer message row.
        status: TransferStatus,
        /// Formatted transfer amount text as stored by WeChat, such as `￥0.01`. Omitted when absent.
        #[serde(rename = "amountText")]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "typescript", ts(optional))]
        amount_text: Option<String>,
        /// Transfer note or memo supplied by the sender. Omitted when empty.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "typescript", ts(optional))]
        memo: Option<String>,
        /// True when the transfer belongs to a group chat.
        #[serde(rename = "isGroup")]
        is_group: bool,
        /// Payer username when explicitly carried on the transfer payload.
        #[serde(rename = "payerId")]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "typescript", ts(optional))]
        payer_id: Option<String>,
        /// Targeted recipient username when explicitly carried on the transfer payload.
        #[serde(rename = "recipientId")]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "typescript", ts(optional))]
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
        #[cfg_attr(feature = "typescript", ts(optional))]
        greeting: Option<String>,
        /// Secondary prompt text carried on the red packet. Omitted when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "typescript", ts(optional))]
        description: Option<String>,
        /// Exclusive recipient username for targeted group red packets. Omitted when absent.
        #[serde(rename = "recipientId")]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "typescript", ts(optional))]
        recipient_id: Option<String>,
    },
    /// Read-only group split-bill request (type 49, subtype 2001 with scene 1001).
    SplitBill {
        /// Split-bill title or note when present.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "typescript", ts(optional))]
        title: Option<String>,
        /// Whether this account created or owes payment on the split bill.
        involvement: SplitBillInvolvement,
    },
    /// Passive live-location sharing notice (type 49, subtype 17).
    LocationSharing {
        /// Supplied notice title when present.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "typescript", ts(optional))]
        title: Option<String>,
    },
    /// Passive file-upload placeholder notice (type 49, subtype 74).
    FileUpload {
        /// Supplied filename when present.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "typescript", ts(optional))]
        filename: Option<String>,
    },
    /// Plain-text group announcement notice (type 49, subtype 87).
    GroupAnnouncement {
        /// Plain-text announcement body.
        text: String,
    },
}

pub(crate) fn format_call_duration(seconds: u32) -> String {
    if seconds >= 3600 {
        format!(
            "{:02}:{:02}:{:02}",
            seconds / 3600,
            (seconds % 3600) / 60,
            seconds % 60
        )
    } else {
        format!("{:02}:{:02}", seconds / 60, seconds % 60)
    }
}

fn call_outcome_label(outcome: CallOutcome) -> &'static str {
    match outcome {
        CallOutcome::Connected => "Duration",
        CallOutcome::NotConnected => "Not connected",
        CallOutcome::Canceled => "Canceled",
        CallOutcome::CanceledByPeer => "Call canceled by other user",
        CallOutcome::Declined => "Declined",
        CallOutcome::DeclinedByPeer => "Call declined by other user",
        CallOutcome::Busy | CallOutcome::BusyPeer => "Line busy",
        CallOutcome::NotAnswered | CallOutcome::NotAnsweredByPeer => "Not answered",
        CallOutcome::AnsweredElsewhere => "Already answered on another device",
        CallOutcome::DeclinedElsewhere => "Declined on other device",
        CallOutcome::Ended => "Call ended",
        CallOutcome::UnsupportedByPeer => "User can't accept calls",
        CallOutcome::Unknown => "Call",
    }
}

fn transfer_status_label(status: TransferStatus) -> &'static str {
    match status {
        TransferStatus::Pending | TransferStatus::PendingDelayed => "Pending",
        TransferStatus::Accepted | TransferStatus::AcceptedDelayed => "Accepted",
        TransferStatus::Rejected => "Refunded",
        TransferStatus::Expired => "Expired",
        TransferStatus::Unknown => "Transfer",
    }
}

fn bound_preview_text(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| !c.is_control())
        .take(240)
        .collect()
}

fn bound_opt_preview(value: &Option<String>) -> Option<String> {
    value
        .as_deref()
        .map(bound_preview_text)
        .filter(|s| !s.is_empty())
}

impl MessageSummary {
    /// Returns a copy with all string fields stripped of control characters and
    /// bounded for inclusion on `/threads` pages (`lastMessage.summary`).
    pub(crate) fn bounded_for_thread_preview(&self) -> Self {
        match self {
            Self::ContactCard {
                card_kind,
                nickname,
                username,
                alias,
                organization,
                verified,
                cert_info,
                region,
                contact_id,
                is_self,
                avatar_available,
                recipient_ref: _,
            } => Self::ContactCard {
                card_kind: *card_kind,
                nickname: bound_opt_preview(nickname),
                username: bound_opt_preview(username),
                alias: bound_opt_preview(alias),
                organization: bound_opt_preview(organization),
                verified: *verified,
                cert_info: bound_opt_preview(cert_info),
                region: bound_opt_preview(region),
                contact_id: bound_opt_preview(contact_id),
                is_self: *is_self,
                avatar_available: *avatar_available,
                recipient_ref: None,
            },
            Self::Call {
                media,
                display_text,
                outcome,
                duration_seconds,
            } => Self::Call {
                media: *media,
                display_text: bound_opt_preview(display_text),
                outcome: *outcome,
                duration_seconds: *duration_seconds,
            },
            Self::Note { title, excerpt } => Self::Note {
                title: bound_opt_preview(title),
                excerpt: bound_opt_preview(excerpt),
            },
            Self::MiniProgram {
                title,
                description,
                app_name,
                is_profile_card,
            } => Self::MiniProgram {
                title: bound_opt_preview(title),
                description: bound_opt_preview(description),
                app_name: bound_opt_preview(app_name),
                is_profile_card: *is_profile_card,
            },
            Self::ChannelsLive {
                title,
                host_name,
                live_status,
            } => Self::ChannelsLive {
                title: bound_opt_preview(title),
                host_name: bound_opt_preview(host_name),
                live_status: *live_status,
            },
            Self::Transfer {
                status,
                amount_text,
                memo,
                is_group,
                payer_id,
                recipient_id,
            } => Self::Transfer {
                status: *status,
                amount_text: bound_opt_preview(amount_text),
                memo: bound_opt_preview(memo),
                is_group: *is_group,
                payer_id: bound_opt_preview(payer_id),
                recipient_id: bound_opt_preview(recipient_id),
            },
            Self::RedPacket {
                scene,
                status,
                greeting,
                description,
                recipient_id,
            } => Self::RedPacket {
                scene: *scene,
                status: *status,
                greeting: bound_opt_preview(greeting),
                description: bound_opt_preview(description),
                recipient_id: bound_opt_preview(recipient_id),
            },
            Self::SplitBill { title, involvement } => Self::SplitBill {
                title: bound_opt_preview(title),
                involvement: *involvement,
            },
            Self::LocationSharing { title } => Self::LocationSharing {
                title: bound_opt_preview(title),
            },
            Self::FileUpload { filename } => Self::FileUpload {
                filename: bound_opt_preview(filename),
            },
            Self::GroupAnnouncement { text } => Self::GroupAnnouncement {
                text: bound_preview_text(text),
            },
        }
    }

    /// Readable plain-text fallback kept in `body` / `embeddedText` for older clients and scripts.
    pub(crate) fn fallback_body(&self) -> String {
        match self {
            Self::ContactCard {
                nickname, username, ..
            } => {
                let name = nickname
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .or(username.as_deref())
                    .unwrap_or("Unknown");
                format!("[Shared contact]\n{name}")
            }
            Self::Call {
                media,
                display_text,
                outcome,
                duration_seconds,
            } => {
                let header = match media {
                    CallMedia::Video => "[Video call]",
                    CallMedia::Voice => "[Voice call]",
                    CallMedia::Unknown => "[Call]",
                };
                if let Some(text) = display_text.as_deref().filter(|s| !s.trim().is_empty()) {
                    return format!("{header}\n{text}");
                }
                if let Some(outcome) = outcome {
                    let label = call_outcome_label(*outcome);
                    if let Some(secs) = duration_seconds.filter(|s| {
                        *s > 0 && matches!(outcome, CallOutcome::Connected | CallOutcome::Ended)
                    }) {
                        return format!("{header}\n{label} {}", format_call_duration(secs));
                    }
                    if *outcome != CallOutcome::Unknown {
                        return format!("{header}\n{label}");
                    }
                }
                if let Some(secs) = duration_seconds.filter(|s| *s > 0) {
                    return format!("{header}\nDuration {}", format_call_duration(secs));
                }
                header.to_owned()
            }
            Self::Note { title, excerpt } => {
                let mut lines = vec!["[Note]".to_owned()];
                if let Some(title) = title.as_deref().filter(|s| !s.trim().is_empty()) {
                    lines.push(title.to_owned());
                }
                if let Some(excerpt) = excerpt
                    .as_deref()
                    .filter(|s| !s.trim().is_empty() && Some(*s) != title.as_deref())
                {
                    lines.push(excerpt.to_owned());
                }
                lines.join("\n")
            }
            Self::MiniProgram {
                title,
                description,
                app_name,
                ..
            } => {
                let mut lines = vec!["[Mini Program]".to_owned()];
                if let Some(app_name) = app_name.as_deref().filter(|s| !s.trim().is_empty()) {
                    lines.push(app_name.to_owned());
                }
                if let Some(title) = title
                    .as_deref()
                    .filter(|s| !s.trim().is_empty() && Some(*s) != app_name.as_deref())
                {
                    lines.push(title.to_owned());
                }
                if let Some(desc) = description.as_deref().filter(|s| {
                    !s.trim().is_empty()
                        && Some(*s) != title.as_deref()
                        && Some(*s) != app_name.as_deref()
                }) {
                    lines.push(desc.to_owned());
                }
                lines.join("\n")
            }
            Self::ChannelsLive {
                title, host_name, ..
            } => {
                let mut lines = vec!["[Channels Live]".to_owned()];
                if let Some(host) = host_name.as_deref().filter(|s| !s.trim().is_empty()) {
                    lines.push(host.to_owned());
                }
                if let Some(title) = title
                    .as_deref()
                    .filter(|s| !s.trim().is_empty() && Some(*s) != host_name.as_deref())
                {
                    lines.push(title.to_owned());
                }
                lines.join("\n")
            }
            Self::Transfer {
                status,
                amount_text,
                memo,
                ..
            } => {
                let mut lines = vec!["[Transfer]".to_owned()];
                let mut detail = Vec::new();
                if let Some(amount) = amount_text.as_deref().filter(|s| !s.trim().is_empty()) {
                    detail.push(amount.to_owned());
                }
                if *status != TransferStatus::Unknown {
                    detail.push(transfer_status_label(*status).to_owned());
                }
                if !detail.is_empty() {
                    lines.push(detail.join(" · "));
                }
                if let Some(memo) = memo.as_deref().filter(|s| !s.trim().is_empty()) {
                    lines.push(memo.to_owned());
                }
                lines.join("\n")
            }
            Self::RedPacket { greeting, .. } => match greeting.as_deref() {
                Some(text) if !text.trim().is_empty() => format!("[Red Packet]\n{text}"),
                _ => "[Red Packet]".to_owned(),
            },
            Self::SplitBill { title, .. } => match title.as_deref() {
                Some(text) if !text.trim().is_empty() => format!("[Split Bill]\n{text}"),
                _ => "[Split Bill]".to_owned(),
            },
            Self::LocationSharing { title } => match title.as_deref() {
                Some(text) if !text.trim().is_empty() => {
                    format!("[Location sharing notice]\n{text}")
                }
                _ => "[Location sharing notice]".to_owned(),
            },
            Self::FileUpload { filename } => match filename.as_deref() {
                Some(text) if !text.trim().is_empty() => format!("[File upload notice]\n{text}"),
                _ => "[File upload notice]".to_owned(),
            },
            Self::GroupAnnouncement { text } => format!("[Group announcement]\n{text}"),
        }
    }

    /// Concise English fallback for `lastMessage.text` in thread summaries.
    pub(crate) fn fallback_thread_text(&self) -> String {
        match self {
            Self::ContactCard { .. } => "Shared contact".to_owned(),
            Self::Call { media, .. } => match media {
                CallMedia::Video => "Video call".to_owned(),
                CallMedia::Voice => "Voice call".to_owned(),
                CallMedia::Unknown => "Call".to_owned(),
            },
            Self::Note { title, .. } => match title.as_deref() {
                Some(text) if !text.trim().is_empty() => format!("[Note] {text}"),
                _ => "Note".to_owned(),
            },
            Self::MiniProgram {
                title, app_name, ..
            } => match title.as_deref().or(app_name.as_deref()) {
                Some(text) if !text.trim().is_empty() => format!("[Mini Program] {text}"),
                _ => "Mini Program".to_owned(),
            },
            Self::ChannelsLive {
                title, host_name, ..
            } => match title.as_deref().or(host_name.as_deref()) {
                Some(text) if !text.trim().is_empty() => format!("[Channels Live] {text}"),
                _ => "Channels Live".to_owned(),
            },
            Self::Transfer {
                status,
                amount_text,
                ..
            } => {
                let mut parts = Vec::new();
                if let Some(amount) = amount_text.as_deref().filter(|s| !s.trim().is_empty()) {
                    parts.push(amount);
                }
                if *status != TransferStatus::Unknown {
                    parts.push(transfer_status_label(*status));
                }
                if parts.is_empty() {
                    "Transfer".to_owned()
                } else {
                    format!("[Transfer] {}", parts.join(" · "))
                }
            }
            Self::RedPacket { greeting, .. } => match greeting.as_deref() {
                Some(text) if !text.trim().is_empty() => format!("[Red Packet] {text}"),
                _ => "Red Packet".to_owned(),
            },
            Self::SplitBill { title, .. } => match title.as_deref() {
                Some(text) if !text.trim().is_empty() => format!("[Split Bill] {text}"),
                _ => "Split Bill".to_owned(),
            },
            Self::LocationSharing { title } => match title.as_deref() {
                Some(text) if !text.trim().is_empty() => {
                    format!("[Location sharing notice] {text}")
                }
                _ => "Location sharing notice".to_owned(),
            },
            Self::FileUpload { filename } => match filename.as_deref() {
                Some(text) if !text.trim().is_empty() => format!("[File upload notice] {text}"),
                _ => "File upload notice".to_owned(),
            },
            Self::GroupAnnouncement { text } => format!("[Group announcement] {text}"),
        }
    }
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
        74 => crate::links::text(app, "title", 16384).map(|filename| MessageSummary::FileUpload {
            filename: Some(filename),
        }),
        // The companion announcement field contains editor HTML. Read only
        // the plain-text field rather than exposing that document as markup.
        87 => crate::links::text(app, "textannouncement", 16384)
            .map(|text| MessageSummary::GroupAnnouncement { text }),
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

/// Quotable extended app-message subtypes (`24`, `33`, `36`, `63`, `2000`, `2001`).
pub(crate) fn is_supported_extended_quoted_app_subtype(subtype: i32) -> bool {
    crate::readonly_summaries::is_supported_quoted_subtype(subtype)
}

/// Extension point for additional app-message subtypes (`24`, `33`, `36`, `63`, `2000`, `2001`).
pub(crate) fn parse_extended_app_summary(
    app: roxmltree::Node<'_, '_>,
    subtype: i32,
    title: Option<&str>,
    own: Option<&str>,
    outgoing: Option<bool>,
    is_group: bool,
) -> Option<MessageSummary> {
    crate::readonly_summaries::parse_extended_app_message(
        app, subtype, title, own, outgoing, is_group,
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
                "[File upload notice]\nreport.pdf",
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
