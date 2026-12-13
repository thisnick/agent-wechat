//! Public HTTP and SDK contracts for inspecting and opening red packets.
use crate::RedPacketStatus;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// The kind of ordinary red packet reported by WeChat (`hbType`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RedPacketKind {
    /// Direct 1:1 or fixed-amount red packet (`hbType = 0`).
    Direct,
    /// Group lucky-draw red packet (`hbType = 1`).
    LuckyDraw,
    /// Group exclusive red packet for a named recipient (`hbType = 3`).
    Exclusive,
    /// Any other red packet type value.
    Other,
}

impl RedPacketKind {
    /// Classify a wire `hbType` integer.
    pub fn from_wire(hb_type: i32) -> Self {
        match hb_type {
            0 => Self::Direct,
            1 => Self::LuckyDraw,
            3 => Self::Exclusive,
            _ => Self::Other,
        }
    }
}

/// How opening a red packet ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RedPacketOpenOutcome {
    /// This account opened the red packet and claimed its share.
    Done,
    /// The red packet was already opened, all claimed, expired, refunded or not
    /// openable by this account.
    Settled,
    /// WeChat refused the open request; `refusal` and `errorMessage` say why.
    Refused,
    /// The open request was sent but its reply was lost, and the follow-up
    /// status check could not confirm the result. Check WeChat on your phone
    /// before trying again.
    Unknown,
}

/// Why WeChat refused opening a red packet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RedPacketRefusal {
    /// The account must complete WeChat Pay real-name verification or ID upload
    /// before receiving money (`real_name_info.guide_flag` 1 or 2).
    RealNameRequired,
    /// WeChat Pay risk control intercepted the claim (`intercept_win.win_type != 0`).
    Intercepted,
    /// WeChat asked the user to continue on mobile WeChat (`jumpRemind`).
    PhoneRequired,
    /// Another server refusal; `errorMessage` gives WeChat's text when present.
    Other,
}

/// Query parameters for `GET /v1/accounts/{a}/messages/{id}/red-packet`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RedPacketQuery {
    /// When true, fetch receipt details (`qrydetailwxhb`) instead of stopping
    /// at the cover check.
    #[serde(default)]
    #[ts(optional)]
    pub detail: Option<bool>,
    /// Record offset for loading another page of claim records.
    #[serde(default)]
    #[ts(optional)]
    pub offset: Option<u32>,
    /// Opaque server timestamp from the previous page's `beforeTimestamp`,
    /// required when `offset` is set.
    #[serde(default)]
    #[ts(optional)]
    pub before_timestamp: Option<String>,
    /// Maximum number of claim records to request (1 to 50; defaults to 11).
    #[serde(default)]
    #[ts(optional)]
    pub limit: Option<u32>,
}

/// One recipient's claim entry in a red packet's receipt details.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RedPacketClaimRecord {
    /// Recipient display name returned by WeChat.
    pub recipient_name: String,
    /// Recipient WeChat username when supplied by WeChat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub recipient_username: Option<String>,
    /// Claimed amount in fen (1/100 yuan).
    #[ts(type = "number")]
    pub amount_cents: i64,
    /// Claim timestamp text returned by WeChat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub received_at_text: Option<String>,
    /// Server badge text such as luckiest draw when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub game_tips: Option<String>,
    /// Optional greeting answer when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub answer: Option<String>,
}

/// Receipt totals and claim records for a red packet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RedPacketDetail {
    /// Amount received by this account in fen (1/100 yuan), or 0 if not claimed.
    #[ts(type = "number")]
    pub amount_cents: i64,
    /// Number of red packets claimed so far.
    pub received_count: i32,
    /// Total amount claimed so far in fen (1/100 yuan).
    #[ts(type = "number")]
    pub received_amount_cents: i64,
    /// Total number of red packets in this envelope.
    pub total_count: i32,
    /// Total red packet amount in fen (1/100 yuan), or 0 when hidden.
    #[ts(type = "number")]
    pub total_amount_cents: i64,
    /// Summary heading returned by WeChat, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub head_title: Option<String>,
    /// Deposit destination wording returned by WeChat, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub change_wording: Option<String>,
    /// Claim records on this page.
    pub records: Vec<RedPacketClaimRecord>,
    /// Next record offset when more claim records can be loaded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub next_offset: Option<u32>,
    /// Opaque server timestamp to send with `nextOffset` to load more records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub before_timestamp: Option<String>,
}

/// The cover state and optional receipt details of a red packet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RedPacketView {
    /// The red packet message ID.
    pub message_id: String,
    /// Red packet kind (`direct`, `lucky_draw`, `exclusive`, or `other`).
    pub kind: RedPacketKind,
    /// Current display status derived from WeChat's reply.
    pub red_packet_status: RedPacketStatus,
    /// Whether this account can currently open the red packet.
    pub can_open: bool,
    /// Whether receipt details can be viewed for this red packet.
    pub can_view_details: bool,
    /// Whether this account sent the red packet.
    pub is_sender: bool,
    /// Sender display name returned by WeChat, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub sender_name: Option<String>,
    /// Sender WeChat username when supplied by WeChat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub sender_username: Option<String>,
    /// Red packet greeting, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub wishing: Option<String>,
    /// Server status wording shown on the cover, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub status_message: Option<String>,
    /// Extra cover wording returned by WeChat, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub extra_message: Option<String>,
    /// Receipt totals and claim records when details were requested or the
    /// cover was skipped (for example already opened or own direct red packet).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub detail: Option<RedPacketDetail>,
}

/// The result of attempting to open a red packet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RedPacketOpenResult {
    /// The red packet message ID.
    pub message_id: String,
    /// How the open attempt ended.
    pub outcome: RedPacketOpenOutcome,
    /// Whether `openwxhb` was actually sent to WeChat.
    pub sent: bool,
    /// Red packet kind when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub kind: Option<RedPacketKind>,
    /// Red packet status from WeChat's latest answer, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub red_packet_status: Option<RedPacketStatus>,
    /// Sender display name when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub sender_name: Option<String>,
    /// Sender WeChat username when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub sender_username: Option<String>,
    /// Red packet greeting when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub wishing: Option<String>,
    /// Server status message when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub status_message: Option<String>,
    /// Plain-text system notice returned by WeChat after claiming, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub system_message: Option<String>,
    /// Receipt totals and claim records when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub detail: Option<RedPacketDetail>,
    /// Why WeChat refused, for a `refused` outcome.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub refusal: Option<RedPacketRefusal>,
    /// Outer WeChat service code when non-zero.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub service_code: Option<i32>,
    /// Inner WeChat Pay `retcode` when non-zero.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub retcode: Option<i32>,
    /// WeChat's refusal message, in the account's language, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub error_message: Option<String>,
}
