//! WeChat Pay red packets (HongBao): inspect cover (`receivewxhb`), open
//! (`openwxhb`) and query receipt details (`qrydetailwxhb`).
//!
//! Each request sends an unsigned URL-encoded form in `HongBaoReq.reqText`
//! (sorted ascending ASCII keys, empty values omitted, every byte except ASCII
//! letters and digits percent-encoded, no `WCPaySign`) over the ordinary
//! authenticated short-link path. Replies return UTF-8 JSON inside
//! `HongBaoResp.RetText`.
//!
//! The CGI numbers, paths, command values, form keys and reply fields follow
//! the official Linux 4.1.13.26 client. Live server acceptance on Linux has not
//! been verified in this repository.
use crate::{payments::encode, protobuf as p, wire, AccountState};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;

pub(crate) const RECEIVE_CGI: u16 = 1581;
pub(crate) const RECEIVE_PATH: &str = "/cgi-bin/mmpay-bin/receivewxhb";
pub(crate) const OPEN_CGI: u16 = 1685;
pub(crate) const OPEN_PATH: &str = "/cgi-bin/mmpay-bin/openwxhb";
pub(crate) const DETAIL_CGI: u16 = 1585;
pub(crate) const DETAIL_PATH: &str = "/cgi-bin/mmpay-bin/qrydetailwxhb";

/// The default page size official Linux sends for `qrydetailwxhb`.
pub const DEFAULT_DETAIL_LIMIT: u32 = 11;
/// The largest detail page size accepted by [`RedPacketDetailRequest::validate`].
pub const MAX_DETAIL_LIMIT: u32 = 50;

const MAX_REPLY: usize = 512 * 1024;
const MAX_FORM: usize = 32 * 1024;

#[derive(Clone, Copy)]
enum Command {
    Receive = 3,
    Open = 4,
    Detail = 5,
}

/// An eligible ordinary red packet, as its `49/2001` (`sceneid=1002`) message
/// names it in `<wcpayinfo><nativeurl>`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RedPacketRef {
    /// Query parameter `sendid` from `<nativeurl>`.
    pub send_id: String,
    /// Query parameter `channelid` from `<nativeurl>`.
    pub channel_id: String,
    /// Full `<wcpayinfo><nativeurl>` string.
    pub native_url: String,
    /// Conversation username: the peer in a direct chat or `@chatroom` in a group.
    pub chat: String,
}

impl RedPacketRef {
    /// Whether this red packet belongs to an ordinary group chat (`@chatroom`).
    pub fn is_group(&self) -> bool {
        self.chat.ends_with("@chatroom")
    }

    /// Check that all required identifiers are bounded and free of control or
    /// whitespace characters, and that the conversation is an ordinary 1:1 or
    /// `@chatroom` chat.
    pub fn validate(&self) -> Result<()> {
        let token = |value: &str, max: usize| {
            !value.is_empty()
                && value.len() <= max
                && !value.chars().any(|c| c.is_control() || c.is_whitespace())
        };
        let ordinary_chat = token(&self.chat, 512)
            && !self.chat.ends_with("@im.chatroom")
            && !self.chat.starts_with("gh_")
            && (self.chat.ends_with("@chatroom") || !self.chat.contains('@'));
        ensure!(
            token(&self.send_id, 512)
                && token(&self.channel_id, 128)
                && token(&self.native_url, 4096)
                && ordinary_chat,
            "Invalid red packet"
        );
        Ok(())
    }
}

/// Parameters for opening a red packet (`openwxhb`, CGI 1685).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RedPacketOpenRequest {
    /// Target red packet from the message XML.
    pub red_packet: RedPacketRef,
    /// `timingIdentifier` returned by the preceding `receivewxhb` call.
    pub timing_identifier: String,
    /// Self display name, omitted from the form when empty or `None`.
    pub nickname: Option<String>,
}

impl RedPacketOpenRequest {
    /// Check the open parameters before sending.
    pub fn validate(&self) -> Result<()> {
        self.red_packet.validate()?;
        ensure!(
            !self.timing_identifier.is_empty()
                && self.timing_identifier.len() <= 1024
                && !self
                    .timing_identifier
                    .chars()
                    .any(|c| c.is_control() || c.is_whitespace()),
            "Invalid red packet timing identifier"
        );
        ensure!(
            self.nickname
                .as_deref()
                .is_none_or(|value| value.len() <= 512 && !value.chars().any(char::is_control)),
            "Invalid red packet nickname"
        );
        Ok(())
    }
}

/// Pagination cursor for loading more claim records from `qrydetailwxhb`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RedPacketDetailPage {
    /// Record offset to continue from.
    pub offset: u32,
    /// Server timestamp of the last seen record, sent as `befortTimestamp`.
    pub before_timestamp: String,
}

/// Parameters for querying red packet receipt details (`qrydetailwxhb`, CGI 1585).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RedPacketDetailRequest {
    /// Target red packet from the message XML.
    pub red_packet: RedPacketRef,
    /// Maximum number of claim records requested (`1..=50`; official default is 11).
    pub limit: u32,
    /// Optional pagination cursor (`QueryHBDetailByOffset`).
    pub page: Option<RedPacketDetailPage>,
}

impl RedPacketDetailRequest {
    /// Check the detail query parameters before sending.
    pub fn validate(&self) -> Result<()> {
        self.red_packet.validate()?;
        ensure!(
            (1..=MAX_DETAIL_LIMIT).contains(&self.limit),
            "Invalid red packet detail limit"
        );
        if let Some(page) = &self.page {
            ensure!(
                !page.before_timestamp.is_empty()
                    && page.before_timestamp.len() <= 64
                    && !page
                        .before_timestamp
                        .chars()
                        .any(|c| c.is_control() || c.is_whitespace()),
                "Invalid red packet pagination timestamp"
            );
        }
        Ok(())
    }
}

/// Service and JSON return status carried by every HongBao reply.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HongBaoResult {
    /// Outer `BaseResponse` result; `0` when the service handled the request.
    pub service_code: i32,
    /// Inner `RetText.retcode`; `0` when absent, as the official client reads it.
    pub retcode: i32,
    /// Inner `RetText.retmsg`, shown when the service refuses.
    pub retmsg: String,
}

impl HongBaoResult {
    /// Whether the outer service response and inner JSON both succeeded.
    pub fn succeeded(&self) -> bool {
        self.service_code == 0 && self.retcode == 0
    }
}

/// Common fields parsed from `RetText` across `receivewxhb`, `openwxhb` and
/// `qrydetailwxhb`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedPacketBase {
    /// Outer and inner return status.
    pub result: HongBaoResult,
    /// Red packet `sendId`.
    pub send_id: String,
    /// Sender's greeting (`wishing`).
    pub wishing: String,
    /// Whether the signed-in account sent this red packet (`isSender != 0`).
    pub is_sender: bool,
    /// Sender WeChat username (`sendUserName`).
    pub sender_username: String,
    /// Account's receive status (`receiveStatus`, default `1` when omitted).
    pub receive_status: i32,
    /// Server red packet status (`hbStatus`, default `0`).
    pub hb_status: i32,
    /// Localized status line returned by WeChat (`statusMess`).
    pub status_message: String,
    /// Red packet kind (`hbType`: `0` direct, `1` group lucky draw, `3` exclusive).
    pub hb_type: i32,
    /// Optional attached sticker MD5 (`expressionMd5`).
    pub expression_md5: String,
}

/// Reply to `receivewxhb` (CGI 1581).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedPacketReceiveReply {
    /// Common red packet status fields.
    pub base: RedPacketBase,
    /// Sender display name (`sendNick`).
    pub sender_nickname: String,
    /// Sender avatar URL (`sendHeadImg`).
    pub sender_avatar_url: String,
    /// Additional cover note (`externMess`).
    pub extra_message: String,
    /// Server token passed to `openwxhb` (`timingIdentifier`).
    pub timing_identifier: String,
}

impl RedPacketReceiveReply {
    /// Whether the official client skips the cover screen and loads receipt
    /// details directly (`qrydetailwxhb`).
    pub fn skips_cover(&self) -> bool {
        match self.base.hb_type {
            0 => self.base.receive_status == 2 || self.base.is_sender,
            1 => self.base.receive_status == 2,
            3 => self.base.receive_status >= 2,
            _ => self.base.receive_status == 2,
        }
    }

    /// Whether the official client enables the Open button and has a
    /// `timingIdentifier` to submit to `openwxhb`.
    pub fn can_open(&self) -> bool {
        self.base.result.succeeded()
            && self.base.receive_status == 0
            && matches!(self.base.hb_status, 2 | 3)
            && (self.base.hb_type != 0 || !self.base.is_sender)
            && !self.timing_identifier.is_empty()
    }
}

/// One recipient's claim record from `openwxhb` or `qrydetailwxhb`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedPacketClaimRecord {
    /// Recipient display name (`receiveName`).
    pub receive_name: String,
    /// Recipient avatar URL (`receiveHeadImg`).
    pub receive_avatar_url: String,
    /// Claimed amount in fen/cents (`receiveAmount`).
    pub amount: i64,
    /// Claim timestamp string returned by WeChat (`receiveTime`).
    pub receive_time: String,
    /// Optional answer text (`answer`).
    pub answer: String,
    /// Claim record ID (`receiveId`).
    pub receive_id: String,
    /// Claim record state (`state`).
    pub state: i32,
    /// Claim recipient open ID (`receiveOpenId`).
    pub receive_open_id: String,
    /// Recipient WeChat username (`userName`).
    pub username: String,
    /// Optional server badge text such as luckiest draw (`gameTips`).
    pub game_tips: String,
}

/// Real-name verification guidance returned by `openwxhb` (`real_name_info`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedPacketRealNameInfo {
    /// `1` when real-name registration is missing, `2` when an ID upload guide is returned.
    pub guide_flag: i32,
    /// Server-supplied real-name message (`guide_wording`).
    pub guide_wording: String,
    /// Left button wording (`left_button_wording`).
    pub left_button_wording: String,
    /// Right button wording (`right_button_wording`).
    pub right_button_wording: String,
    /// Optional ID upload URL (`upload_credit_url`).
    pub upload_credit_url: String,
}

/// Risk-control or intercept dialog returned by `openwxhb` (`intercept_win`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedPacketIntercept {
    /// Non-zero when WeChat intercepted the claim (`win_type`).
    pub win_type: i32,
    /// Server-supplied explanation (`wording`).
    pub wording: String,
}

/// Phone handoff / jump reminder returned by `openwxhb` (`jumpRemind`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedPacketJumpRemind {
    /// Server jump type (`jump_type`).
    pub jump_type: i32,
    /// Whether the official client pops up a dialog (`is_pop_up_windows`).
    pub is_pop_up_windows: bool,
    /// Dialog title (`title`).
    pub title: String,
    /// Server-supplied message (`wording`).
    pub wording: String,
}

/// Receipt detail fields shared by `openwxhb` and `qrydetailwxhb`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedPacketDetailData {
    /// Amount received by the signed-in account, in fen/cents (`amount`).
    pub amount: i64,
    /// Number of packets claimed so far (`recNum`).
    pub received_count: i32,
    /// Total amount claimed so far, in fen/cents (`recAmount`).
    pub received_amount: i64,
    /// Total number of packets (`totalNum`).
    pub total_count: i32,
    /// Total red packet amount, in fen/cents (`totalAmount`).
    pub total_amount: i64,
    /// Whether the sender/receiver wrote an answer (`hasWriteAnswer`).
    pub has_write_answer: bool,
    /// Receiver's own claim ID (`receiveId`).
    pub receive_id: String,
    /// Summary heading returned by WeChat (`headTitle`).
    pub head_title: String,
    /// Deposit wording such as Balance note (`changeWording`).
    pub change_wording: String,
    /// Sender display name when present (`sendNick`).
    pub sender_nickname: String,
    /// Sender avatar URL when present (`sendHeadImg`).
    pub sender_avatar_url: String,
    /// Claim records (`record[]`).
    pub records: Vec<RedPacketClaimRecord>,
}

/// Reply to `openwxhb` (CGI 1685).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedPacketOpenReply {
    /// Common red packet status fields.
    pub base: RedPacketBase,
    /// Claim totals and records returned directly by `openwxhb`.
    pub detail: RedPacketDetailData,
    /// Conversation username returned by WeChat (`sessionUserName`).
    pub session_username: String,
    /// Local system notice content (`SystemMsgContext`) returned on claim.
    pub system_message: String,
    /// Real-name verification guidance when present (`real_name_info`).
    pub real_name_info: Option<RedPacketRealNameInfo>,
    /// Risk-control / intercept dialog when present (`intercept_win`).
    pub intercept: Option<RedPacketIntercept>,
    /// Phone jump reminder when present (`jumpRemind`).
    pub jump_remind: Option<RedPacketJumpRemind>,
}

/// Reply to `qrydetailwxhb` (CGI 1585).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedPacketDetailReply {
    /// Common red packet status fields.
    pub base: RedPacketBase,
    /// Claim totals and records for the requested page.
    pub detail: RedPacketDetailData,
}

fn unsigned_form(pairs: BTreeMap<&str, &str>) -> Result<String> {
    let form = pairs
        .into_iter()
        .filter(|(key, value)| !key.is_empty() && !value.is_empty())
        .map(|(key, value)| format!("{key}={}", encode(value)))
        .collect::<Vec<_>>()
        .join("&");
    ensure!(form.len() <= MAX_FORM, "Red packet form too large");
    Ok(form)
}

fn request(state: &AccountState, command: Command, form: &str) -> Result<Vec<u8>> {
    state.validate()?;
    p::message(&[
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::uint(2, command as u64),
        p::uint(3, 1),
        p::bytes(4, &p::buffer(form.as_bytes())),
    ])
}

/// Build a `receivewxhb` (`cgiCmd = 3`) request matching official Linux 4.1.13.26.
pub(crate) fn receive_request(state: &AccountState, rp: &RedPacketRef) -> Result<Vec<u8>> {
    rp.validate()?;
    let group = rp.is_group();
    let mut pairs = BTreeMap::from([
        ("agreeDuty", "0"),
        ("channelId", rp.channel_id.as_str()),
        ("inWay", if group { "0" } else { "1" }),
        ("msgType", "1"),
        ("nativeUrl", rp.native_url.as_str()),
        ("sendId", rp.send_id.as_str()),
        ("sessionUserName", rp.chat.as_str()),
    ]);
    if group {
        pairs.insert("group_name", rp.chat.as_str());
    }
    let form = unsigned_form(pairs)?;
    request(state, Command::Receive, &form)
}

/// Build an `openwxhb` (`cgiCmd = 4`) request matching official Linux 4.1.13.26.
pub(crate) fn open_request(state: &AccountState, req: &RedPacketOpenRequest) -> Result<Vec<u8>> {
    req.validate()?;
    let mut pairs = BTreeMap::from([
        ("channelId", req.red_packet.channel_id.as_str()),
        ("msgType", "1"),
        ("nativeUrl", req.red_packet.native_url.as_str()),
        ("sendId", req.red_packet.send_id.as_str()),
        ("sessionUserName", req.red_packet.chat.as_str()),
        ("timingIdentifier", req.timing_identifier.as_str()),
    ]);
    if let Some(nickname) = req.nickname.as_deref().filter(|value| !value.is_empty()) {
        pairs.insert("nickName", nickname);
    }
    let form = unsigned_form(pairs)?;
    request(state, Command::Open, &form)
}

/// Build a `qrydetailwxhb` (`cgiCmd = 5`) request matching official Linux 4.1.13.26.
pub(crate) fn detail_request(
    state: &AccountState,
    req: &RedPacketDetailRequest,
) -> Result<Vec<u8>> {
    req.validate()?;
    let limit = req.limit.to_string();
    let offset = req.page.as_ref().map(|page| page.offset.to_string());
    let mut pairs = BTreeMap::from([
        ("limit", limit.as_str()),
        ("msgType", "1"),
        ("nativeUrl", req.red_packet.native_url.as_str()),
        ("sendId", req.red_packet.send_id.as_str()),
    ]);
    if let Some(page) = &req.page {
        // `befortTimestamp` is the literal spelling WeChat's server expects.
        pairs.insert("befortTimestamp", page.before_timestamp.as_str());
        pairs.insert("offset", offset.as_deref().unwrap_or("0"));
    } else {
        pairs.insert("channelId", req.red_packet.channel_id.as_str());
    }
    let form = unsigned_form(pairs)?;
    request(state, Command::Detail, &form)
}

fn opt_i32<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<i32>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Flex {
        Int(i64),
        Bool(bool),
        Str(String),
    }
    let Some(value) = Option::<Flex>::deserialize(deserializer)? else {
        return Ok(None);
    };
    match value {
        Flex::Int(n) => i32::try_from(n).map(Some).map_err(serde::de::Error::custom),
        Flex::Bool(b) => Ok(Some(i32::from(b))),
        Flex::Str(s) if s.trim().is_empty() => Ok(None),
        Flex::Str(s) => s
            .trim()
            .parse::<i32>()
            .map(Some)
            .map_err(serde::de::Error::custom),
    }
}

fn opt_i64<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<i64>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Flex {
        Int(i64),
        Str(String),
    }
    let Some(value) = Option::<Flex>::deserialize(deserializer)? else {
        return Ok(None);
    };
    match value {
        Flex::Int(n) => Ok(Some(n)),
        Flex::Str(s) if s.trim().is_empty() => Ok(None),
        Flex::Str(s) => s
            .trim()
            .parse::<i64>()
            .map(Some)
            .map_err(serde::de::Error::custom),
    }
}

fn opt_string<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Flex {
        Str(String),
        Int(i64),
    }
    Ok(
        Option::<Flex>::deserialize(deserializer)?.map(|value| match value {
            Flex::Str(s) => s,
            Flex::Int(n) => n.to_string(),
        }),
    )
}

fn opt_bool<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<bool>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Flex {
        Bool(bool),
        Int(i64),
        Str(String),
    }
    let Some(value) = Option::<Flex>::deserialize(deserializer)? else {
        return Ok(None);
    };
    match value {
        Flex::Bool(b) => Ok(Some(b)),
        Flex::Int(n) => Ok(Some(n != 0)),
        Flex::Str(s) => match s.trim().to_ascii_lowercase().as_str() {
            "" | "0" | "false" => Ok(Some(false)),
            "1" | "true" => Ok(Some(true)),
            other => other
                .parse::<i64>()
                .map(|n| Some(n != 0))
                .map_err(serde::de::Error::custom),
        },
    }
}

#[derive(Default, Deserialize)]
struct WireClaimRecord {
    #[serde(default, rename = "receiveName")]
    receive_name: Option<String>,
    #[serde(default, rename = "receiveHeadImg")]
    receive_head_img: Option<String>,
    #[serde(default, rename = "receiveAmount", deserialize_with = "opt_i64")]
    receive_amount: Option<i64>,
    #[serde(default, rename = "receiveTime", deserialize_with = "opt_string")]
    receive_time: Option<String>,
    #[serde(default)]
    answer: Option<String>,
    #[serde(default, rename = "receiveId", deserialize_with = "opt_string")]
    receive_id: Option<String>,
    #[serde(default, deserialize_with = "opt_i32")]
    state: Option<i32>,
    #[serde(default, rename = "receiveOpenId")]
    receive_open_id: Option<String>,
    #[serde(default, rename = "userName")]
    user_name: Option<String>,
    #[serde(default, rename = "gameTips")]
    game_tips: Option<String>,
}

#[derive(Default, Deserialize)]
struct WireRealNameInfo {
    #[serde(default, deserialize_with = "opt_i32")]
    guide_flag: Option<i32>,
    #[serde(default)]
    guide_wording: Option<String>,
    #[serde(default)]
    left_button_wording: Option<String>,
    #[serde(default)]
    right_button_wording: Option<String>,
    #[serde(default)]
    upload_credit_url: Option<String>,
}

#[derive(Default, Deserialize)]
struct WireIntercept {
    #[serde(default, deserialize_with = "opt_i32")]
    win_type: Option<i32>,
    #[serde(default)]
    wording: Option<String>,
}

#[derive(Default, Deserialize)]
struct WireJumpRemind {
    #[serde(default, deserialize_with = "opt_i32")]
    jump_type: Option<i32>,
    #[serde(default, deserialize_with = "opt_bool")]
    is_pop_up_windows: Option<bool>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    wording: Option<String>,
}

#[derive(Default, Deserialize)]
struct WireRetText {
    #[serde(default, deserialize_with = "opt_i32")]
    retcode: Option<i32>,
    #[serde(default)]
    retmsg: Option<String>,
    #[serde(default, rename = "sendId")]
    send_id: Option<String>,
    #[serde(default)]
    wishing: Option<String>,
    #[serde(default, rename = "isSender", deserialize_with = "opt_i32")]
    is_sender: Option<i32>,
    #[serde(default, rename = "sendUserName")]
    send_user_name: Option<String>,
    #[serde(default, rename = "receiveStatus", deserialize_with = "opt_i32")]
    receive_status: Option<i32>,
    #[serde(default, rename = "hbStatus", deserialize_with = "opt_i32")]
    hb_status: Option<i32>,
    #[serde(default, rename = "statusMess")]
    status_mess: Option<String>,
    #[serde(default, rename = "hbType", deserialize_with = "opt_i32")]
    hb_type: Option<i32>,
    #[serde(default, rename = "expressionMd5")]
    expression_md5: Option<String>,
    #[serde(default, rename = "sendNick")]
    send_nick: Option<String>,
    #[serde(default, rename = "sendHeadImg")]
    send_head_img: Option<String>,
    #[serde(default, rename = "externMess")]
    extern_mess: Option<String>,
    #[serde(default, rename = "timingIdentifier")]
    timing_identifier: Option<String>,
    #[serde(default, deserialize_with = "opt_i64")]
    amount: Option<i64>,
    #[serde(default, rename = "recNum", deserialize_with = "opt_i32")]
    rec_num: Option<i32>,
    #[serde(default, rename = "recAmount", deserialize_with = "opt_i64")]
    rec_amount: Option<i64>,
    #[serde(default, rename = "totalNum", deserialize_with = "opt_i32")]
    total_num: Option<i32>,
    #[serde(default, rename = "totalAmount", deserialize_with = "opt_i64")]
    total_amount: Option<i64>,
    #[serde(default, rename = "hasWriteAnswer", deserialize_with = "opt_bool")]
    has_write_answer: Option<bool>,
    #[serde(default, rename = "receiveId", deserialize_with = "opt_string")]
    receive_id: Option<String>,
    #[serde(default, rename = "headTitle")]
    head_title: Option<String>,
    #[serde(default, rename = "changeWording")]
    change_wording: Option<String>,
    #[serde(default, rename = "sessionUserName")]
    session_user_name: Option<String>,
    #[serde(default, rename = "SystemMsgContext")]
    system_msg_context: Option<String>,
    #[serde(default)]
    record: Option<Vec<WireClaimRecord>>,
    #[serde(default)]
    real_name_info: Option<WireRealNameInfo>,
    #[serde(default)]
    intercept_win: Option<WireIntercept>,
    #[serde(default, rename = "jumpRemind")]
    jump_remind: Option<WireJumpRemind>,
}

fn decode(raw: &[u8]) -> Result<(RedPacketBase, WireRetText)> {
    ensure!(raw.len() <= MAX_REPLY, "Red packet reply too large");
    let fields = p::decode(raw)?;
    let service_code = p::base_code(&fields)?;
    let text = match p::optional_data(&fields, 2)? {
        Some(buffer) => p::unbuffer(buffer).context("Invalid red packet reply text")?,
        None => Vec::new(),
    };
    let ret: WireRetText = if text.is_empty() {
        WireRetText::default()
    } else {
        serde_json::from_slice(&text).context("Invalid red packet reply text")?
    };
    if service_code == 0 && text.is_empty() {
        bail!("Red packet reply has no text");
    }
    let base = RedPacketBase {
        result: HongBaoResult {
            service_code,
            retcode: ret.retcode.unwrap_or(0),
            retmsg: ret.retmsg.clone().unwrap_or_default(),
        },
        send_id: ret.send_id.clone().unwrap_or_default(),
        wishing: ret.wishing.clone().unwrap_or_default(),
        is_sender: ret.is_sender.unwrap_or(0) != 0,
        sender_username: ret.send_user_name.clone().unwrap_or_default(),
        receive_status: ret.receive_status.unwrap_or(1),
        hb_status: ret.hb_status.unwrap_or(0),
        status_message: ret.status_mess.clone().unwrap_or_default(),
        hb_type: ret.hb_type.unwrap_or(0),
        expression_md5: ret.expression_md5.clone().unwrap_or_default(),
    };
    Ok((base, ret))
}

fn detail_from_wire(ret: &mut WireRetText) -> RedPacketDetailData {
    let records = ret
        .record
        .take()
        .unwrap_or_default()
        .into_iter()
        .map(|item| RedPacketClaimRecord {
            receive_name: item.receive_name.unwrap_or_default(),
            receive_avatar_url: item.receive_head_img.unwrap_or_default(),
            amount: item.receive_amount.unwrap_or(0),
            receive_time: item.receive_time.unwrap_or_default(),
            answer: item.answer.unwrap_or_default(),
            receive_id: item.receive_id.unwrap_or_default(),
            state: item.state.unwrap_or(0),
            receive_open_id: item.receive_open_id.unwrap_or_default(),
            username: item.user_name.unwrap_or_default(),
            game_tips: item.game_tips.unwrap_or_default(),
        })
        .collect();
    RedPacketDetailData {
        amount: ret.amount.unwrap_or(0),
        received_count: ret.rec_num.unwrap_or(0),
        received_amount: ret.rec_amount.unwrap_or(0),
        total_count: ret.total_num.unwrap_or(0),
        total_amount: ret.total_amount.unwrap_or(0),
        has_write_answer: ret.has_write_answer.unwrap_or(false),
        receive_id: ret.receive_id.take().unwrap_or_default(),
        head_title: ret.head_title.take().unwrap_or_default(),
        change_wording: ret.change_wording.take().unwrap_or_default(),
        sender_nickname: ret.send_nick.take().unwrap_or_default(),
        sender_avatar_url: ret.send_head_img.take().unwrap_or_default(),
        records,
    }
}

pub(crate) fn decode_receive_response(raw: &[u8]) -> Result<RedPacketReceiveReply> {
    let (base, ret) = decode(raw)?;
    Ok(RedPacketReceiveReply {
        base,
        sender_nickname: ret.send_nick.unwrap_or_default(),
        sender_avatar_url: ret.send_head_img.unwrap_or_default(),
        extra_message: ret.extern_mess.unwrap_or_default(),
        timing_identifier: ret.timing_identifier.unwrap_or_default(),
    })
}

pub(crate) fn decode_open_response(raw: &[u8]) -> Result<RedPacketOpenReply> {
    let (base, mut ret) = decode(raw)?;
    let detail = detail_from_wire(&mut ret);
    let real_name_info = ret.real_name_info.map(|info| RedPacketRealNameInfo {
        guide_flag: info.guide_flag.unwrap_or(0),
        guide_wording: info.guide_wording.unwrap_or_default(),
        left_button_wording: info.left_button_wording.unwrap_or_default(),
        right_button_wording: info.right_button_wording.unwrap_or_default(),
        upload_credit_url: info.upload_credit_url.unwrap_or_default(),
    });
    let intercept = ret.intercept_win.map(|win| RedPacketIntercept {
        win_type: win.win_type.unwrap_or(0),
        wording: win.wording.unwrap_or_default(),
    });
    let jump_remind = ret.jump_remind.map(|jump| RedPacketJumpRemind {
        jump_type: jump.jump_type.unwrap_or(0),
        is_pop_up_windows: jump.is_pop_up_windows.unwrap_or(false),
        title: jump.title.unwrap_or_default(),
        wording: jump.wording.unwrap_or_default(),
    });
    Ok(RedPacketOpenReply {
        base,
        detail,
        session_username: ret.session_user_name.unwrap_or_default(),
        system_message: ret.system_msg_context.unwrap_or_default(),
        real_name_info,
        intercept,
        jump_remind,
    })
}

pub(crate) fn decode_detail_response(raw: &[u8]) -> Result<RedPacketDetailReply> {
    let (base, mut ret) = decode(raw)?;
    let detail = detail_from_wire(&mut ret);
    Ok(RedPacketDetailReply { base, detail })
}

#[cfg(test)]
#[path = "red_packets_tests.rs"]
mod tests;
