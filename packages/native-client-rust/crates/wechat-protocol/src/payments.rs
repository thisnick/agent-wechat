//! WeChat Pay transfers: query, accept and refuse a received transfer through
//! CGI 385 `tenpay`.
//!
//! A request carries a command (84 to query, 85 to accept or refuse) and a
//! URL-encoded form, `ReqText`, signed with `WCPaySign`: the uppercase hex MD5
//! of the form, encrypted with two-key triple DES under a key fixed in the
//! official clients, written as 64 uppercase hex characters. A reply carries a
//! JSON `RetText` and, when the service refuses, a message for the user in
//! `ErrorMsg`.
//!
//! The field numbers, command values, signing and value encoding follow the
//! official Linux 4.1.13.26 client, checked against a capture of its query:
//! keys sorted, empty values left out, every byte but ASCII letters and digits
//! percent-encoded. The chat is named in `group_username` on every command, the
//! peer in a direct chat and the chatroom in a group, as the official client's
//! query does and as the iOS client the contributor of #1039 described.
use crate::{protobuf as p, wire, AccountState};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Deserializer};
use std::collections::BTreeMap;

pub(crate) const CGI: u16 = 385;
pub(crate) const PATH: &str = "/cgi-bin/micromsg-bin/tenpay";

/// The two-key triple DES key the official clients sign `tenpay` forms with.
/// It is the same in every build checked and doesn't depend on the account.
const SIGN_KEY: [u8; 16] = [
    0x3e, 0xca, 0x2f, 0x6f, 0xfa, 0x6d, 0x49, 0x52, 0xab, 0xba, 0xca, 0x5a, 0x7b, 0x06, 0x7d, 0x23,
];
const MAX_REPLY: usize = 256 * 1024;
const MAX_FORM: usize = 32 * 1024;

/// The `tenpay` commands this module sends.
#[derive(Clone, Copy)]
enum Command {
    Query = 84,
    Act = 85,
}

/// A received transfer, as its message's `<wcpayinfo>` names it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TransferRef {
    /// `<transferid>`, not `<transcationid>`.
    pub transfer_id: String,
    /// `<invalidtime>` in Unix seconds, or 0 when the message has none.
    pub invalid_time: u64,
    /// The chat the transfer is in: the peer in a direct chat, or the
    /// chatroom in a group. Sent as `group_username`.
    pub chat: String,
    /// `<attach>`, when the message has one. Sent when querying or accepting.
    pub attach: Option<String>,
}

impl TransferRef {
    /// Check the transfer can be sent: identities without spaces or control
    /// characters, and an attachment of at most 4096 bytes.
    pub fn validate(&self) -> Result<()> {
        let identity = |value: &str| {
            !value.is_empty()
                && value.len() <= 512
                && !value.chars().any(|c| c.is_control() || c.is_whitespace())
        };
        ensure!(
            identity(&self.transfer_id) && identity(&self.chat),
            "Invalid transfer"
        );
        ensure!(
            self.attach
                .as_deref()
                .is_none_or(|value| value.len() <= 4096 && !value.chars().any(char::is_control)),
            "Invalid transfer attachment"
        );
        Ok(())
    }
}

/// What to do with a received transfer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferAction {
    /// Take the money (`op=confirm`).
    Accept,
    /// Send it back to the payer (`op=refuse`).
    Refuse,
}

impl TransferAction {
    fn op(self) -> &'static str {
        match self {
            Self::Accept => "confirm",
            Self::Refuse => "refuse",
        }
    }
}

/// A transfer's status in a query reply's `trans_status`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferState {
    /// 2000: waiting for the receiver.
    Pending,
    /// 2001: accepted.
    Accepted,
    /// 2002: refused or refunded.
    Refused,
    /// 2003: not accepted in time.
    Expired,
    /// 2004: accepted, the money arrives later.
    AcceptedDelayed,
    /// 2005, which the official client saves as status 6.
    Closed,
    /// Absent or another value.
    Unknown,
}

impl TransferState {
    fn from_code(code: u32) -> Self {
        match code {
            2000 => Self::Pending,
            2001 => Self::Accepted,
            2002 => Self::Refused,
            2003 => Self::Expired,
            2004 => Self::AcceptedDelayed,
            2005 => Self::Closed,
            _ => Self::Unknown,
        }
    }

    /// The `pay_sub_type` the official client saves in `transferTable` for
    /// this status.
    pub fn pay_sub_type(self) -> i64 {
        match self {
            Self::Pending => 1,
            Self::Accepted => 3,
            Self::Refused => 4,
            Self::Expired => 2,
            Self::AcceptedDelayed => 5,
            Self::Closed => 6,
            Self::Unknown => 0,
        }
    }
}

/// What every `tenpay` reply carries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TenpayResult {
    /// The `BaseResponse` result; 0 when the service handled the request.
    pub service_code: i32,
    /// `RetText.retcode`, `"0"` when absent, as the official client reads it.
    pub retcode: String,
    /// `RetText.retmsg`.
    pub retmsg: String,
    /// `ErrorMsg`, the text the official client shows when a command fails.
    pub error_message: String,
}

impl TenpayResult {
    /// Whether the service carried out the command: the test the official
    /// client applies to an accept or refuse.
    pub fn succeeded(&self) -> bool {
        self.service_code == 0 && self.retcode == "0"
    }
}

/// Reply to a transfer query.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransferQuery {
    /// The reply's result.
    pub result: TenpayResult,
    /// The status, from `trans_status`.
    pub state: TransferState,
    /// `trans_status` as sent, or 0.
    pub status_code: u32,
    /// `modify_time`, Unix seconds, or 0.
    pub modified_at: u64,
    /// `delay_confirm_flag`, or 0.
    pub delay_confirm_flag: i32,
    /// `fee` in the smallest unit of `fee_type`, or 0.
    pub fee: i64,
    /// `fee_type`, such as `CNY`.
    pub fee_type: String,
}

impl TransferQuery {
    /// Whether the reply describes the transfer: a service result of 0 and a
    /// `retcode` the official client accepts for a query.
    pub fn succeeded(&self) -> bool {
        self.result.service_code == 0
            && matches!(
                self.result.retcode.as_str(),
                "0" | "" | "100003" | "100004" | "100005"
            )
    }
}

/// Reply to an accept or refuse.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransferActionReply {
    /// The reply's result.
    pub result: TenpayResult,
    /// `not_in_group_msg`: after accepting a group transfer the payer has
    /// left, the notice the official client adds to the chat.
    pub not_in_group_notice: String,
}

/// Percent-encode every byte but ASCII letters and digits, as the official
/// client does (`_` becomes `%5F`). The signature covers this encoded form.
pub(crate) fn encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn upper_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02X}")).collect()
}

/// The `WCPaySign` of an encoded form.
fn sign(form: &str) -> Result<String> {
    let digest = upper_hex(&crate::crypto::md5_array(form.as_bytes()));
    Ok(upper_hex(&crate::crypto::tdes_ede2_ecb_encrypt_no_pad(
        &SIGN_KEY,
        digest.as_bytes(),
    )?))
}

/// Sort the pairs, leave out empty values, encode and sign.
fn signed_form(pairs: BTreeMap<&str, &str>) -> Result<String> {
    let form = pairs
        .into_iter()
        .filter(|(_, value)| !value.is_empty())
        .map(|(key, value)| format!("{key}={}", encode(value)))
        .collect::<Vec<_>>()
        .join("&");
    ensure!(form.len() <= MAX_FORM, "Transfer form too large");
    let signature = sign(&form)?;
    Ok(format!("{form}&WCPaySign={signature}"))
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

fn deadline(transfer: &TransferRef) -> String {
    match transfer.invalid_time {
        0 => String::new(),
        time => time.to_string(),
    }
}

/// Build a query (command 84) for a received transfer.
pub(crate) fn query_request(state: &AccountState, transfer: &TransferRef) -> Result<Vec<u8>> {
    transfer.validate()?;
    let invalid_time = deadline(transfer);
    let form = signed_form(BTreeMap::from([
        ("trans_id", transfer.transfer_id.as_str()),
        ("invalid_time", invalid_time.as_str()),
        ("group_username", transfer.chat.as_str()),
        ("transfer_attach", transfer.attach.as_deref().unwrap_or("")),
    ]))?;
    request(state, Command::Query, &form)
}

/// Build an accept or refuse (command 85). A refuse doesn't send the
/// attachment.
pub(crate) fn action_request(
    state: &AccountState,
    transfer: &TransferRef,
    action: TransferAction,
) -> Result<Vec<u8>> {
    transfer.validate()?;
    let invalid_time = deadline(transfer);
    let attach = match action {
        TransferAction::Accept => transfer.attach.as_deref().unwrap_or(""),
        TransferAction::Refuse => "",
    };
    let form = signed_form(BTreeMap::from([
        ("trans_id", transfer.transfer_id.as_str()),
        ("invalid_time", invalid_time.as_str()),
        ("group_username", transfer.chat.as_str()),
        ("transfer_attach", attach),
        ("username", state.own_username.as_str()),
        ("op", action.op()),
    ]))?;
    request(state, Command::Act, &form)
}

/// A JSON string or integer, read as text, as `retcode` arrives either way.
fn text<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Text {
        String(String),
        Integer(i64),
    }
    Ok(
        Option::<Text>::deserialize(deserializer)?.map(|value| match value {
            Text::String(text) => text,
            Text::Integer(number) => number.to_string(),
        }),
    )
}

#[derive(Default, Deserialize)]
struct RetText {
    #[serde(default, deserialize_with = "text")]
    retcode: Option<String>,
    #[serde(default)]
    retmsg: Option<String>,
    #[serde(default)]
    trans_status: Option<u32>,
    #[serde(default)]
    modify_time: Option<u64>,
    #[serde(default)]
    delay_confirm_flag: Option<i32>,
    #[serde(default)]
    fee: Option<i64>,
    #[serde(default)]
    fee_type: Option<String>,
    #[serde(default)]
    not_in_group_msg: Option<String>,
}

/// Read the result, `RetText` and `ErrorMsg`. A reply that can't be read is an
/// error, never an empty success.
fn decode(raw: &[u8]) -> Result<(TenpayResult, RetText)> {
    ensure!(raw.len() <= MAX_REPLY, "Transfer reply too large");
    let fields = p::decode(raw)?;
    let service_code = p::base_code(&fields)?;
    let text = match p::optional_data(&fields, 2)? {
        Some(buffer) => p::unbuffer(buffer).context("Invalid transfer reply text")?,
        None => Vec::new(),
    };
    let ret: RetText = if text.is_empty() {
        RetText::default()
    } else {
        serde_json::from_slice(&text).context("Invalid transfer reply text")?
    };
    let error_message = match p::optional_data(&fields, 7)? {
        Some(bytes) => String::from_utf8(bytes.to_vec()).context("Invalid transfer error text")?,
        None => String::new(),
    };
    if service_code == 0 && text.is_empty() {
        bail!("Transfer reply has no text");
    }
    let result = TenpayResult {
        service_code,
        retcode: ret.retcode.clone().unwrap_or_else(|| "0".into()),
        retmsg: ret.retmsg.clone().unwrap_or_default(),
        error_message,
    };
    Ok((result, ret))
}

pub(crate) fn decode_query_response(raw: &[u8]) -> Result<TransferQuery> {
    let (result, ret) = decode(raw)?;
    let status_code = ret.trans_status.unwrap_or(0);
    Ok(TransferQuery {
        result,
        state: TransferState::from_code(status_code),
        status_code,
        modified_at: ret.modify_time.unwrap_or(0),
        delay_confirm_flag: ret.delay_confirm_flag.unwrap_or(0),
        fee: ret.fee.unwrap_or(0),
        fee_type: ret.fee_type.unwrap_or_default(),
    })
}

pub(crate) fn decode_action_response(raw: &[u8]) -> Result<TransferActionReply> {
    let (result, ret) = decode(raw)?;
    Ok(TransferActionReply {
        result,
        not_in_group_notice: ret.not_in_group_msg.unwrap_or_default(),
    })
}

#[cfg(test)]
#[path = "payments_tests.rs"]
mod tests;
