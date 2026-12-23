//! Room tools, invite approval, QR revocation, only-admin-topic oplog,
//! and face-to-face group creation codecs.

use super::{
    build_oplog_request, check_base, decode_checked_oplog, float_field, opt_str, repeated_bytes,
    validate_room,
};
use crate::client::AccountState;
use crate::protobuf as p;
use crate::wire;
use crate::MAX_MESSAGE_BYTES;
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

/// CGI number for `roomtoolsaltertodo`.
pub const ROOM_TOOLS_ALTER_TODO_CGI: u16 = 3618;
/// Short-link path for `roomtoolsaltertodo`.
pub const ROOM_TOOLS_ALTER_TODO_PATH: &str = "/cgi-bin/micromsg-bin/roomtoolsaltertodo";
/// CGI number for `roomtoolsreplytodo`.
pub const ROOM_TOOLS_REPLY_TODO_CGI: u16 = 3854;
/// Short-link path for `roomtoolsreplytodo`.
pub const ROOM_TOOLS_REPLY_TODO_PATH: &str = "/cgi-bin/micromsg-bin/roomtoolsreplytodo";
/// CGI number for `alterchatroomwatchmembers`.
pub const ALTER_WATCH_MEMBERS_CGI: u16 = 447;
/// Short-link path for `alterchatroomwatchmembers`.
pub const ALTER_WATCH_MEMBERS_PATH: &str = "/cgi-bin/micromsg-bin/alterchatroomwatchmembers";
/// CGI number for `approveaddchatroommember`.
pub const APPROVE_CHATROOM_MEMBER_CGI: u16 = 774;
/// Short-link path for `approveaddchatroommember`.
pub const APPROVE_CHATROOM_MEMBER_PATH: &str = "/cgi-bin/micromsg-bin/approveaddchatroommember";
/// CGI number for `revokechatroomqrcode`.
pub const REVOKE_CHATROOM_QRCODE_CGI: u16 = 700;
/// Short-link path for `revokechatroomqrcode`.
pub const REVOKE_CHATROOM_QRCODE_PATH: &str = "/cgi-bin/micromsg-bin/revokechatroomqrcode";
/// CGI number for `mmfacingcreatechatroom`.
pub const FACING_CREATE_CHATROOM_CGI: u16 = 653;
/// Short-link path for `mmfacingcreatechatroom`.
pub const FACING_CREATE_CHATROOM_PATH: &str = "/cgi-bin/micromsg-bin/mmfacingcreatechatroom";
/// Oplog command ID for restricting group topic edits to admins.
pub const MOD_ONLY_ADMIN_TOPIC_CMD_ID: u32 = 76;

/// Parameters for creating, updating, or removing a chatroom to-do (`roomtoolsaltertodo`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomTodoAlterRequest {
    /// Target chatroom username ending in `@chatroom`.
    pub room: String,
    /// Stable to-do item ID (caller-supplied so encoding stays sans-I/O).
    pub todo_id: String,
    /// Display title for the to-do item.
    pub title: String,
    /// Caller timestamp in Unix seconds.
    pub created_at: u64,
    /// `true` to create/set (op 0), `false` to remove (op 1).
    pub active: bool,
}

/// Parameters for `mmfacingcreatechatroom` (CGI 653).
#[derive(Debug, Clone, PartialEq)]
pub struct FacingChatRoomRequest {
    /// Operation code (`0` query, `1` join, `2` exit).
    pub op_code: u32,
    /// 4-digit numeric PIN (required unless `op_code == 2`).
    pub password: String,
    /// Longitude coordinate.
    pub longitude: f32,
    /// Latitude coordinate.
    pub latitude: f32,
    /// Location precision in meters.
    pub precision: i32,
    /// Optional server ticket returned by an earlier query.
    pub ticket: Option<String>,
}

/// Member summary returned by `mmfacingcreatechatroom`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FacingMemberSummary {
    /// Member username.
    pub username: String,
    /// Member nickname.
    pub nickname: String,
    /// Small avatar URL.
    pub small_img_url: String,
}

/// Decoded response from `mmfacingcreatechatroom` (CGI 653).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FacingChatRoomReply {
    /// Session ticket for subsequent join/exit requests.
    pub ticket: Option<String>,
    /// Created chatroom username once joined.
    pub chatroom_name: Option<String>,
    /// Nearby members matching the same PIN.
    pub members: Vec<FacingMemberSummary>,
}

/// Encode an `oplog` (CGI 681, cmdId 76) request restricting topic edits to admins.
pub fn encode_mod_only_admin_topic_oplog(room: &str, enabled: bool) -> Result<Vec<u8>> {
    let room = validate_room(room)?;
    let buf = p::message(&[p::bytes(1, room.as_bytes()), p::uint(2, u64::from(enabled))])?;
    build_oplog_request(MOD_ONLY_ADMIN_TOPIC_CMD_ID, &buf)
}

/// Decode a CGI 681 (`oplog`) reply for group settings.
pub fn decode_group_oplog_response(raw: &[u8]) -> Result<()> {
    decode_checked_oplog(raw)
}

/// Encode a `roomtoolsaltertodo` (CGI 3618) request payload.
pub fn encode_room_tools_alter_todo_request(
    state: &AccountState,
    req: &RoomTodoAlterRequest,
) -> Result<Vec<u8>> {
    let room = validate_room(&req.room)?;
    let todo_id = req.todo_id.trim();
    let title = req.title.trim();
    ensure!(!todo_id.is_empty(), "Todo ID must not be empty");
    ensure!(
        !title.is_empty() || !req.active,
        "Todo title must not be empty when active"
    );
    let todo = p::message(&[
        p::bytes(1, todo_id.as_bytes()),
        p::uint(4, req.created_at),
        p::bytes(6, title.as_bytes()),
        p::bytes(7, state.own_username.as_bytes()),
    ])?;
    p::message(&[
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::bytes(2, room.as_bytes()),
        p::uint(3, if req.active { 0 } else { 1 }),
        p::bytes(4, &todo),
    ])
}

/// Encode a `roomtoolsreplytodo` (CGI 3854) request payload.
pub fn encode_room_tools_reply_todo_request(
    state: &AccountState,
    room: &str,
    todo_id: &str,
    creator: Option<&str>,
) -> Result<Vec<u8>> {
    let room = validate_room(room)?;
    let todo_id = todo_id.trim();
    ensure!(!todo_id.is_empty(), "Todo ID must not be empty");
    let creator_name = creator
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(state.own_username.as_str());
    p::message(&[
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::bytes(2, room.as_bytes()),
        p::bytes(3, creator_name.as_bytes()),
        p::bytes(4, todo_id.as_bytes()),
    ])
}

/// Encode an `alterchatroomwatchmembers` (CGI 447) request payload.
pub fn encode_alter_watch_members_request(
    state: &AccountState,
    room: &str,
    usernames: &[String],
) -> Result<Vec<u8>> {
    let room = validate_room(room)?;
    let mut fields = vec![
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::bytes(2, room.as_bytes()),
        p::uint(3, usernames.len() as u64),
    ];
    for user in usernames {
        let m = p::message(&[p::bytes(1, user.trim().as_bytes())])?;
        fields.push(p::bytes(4, &m));
    }
    p::message(&fields)
}

/// Encode an `approveaddchatroommember` (CGI 774) request payload (note: no `BaseRequest`).
pub fn encode_approve_chatroom_member_request(
    state: &AccountState,
    room: &str,
    ticket: &str,
    target_username: &str,
) -> Result<Vec<u8>> {
    let room = validate_room(room)?;
    let ticket = ticket.trim();
    let target = target_username.trim();
    ensure!(
        !ticket.is_empty() && !target.is_empty(),
        "Ticket and target username are required"
    );
    p::message(&[
        p::bytes(1, room.as_bytes()),
        p::bytes(2, ticket.as_bytes()),
        p::bytes(3, state.own_username.as_bytes()),
        p::bytes(4, target.as_bytes()),
    ])
}

/// Encode a `revokechatroomqrcode` (CGI 700) request payload.
pub fn encode_revoke_chatroom_qrcode_request(
    state: &AccountState,
    room: &str,
    qrcode: &str,
) -> Result<Vec<u8>> {
    let room = validate_room(room)?;
    let qrcode = qrcode.trim();
    ensure!(!qrcode.is_empty(), "QR code must not be empty");
    p::message(&[
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::bytes(2, qrcode.as_bytes()),
        p::bytes(3, room.as_bytes()),
        p::uint(4, 1),
    ])
}

/// Encode an `mmfacingcreatechatroom` (CGI 653) request payload.
pub fn encode_facing_chatroom_request(
    state: &AccountState,
    req: &FacingChatRoomRequest,
) -> Result<Vec<u8>> {
    let pw = req.password.trim();
    if req.op_code != 2 {
        ensure!(
            pw.len() == 4 && pw.bytes().all(|b| b.is_ascii_digit()),
            "Facing chatroom PIN must be 4 ASCII digits"
        );
    }
    ensure!(
        req.longitude.is_finite() && req.latitude.is_finite(),
        "Facing chatroom coordinates must be finite"
    );
    let mut fields = vec![
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::uint(2, u64::from(req.op_code)),
        p::bytes(3, pw.as_bytes()),
        float_field(4, req.longitude),
        float_field(5, req.latitude),
        p::int32(6, req.precision),
        p::int32(9, 1),
    ];
    if let Some(tkt) = req
        .ticket
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        fields.push(p::bytes(10, tkt.as_bytes()));
    }
    p::message(&fields)
}

/// Decode an `mmfacingcreatechatroom` (CGI 653) response payload.
pub fn decode_facing_chatroom_response(raw: &[u8]) -> Result<FacingChatRoomReply> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Facing chatroom response exceeds limit"
    );
    let fields = p::decode(raw)?;
    check_base(&fields)?;
    let ticket = opt_str(&fields, 2);
    let chatroom_name = opt_str(&fields, 5);
    let mut members = Vec::new();
    for mb in repeated_bytes(&fields, 4) {
        if let Ok(mf) = p::decode(mb) {
            let username = opt_str(&mf, 1).unwrap_or_default();
            let nickname = opt_str(&mf, 2).unwrap_or_default();
            let small_img_url = opt_str(&mf, 3).unwrap_or_default();
            if !username.is_empty() || !nickname.is_empty() {
                members.push(FacingMemberSummary {
                    username,
                    nickname,
                    small_img_url,
                });
            }
        }
    }
    Ok(FacingChatRoomReply {
        ticket,
        chatroom_name,
        members,
    })
}
