//! Message reminders, batch recall, force-push alerts, and mass-send codecs.

use crate::client::AccountState;
use crate::crypto::md5;
use crate::errors::{Service, ServiceRejected};
use crate::protobuf as p;
use crate::{wire, MAX_MESSAGE_BYTES};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

/// CGI number for `setmsgremind` (525).
pub const SET_MSG_REMIND_CGI: u16 = 525;
/// Short-link path for `setmsgremind`.
pub const SET_MSG_REMIND_PATH: &str = "/cgi-bin/micromsg-bin/setmsgremind";
/// CGI number for `getremind` (866).
pub const GET_REMIND_CGI: u16 = 866;
/// Short-link path for `getremind`.
pub const GET_REMIND_PATH: &str = "/cgi-bin/micromsg-bin/getremind";
/// CGI number for `clearremind` (7295).
pub const CLEAR_REMIND_CGI: u16 = 7295;
/// Short-link path for `clearremind`.
pub const CLEAR_REMIND_PATH: &str = "/cgi-bin/micromsg-bin/clearremind";
/// CGI number for `batchrevokemsg` (24609).
pub const BATCH_REVOKE_MSG_CGI: u16 = 24609;
/// Short-link path for `batchrevokemsg`.
pub const BATCH_REVOKE_MSG_PATH: &str = "/cgi-bin/micromsg-bin/batchrevokemsg";
/// CGI number for `masssend` (193).
pub const MASS_SEND_CGI: u16 = 193;
/// Short-link path for `masssend`.
pub const MASS_SEND_PATH: &str = "/cgi-bin/micromsg-bin/masssend";
/// CGI number for `getforcepush` (691).
pub const GET_FORCE_PUSH_CGI: u16 = 691;
/// Short-link path for `getforcepush`.
pub const GET_FORCE_PUSH_PATH: &str = "/cgi-bin/micromsg-bin/getforcepush";
/// CGI number for `oplog` (681).
pub const OPLOG_CGI: u16 = 681;
/// Short-link path for `oplog`.
pub const OPLOG_PATH: &str = "/cgi-bin/micromsg-bin/oplog";
/// Oplog command ID for adding a force-push alert.
pub const ADD_FORCE_PUSH_CMD_ID: u32 = 213;
/// Oplog command ID for removing a force-push alert.
pub const DEL_FORCE_PUSH_CMD_ID: u32 = 214;
/// Maximum payload chunk bytes per `masssend` RPC (32 KiB).
pub const MASS_SEND_CHUNK_BYTES: usize = 32 * 1024;

#[cfg(test)]
#[path = "chat_enhancements_tests.rs"]
mod tests;

/// Parameters for creating a message reminder (`setmsgremind`, CGI 525).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetMsgRemindRequest {
    /// Caller-supplied stable reminder ID.
    pub remind_id: String,
    /// Conversation username where the message lives.
    pub chat_name: String,
    /// Reminder title.
    pub title: String,
    /// Reminder description.
    pub desc: String,
    /// Target trigger time in Unix seconds.
    pub trigger_time: u32,
    /// Associated server message ID (`NewMsgId`).
    pub new_msg_id: u64,
}

/// One scheduled message reminder returned by `getremind` (CGI 866).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MsgRemindItem {
    /// Server or client reminder ID.
    pub remind_id: String,
    /// Scheduled trigger timestamp in Unix seconds.
    pub trigger_time: u32,
    /// Reminder title text.
    pub title: String,
    /// Reminder description text.
    pub desc: String,
    /// Conversation username.
    pub chat_name: String,
    /// Associated server message ID (`NewMsgId`).
    pub new_msg_id: u64,
}

/// One active force-push alert entry returned by `getforcepush` (CGI 691).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ForcePushItem {
    /// Unique force-push identifier.
    pub force_push_id: String,
    /// Creation timestamp in Unix seconds.
    pub create_time: u32,
    /// Expiration timestamp in Unix seconds.
    pub expired_time: u32,
    /// Alert description wording.
    pub desc: String,
    /// Avatar or icon URL.
    pub user_icon: String,
    /// Target contact username.
    pub username: String,
    /// Optional extension metadata string.
    pub extinfo: String,
}

/// Parameters for one `masssend` (CGI 193) upload chunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MassSendChunkRequest {
    /// Semicolon-delimited recipient list.
    pub recipients: Vec<String>,
    /// Caller-supplied client message identifier.
    pub client_id: String,
    /// Message type (`1` text, `3` image).
    pub msg_type: u32,
    /// Byte offset of this chunk in `total_len`.
    pub start_pos: usize,
    /// Total payload length across all chunks.
    pub total_len: usize,
    /// Chunk bytes for this request.
    pub chunk: Vec<u8>,
}

fn opt_bytes(fields: &[p::Field], number: u32) -> Option<&[u8]> {
    fields
        .iter()
        .rev()
        .find_map(|f| match (f.number == number, &f.value) {
            (true, p::Value::Bytes(b)) => Some(b.as_slice()),
            _ => None,
        })
}

fn opt_str(fields: &[p::Field], number: u32) -> Option<String> {
    opt_bytes(fields, number)
        .and_then(|b| std::str::from_utf8(b).ok())
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 64 * 1024)
        .map(str::to_owned)
}

fn opt_u64(fields: &[p::Field], number: u32) -> Option<u64> {
    fields
        .iter()
        .rev()
        .find_map(|f| match (f.number == number, &f.value) {
            (true, p::Value::Varint(v)) => Some(*v),
            _ => None,
        })
}

fn opt_u32(fields: &[p::Field], number: u32) -> Option<u32> {
    opt_u64(fields, number).map(|v| v as u32)
}

fn repeated_bytes(fields: &[p::Field], number: u32) -> Vec<&[u8]> {
    fields
        .iter()
        .filter_map(|f| match (f.number == number, &f.value) {
            (true, p::Value::Bytes(b)) => Some(b.as_slice()),
            _ => None,
        })
        .collect()
}

fn check_base(fields: &[p::Field]) -> Result<()> {
    ServiceRejected::check(Service::MessageAction, p::base_code(fields)?)
}

fn build_oplog_request(cmd_id: u32, cmd_buf: &[u8]) -> Result<Vec<u8>> {
    let item = p::message(&[
        p::uint(1, u64::from(cmd_id)),
        p::bytes(2, &p::buffer(cmd_buf)),
    ])?;
    let list = p::message(&[p::uint(1, 1), p::bytes(2, &item)])?;
    p::message(&[p::bytes(1, &list)])
}

/// Encode a `setmsgremind` (CGI 525) request payload.
pub fn encode_set_msg_remind(state: &AccountState, req: &SetMsgRemindRequest) -> Result<Vec<u8>> {
    let rid = req.remind_id.trim();
    let chat = req.chat_name.trim();
    ensure!(
        !rid.is_empty() && !chat.is_empty(),
        "Reminder ID and chat name are required"
    );
    let ext = p::message(&[
        p::bytes(1, req.title.trim().as_bytes()),
        p::bytes(2, req.desc.trim().as_bytes()),
        p::bytes(3, state.own_username.as_bytes()),
        p::uint(4, req.new_msg_id),
        p::bytes(5, chat.as_bytes()),
        p::uint(6, 1),
    ])?;
    let remind = p::message(&[
        p::bytes(1, rid.as_bytes()),
        p::uint(2, 1),
        p::uint(3, u64::from(req.trigger_time)),
        p::bytes(5, &ext),
    ])?;
    p::message(&[
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::uint(2, 1),
        p::bytes(3, &remind),
        p::uint(4, 1),
    ])
}

/// Decode a `setmsgremind` (CGI 525) response and return the server reminder ID, if present.
pub fn decode_set_msg_remind(raw: &[u8]) -> Result<Option<String>> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Set-remind response exceeds limit"
    );
    let f = p::decode(raw)?;
    check_base(&f)?;
    Ok(opt_str(&f, 2))
}

/// Encode a `getremind` (CGI 866) request payload.
pub fn encode_get_remind(state: &AccountState, offset: u32, limit: u32) -> Result<Vec<u8>> {
    p::message(&[
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::uint(2, u64::from(offset)),
        p::uint(3, u64::from(limit.clamp(1, 100))),
    ])
}

/// Decode a `getremind` (CGI 866) response payload.
pub fn decode_get_remind(raw: &[u8]) -> Result<Vec<MsgRemindItem>> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Get-remind response exceeds limit"
    );
    let f = p::decode(raw)?;
    check_base(&f)?;
    let mut items = Vec::new();
    for rb in repeated_bytes(&f, 2) {
        if let Ok(rf) = p::decode(rb) {
            let ext = opt_bytes(&rf, 5).and_then(|b| p::decode(b).ok());
            items.push(MsgRemindItem {
                remind_id: opt_str(&rf, 1).unwrap_or_default(),
                trigger_time: opt_u32(&rf, 3).unwrap_or(0),
                title: ext.as_ref().and_then(|e| opt_str(e, 1)).unwrap_or_default(),
                desc: ext.as_ref().and_then(|e| opt_str(e, 2)).unwrap_or_default(),
                chat_name: ext.as_ref().and_then(|e| opt_str(e, 5)).unwrap_or_default(),
                new_msg_id: ext.as_ref().and_then(|e| opt_u64(e, 4)).unwrap_or(0),
            });
        }
    }
    Ok(items)
}

/// Encode a `clearremind` (CGI 7295) request payload.
pub fn encode_clear_remind(state: &AccountState) -> Result<Vec<u8>> {
    p::message(&[p::bytes(
        1,
        &wire::base_request(&state.device, state.uin, 0)?,
    )])
}

/// Encode a `batchrevokemsg` (CGI 24609) request payload.
pub fn encode_batch_revoke_msg(
    state: &AccountState,
    chat_name: &str,
    msg_ids: &[u64],
    now_secs: u64,
) -> Result<Vec<u8>> {
    let chat = chat_name.trim();
    ensure!(
        !chat.is_empty() && !msg_ids.is_empty(),
        "Chat name and message IDs are required"
    );
    let mut fields = vec![
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::bytes(2, state.own_username.as_bytes()),
        p::bytes(3, chat.as_bytes()),
        p::uint(4, msg_ids.len() as u64),
        p::uint(5, now_secs),
    ];
    for id in msg_ids {
        let item = p::message(&[p::uint(1, *id)])?;
        fields.push(p::bytes(6, &item));
    }
    p::message(&fields)
}

/// Decode a `batchrevokemsg` (CGI 24609) response and return the revoked item count.
pub fn decode_batch_revoke_msg(raw: &[u8]) -> Result<u32> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Batch-revoke response exceeds limit"
    );
    let f = p::decode(raw)?;
    check_base(&f)?;
    Ok(repeated_bytes(&f, 3).len() as u32)
}

/// Encode a `getforcepush` (CGI 691) request payload.
pub fn encode_get_force_push(state: &AccountState) -> Result<Vec<u8>> {
    p::message(&[p::bytes(
        1,
        &wire::base_request(&state.device, state.uin, 0)?,
    )])
}

/// Decode a `getforcepush` (CGI 691) response payload.
pub fn decode_get_force_push(raw: &[u8]) -> Result<Vec<ForcePushItem>> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Force-push response exceeds limit"
    );
    let fields = p::decode(raw)?;
    check_base(&fields)?;
    let mut items = Vec::new();
    for raw_item in repeated_bytes(&fields, 2) {
        if let Ok(fi) = p::decode(raw_item) {
            let force_push_id = opt_str(&fi, 1).unwrap_or_default();
            let username = opt_str(&fi, 6).unwrap_or_default();
            if !force_push_id.is_empty() || !username.is_empty() {
                items.push(ForcePushItem {
                    force_push_id,
                    create_time: opt_u32(&fi, 2).unwrap_or(0),
                    expired_time: opt_u32(&fi, 3).unwrap_or(0),
                    desc: opt_str(&fi, 4).unwrap_or_default(),
                    user_icon: opt_str(&fi, 5).unwrap_or_default(),
                    username,
                    extinfo: opt_str(&fi, 7).unwrap_or_default(),
                });
            }
        }
    }
    Ok(items)
}

/// Encode an `oplog` (CGI 681, cmdId 213) request adding a force-push alert.
pub fn encode_add_force_push_oplog(
    force_push_id: &str,
    duration_secs: i32,
    desc: Option<&str>,
) -> Result<Vec<u8>> {
    let fpid = force_push_id.trim();
    ensure!(
        !fpid.is_empty() && fpid != "@wxid_forcepush",
        "Force-push target ID is required"
    );
    let mut fields = vec![
        p::bytes(1, fpid.as_bytes()),
        p::int32(2, duration_secs.clamp(60, 86_400)),
    ];
    if let Some(d) = desc.map(str::trim).filter(|s| !s.is_empty()) {
        fields.push(p::bytes(3, d.as_bytes()));
    }
    build_oplog_request(ADD_FORCE_PUSH_CMD_ID, &p::message(&fields)?)
}

/// Encode an `oplog` (CGI 681, cmdId 214) request removing a force-push alert.
pub fn encode_del_force_push_oplog(force_push_id: &str) -> Result<Vec<u8>> {
    let fpid = force_push_id.trim();
    ensure!(
        !fpid.is_empty() && fpid != "@wxid_forcepush",
        "Force-push ID is required"
    );
    let buf = p::message(&[p::bytes(1, fpid.as_bytes())])?;
    build_oplog_request(DEL_FORCE_PUSH_CMD_ID, &buf)
}

/// Encode one `masssend` (CGI 193) request chunk.
pub fn encode_mass_send_chunk(state: &AccountState, req: &MassSendChunkRequest) -> Result<Vec<u8>> {
    let users: Vec<&str> = req
        .recipients
        .iter()
        .map(String::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 128 && !s.chars().any(char::is_whitespace))
        .collect();
    ensure!(
        !users.is_empty() && users.len() <= 500,
        "Invalid mass-send recipient list"
    );
    ensure!(
        !req.client_id.trim().is_empty(),
        "Mass-send client ID must not be empty"
    );
    ensure!(
        req.total_len > 0
            && req.start_pos <= req.total_len
            && req.chunk.len() <= MASS_SEND_CHUNK_BYTES,
        "Invalid mass-send chunk bounds"
    );
    let to_list = users.join(";");
    let to_list_md5 = hex::encode(md5(to_list.as_bytes()));
    p::message(&[
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::bytes(2, to_list.as_bytes()),
        p::bytes(3, to_list_md5.as_bytes()),
        p::bytes(4, req.client_id.trim().as_bytes()),
        p::uint(5, u64::from(req.msg_type)),
        p::uint(6, 0),
        p::bytes(7, &p::buffer(&req.chunk)),
        p::uint(8, req.start_pos as u64),
        p::uint(9, req.total_len as u64),
        p::uint(15, users.len() as u64),
        p::uint(17, 0),
    ])
}

/// Decode a `masssend` (CGI 193) reply and return the server `NewMsgId`, if assigned.
pub fn decode_mass_send(raw: &[u8]) -> Result<Option<u64>> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Mass-send response exceeds limit"
    );
    let f = p::decode(raw)?;
    check_base(&f)?;
    Ok(opt_u64(&f, 5).filter(|&v| v > 0))
}

/// Decode a `BaseResponse`-only chat-enhancement reply.
pub fn decode_message_action_ok(raw: &[u8]) -> Result<()> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Message action response exceeds limit"
    );
    let f = p::decode(raw)?;
    check_base(&f)
}

/// Decode a CGI 681 (`oplog`) reply for force-push actions.
pub fn decode_message_action_oplog_ok(raw: &[u8]) -> Result<()> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Oplog response exceeds limit"
    );
    let fields = p::decode(raw)?;
    if let Some(outer) = opt_u32(&fields, 1).map(|v| v as i32) {
        ServiceRejected::check(Service::MessageAction, outer)?;
    }
    if let Some(list_bytes) = opt_bytes(&fields, 2) {
        let list_fields = p::decode(list_bytes)?;
        for f in list_fields.iter().filter(|f| f.number == 2) {
            match &f.value {
                p::Value::Varint(v) => {
                    ServiceRejected::check(Service::MessageAction, *v as i32)?;
                }
                p::Value::Bytes(bytes) => {
                    let mut at = 0;
                    while at < bytes.len() {
                        let code = p::read_varint(bytes, &mut at)? as i32;
                        ServiceRejected::check(Service::MessageAction, code)?;
                    }
                }
                _ => {}
            }
        }
    }
    Ok(())
}
