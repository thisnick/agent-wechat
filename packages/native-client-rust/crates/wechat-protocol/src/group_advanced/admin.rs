//! Group administrator, owner transfer, pinned message, and access-verify codecs.

use super::{check_base, opt_bytes, opt_str, opt_u32, opt_u64, repeated_bytes, validate_room};
use crate::client::{ordinary_identity, AccountState};
use crate::protobuf as p;
use crate::wire;
use crate::MAX_MESSAGE_BYTES;
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

/// CGI number for `getchatroominfodetail`.
pub const CHATROOM_INFO_DETAIL_CGI: u16 = 223;
/// Short-link path for `getchatroominfodetail`.
pub const CHATROOM_INFO_DETAIL_PATH: &str = "/cgi-bin/micromsg-bin/getchatroominfodetail";
/// CGI number for `chatroomtopmsg`.
pub const CHATROOM_TOP_MSG_CGI: u16 = 11965;
/// Short-link path for `chatroomtopmsg`.
pub const CHATROOM_TOP_MSG_PATH: &str = "/cgi-bin/micromsg-bin/chatroomtopmsg";
/// CGI number for `chatroomtopmsggetdetail`.
pub const CHATROOM_TOP_MSG_DETAIL_CGI: u16 = 5168;
/// Short-link path for `chatroomtopmsggetdetail`.
pub const CHATROOM_TOP_MSG_DETAIL_PATH: &str = "/cgi-bin/micromsg-bin/chatroomtopmsggetdetail";
/// CGI number for `addchatroomadmin`.
pub const ADD_CHATROOM_ADMIN_CGI: u16 = 889;
/// Short-link path for `addchatroomadmin`.
pub const ADD_CHATROOM_ADMIN_PATH: &str = "/cgi-bin/micromsg-bin/addchatroomadmin";
/// CGI number for `delchatroomadmin`.
pub const DEL_CHATROOM_ADMIN_CGI: u16 = 259;
/// Short-link path for `delchatroomadmin`.
pub const DEL_CHATROOM_ADMIN_PATH: &str = "/cgi-bin/micromsg-bin/delchatroomadmin";
/// CGI number for `transferchatroomowner`.
pub const TRANSFER_CHATROOM_OWNER_CGI: u16 = 990;
/// Short-link path for `transferchatroomowner`.
pub const TRANSFER_CHATROOM_OWNER_PATH: &str = "/cgi-bin/micromsg-bin/transferchatroomowner";
/// Oplog command ID for toggling group join approval verification.
pub const MOD_CHATROOM_ACCESS_VERIFY_CMD_ID: u32 = 66;

/// Summary of a pinned message inside a chatroom.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChatRoomTopMsgSummary {
    /// Server-assigned pin slot ID.
    pub top_id: u32,
    /// Server message ID (`NewMsgId`).
    pub new_msg_id: u64,
    /// WeChat message type of the pinned message.
    pub msg_type: u32,
    /// Short preview text returned by the server.
    pub summary: String,
    /// Sender username of the pinned message.
    pub sender: String,
    /// Creation timestamp in Unix seconds (0 if omitted by detail response).
    pub create_time: u32,
    /// Username of the member who pinned the message.
    #[serde(default)]
    pub op_user_name: String,
    /// Optional raw client metadata buffer returned with the pinned item.
    #[serde(default)]
    pub client_buf: Option<Vec<u8>>,
}

/// Request parameters for pinning or unpinning a chatroom message (`chatroomtopmsg`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatRoomTopMsgInput {
    /// Target chatroom username ending in `@chatroom`.
    pub room: String,
    /// `true` to pin (op 1), `false` to unpin (op 2).
    pub pin: bool,
    /// Server message ID (`NewMsgId`).
    pub new_msg_id: u64,
    /// WeChat message type.
    pub msg_type: u32,
    /// Preview summary text.
    pub summary: String,
    /// Sender username.
    pub sender: String,
    /// Message creation timestamp in Unix seconds.
    pub create_time: u32,
    /// Optional string message identifier carried in field 10.
    pub msg_str_id: String,
    /// Optional client metadata buffer wrapped in field 8.
    pub client_buf: Option<Vec<u8>>,
}

/// Decoded `getchatroominfodetail` metadata including pinned messages and room tools.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChatRoomInfoDetail {
    /// Current chatroom announcement body, if present.
    pub announcement: Option<String>,
    /// Username that last edited the announcement.
    pub announcement_editor: Option<String>,
    /// Announcement publish timestamp in Unix seconds.
    pub announcement_publish_time: u32,
    /// Raw chatroom status bitmask.
    pub chatroom_status: u32,
    /// Whether only admins/owner may change the group topic (bit 31).
    pub only_admin_topic: bool,
    /// Room tool entries formatted as `username` or `username:path`.
    pub room_tools: Vec<String>,
    /// Pinned messages parsed from repeated field 14.
    pub top_msgs: Vec<ChatRoomTopMsgSummary>,
}

/// Encode a `chatroomtopmsg` (CGI 11965) request payload.
pub fn encode_chatroom_top_msg(
    state: &AccountState,
    input: &ChatRoomTopMsgInput,
) -> Result<Vec<u8>> {
    let room = validate_room(&input.room)?;
    let mut fields = vec![
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::bytes(2, room.as_bytes()),
        p::uint(3, if input.pin { 1 } else { 2 }),
        p::uint(4, input.new_msg_id),
        p::uint(5, u64::from(input.msg_type)),
        p::bytes(6, input.summary.trim().as_bytes()),
        p::bytes(7, input.sender.trim().as_bytes()),
        p::bytes(8, &p::buffer(input.client_buf.as_deref().unwrap_or(&[]))),
        p::uint(9, u64::from(input.create_time)),
    ];
    let msg_str = input.msg_str_id.trim();
    if !msg_str.is_empty() {
        fields.push(p::bytes(10, msg_str.as_bytes()));
    }
    p::message(&fields)
}

/// Decode a `chatroomtopmsg` (CGI 11965) response and return the assigned `top_id`.
pub fn decode_chatroom_top_msg(raw: &[u8]) -> Result<u32> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Top-message response exceeds limit"
    );
    let f = p::decode(raw)?;
    check_base(&f)?;
    Ok(opt_u32(&f, 2).unwrap_or(0))
}

/// Encode a `chatroomtopmsggetdetail` (CGI 5168) request payload.
pub fn encode_chatroom_top_msg_detail(
    state: &AccountState,
    room: &str,
    top_ids: &[u32],
) -> Result<Vec<u8>> {
    let room = validate_room(room)?;
    let mut fields = vec![
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::bytes(2, room.as_bytes()),
    ];
    for id in top_ids.iter().take(20) {
        fields.push(p::uint(3, u64::from(*id)));
    }
    p::message(&fields)
}

/// Encode a `getchatroominfodetail` (CGI 223) request payload.
pub fn encode_chatroom_info_detail(state: &AccountState, room: &str) -> Result<Vec<u8>> {
    let room = validate_room(room)?;
    p::message(&[
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::bytes(2, room.as_bytes()),
    ])
}

fn push_top_msg_item(out: &mut Vec<ChatRoomTopMsgSummary>, tf: &[p::Field]) {
    let top_id = opt_u32(tf, 1).unwrap_or(0);
    let op_user = opt_str(tf, 2).unwrap_or_default();
    let new_msg_id = opt_u64(tf, 3).unwrap_or(0);
    let msg_type = opt_u32(tf, 4).unwrap_or(1);
    let summary = opt_str(tf, 5).unwrap_or_default();
    let sender = opt_str(tf, 6)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| op_user.clone());
    let client_buf = opt_bytes(tf, 7)
        .and_then(|b| p::unbuffer(b).ok().or_else(|| Some(b.to_vec())))
        .filter(|b| !b.is_empty());
    if top_id != 0 || !summary.is_empty() {
        out.push(ChatRoomTopMsgSummary {
            top_id,
            new_msg_id,
            msg_type,
            summary,
            sender,
            create_time: 0,
            op_user_name: op_user,
            client_buf,
        });
    }
}

fn decode_top_msg_info(blob: &[u8], out: &mut Vec<ChatRoomTopMsgSummary>) {
    if let Ok(outer) = p::decode(blob) {
        let nested = repeated_bytes(&outer, 1);
        if !nested.is_empty() {
            for item_bytes in nested {
                if let Ok(tf) = p::decode(item_bytes) {
                    push_top_msg_item(out, &tf);
                }
            }
        } else if opt_u32(&outer, 1).is_some() {
            push_top_msg_item(out, &outer);
        }
    }
}

/// Decode a `chatroomtopmsggetdetail` (CGI 5168) response payload.
pub fn decode_chatroom_top_msg_detail(raw: &[u8]) -> Result<Vec<ChatRoomTopMsgSummary>> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Top-message detail response exceeds limit"
    );
    let f = p::decode(raw)?;
    check_base(&f)?;
    let mut out = Vec::new();
    for blob in repeated_bytes(&f, 2) {
        decode_top_msg_info(blob, &mut out);
    }
    Ok(out)
}

/// Decode pinned messages (`TopMsgInfo`, repeated field 14) from `getchatroominfodetail`.
pub fn decode_chatroom_info_detail_top_msgs(raw: &[u8]) -> Result<Vec<ChatRoomTopMsgSummary>> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Chatroom detail response exceeds limit"
    );
    let f = p::decode(raw)?;
    check_base(&f)?;
    let mut out = Vec::new();
    for blob in repeated_bytes(&f, 14) {
        decode_top_msg_info(blob, &mut out);
    }
    Ok(out)
}

/// Decode announcement, room tools, status flags, and pinned messages from `getchatroominfodetail`.
pub fn decode_chatroom_info_detail(raw: &[u8]) -> Result<ChatRoomInfoDetail> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Chatroom detail response exceeds limit"
    );
    let f = p::decode(raw)?;
    check_base(&f)?;
    let chatroom_status = opt_u32(&f, 6).unwrap_or(0);
    let mut room_tools = Vec::new();
    if let Some(rt_bytes) = opt_bytes(&f, 8) {
        if let Ok(rtf) = p::decode(rt_bytes) {
            for app_b in repeated_bytes(&rtf, 2) {
                if let Ok(af) = p::decode(app_b) {
                    if let Some(uname) = opt_str(&af, 1) {
                        match opt_str(&af, 2) {
                            Some(path) => room_tools.push(format!("{uname}:{path}")),
                            None => room_tools.push(uname),
                        }
                    }
                }
            }
        }
    }
    let mut top_msgs = Vec::new();
    for blob in repeated_bytes(&f, 14) {
        decode_top_msg_info(blob, &mut top_msgs);
    }
    Ok(ChatRoomInfoDetail {
        announcement: opt_str(&f, 2),
        announcement_editor: opt_str(&f, 4),
        announcement_publish_time: opt_u32(&f, 5).unwrap_or(0),
        chatroom_status,
        only_admin_topic: (chatroom_status & 0x8000_0000) != 0,
        room_tools,
        top_msgs,
    })
}

/// Encode an `addchatroomadmin` (CGI 889) or `delchatroomadmin` (CGI 259) request payload.
pub fn encode_chatroom_admin_op(
    state: &AccountState,
    room: &str,
    usernames: &[String],
) -> Result<Vec<u8>> {
    let room = validate_room(room)?;
    ensure!(
        !usernames.is_empty() && usernames.len() <= 20,
        "Invalid admin list"
    );
    let mut fields = vec![
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::bytes(2, room.as_bytes()),
    ];
    for user in usernames {
        ordinary_identity(user)?;
        fields.push(p::bytes(3, user.as_bytes()));
    }
    p::message(&fields)
}

/// Encode a `transferchatroomowner` (CGI 990) request payload.
pub fn encode_transfer_owner(state: &AccountState, room: &str, new_owner: &str) -> Result<Vec<u8>> {
    let room = validate_room(room)?;
    ordinary_identity(new_owner)?;
    p::message(&[
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::bytes(2, room.as_bytes()),
        p::bytes(3, new_owner.as_bytes()),
    ])
}

/// Encode an `oplog` (CGI 681, cmdId 66) request toggling group join verification.
pub fn encode_mod_chatroom_access_verify(room: &str, require_approval: bool) -> Result<Vec<u8>> {
    let room = validate_room(room)?;
    let item = p::message(&[
        p::bytes(1, room.as_bytes()),
        p::uint(2, if require_approval { 2 } else { 0 }),
        p::uint(3, if require_approval { 1 } else { 0 }),
    ])?;
    super::build_oplog_request(MOD_CHATROOM_ACCESS_VERIFY_CMD_ID, &item)
}

/// Decode a simple `BaseResponse`-only group-management response.
pub fn decode_simple_group_response(raw: &[u8]) -> Result<()> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Group response exceeds limit"
    );
    let f = p::decode(raw)?;
    check_base(&f)
}
