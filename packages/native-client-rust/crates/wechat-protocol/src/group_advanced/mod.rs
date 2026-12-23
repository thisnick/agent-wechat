//! Advanced group management codecs: pinned messages, admins, owner transfer,
//! room tools, invite approval, QR revocation, and face-to-face group creation.

use crate::errors::{Service, ServiceRejected};
use crate::protobuf as p;
use crate::MAX_MESSAGE_BYTES;
use anyhow::{ensure, Result};

/// Admin, owner-transfer, pinned-message, and access-verify codecs.
pub mod admin;
/// Room tools, invite approval, QR revocation, and face-to-face group creation codecs.
pub mod tools;

#[cfg(test)]
mod tests;

pub use admin::{
    decode_chatroom_info_detail, decode_chatroom_info_detail_top_msgs, decode_chatroom_top_msg,
    decode_chatroom_top_msg_detail, decode_simple_group_response, encode_chatroom_admin_op,
    encode_chatroom_info_detail, encode_chatroom_top_msg, encode_chatroom_top_msg_detail,
    encode_mod_chatroom_access_verify, encode_transfer_owner, ChatRoomInfoDetail,
    ChatRoomTopMsgInput, ChatRoomTopMsgSummary, ADD_CHATROOM_ADMIN_CGI, ADD_CHATROOM_ADMIN_PATH,
    CHATROOM_INFO_DETAIL_CGI, CHATROOM_INFO_DETAIL_PATH, CHATROOM_TOP_MSG_CGI,
    CHATROOM_TOP_MSG_DETAIL_CGI, CHATROOM_TOP_MSG_DETAIL_PATH, CHATROOM_TOP_MSG_PATH,
    DEL_CHATROOM_ADMIN_CGI, DEL_CHATROOM_ADMIN_PATH, MOD_CHATROOM_ACCESS_VERIFY_CMD_ID,
    TRANSFER_CHATROOM_OWNER_CGI, TRANSFER_CHATROOM_OWNER_PATH,
};
pub use tools::{
    decode_facing_chatroom_response, decode_group_oplog_response,
    encode_alter_watch_members_request, encode_approve_chatroom_member_request,
    encode_facing_chatroom_request, encode_mod_only_admin_topic_oplog,
    encode_revoke_chatroom_qrcode_request, encode_room_tools_alter_todo_request,
    encode_room_tools_reply_todo_request, FacingChatRoomReply, FacingChatRoomRequest,
    FacingMemberSummary, RoomTodoAlterRequest, ALTER_WATCH_MEMBERS_CGI, ALTER_WATCH_MEMBERS_PATH,
    APPROVE_CHATROOM_MEMBER_CGI, APPROVE_CHATROOM_MEMBER_PATH, FACING_CREATE_CHATROOM_CGI,
    FACING_CREATE_CHATROOM_PATH, MOD_ONLY_ADMIN_TOPIC_CMD_ID, REVOKE_CHATROOM_QRCODE_CGI,
    REVOKE_CHATROOM_QRCODE_PATH, ROOM_TOOLS_ALTER_TODO_CGI, ROOM_TOOLS_ALTER_TODO_PATH,
    ROOM_TOOLS_REPLY_TODO_CGI, ROOM_TOOLS_REPLY_TODO_PATH,
};

/// CGI number for `oplog`.
pub const OPLOG_CGI: u16 = 681;
/// Short-link path for `oplog`.
pub const OPLOG_PATH: &str = "/cgi-bin/micromsg-bin/oplog";

pub(crate) fn validate_room(room: &str) -> Result<&str> {
    let trimmed = room.trim();
    ensure!(
        trimmed.ends_with("@chatroom")
            && trimmed.len() > 9
            && trimmed.len() <= 128
            && !trimmed.chars().any(|c| c.is_whitespace() || c.is_control()),
        "Invalid chatroom identity"
    );
    Ok(trimmed)
}

pub(crate) fn opt_bytes(fields: &[p::Field], number: u32) -> Option<&[u8]> {
    fields
        .iter()
        .rev()
        .find_map(|f| match (f.number == number, &f.value) {
            (true, p::Value::Bytes(b)) => Some(b.as_slice()),
            _ => None,
        })
}

pub(crate) fn opt_str(fields: &[p::Field], number: u32) -> Option<String> {
    opt_bytes(fields, number)
        .and_then(|b| std::str::from_utf8(b).ok())
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 64 * 1024)
        .map(str::to_owned)
}

pub(crate) fn opt_u64(fields: &[p::Field], number: u32) -> Option<u64> {
    fields
        .iter()
        .rev()
        .find_map(|f| match (f.number == number, &f.value) {
            (true, p::Value::Varint(v)) => Some(*v),
            _ => None,
        })
}

pub(crate) fn opt_u32(fields: &[p::Field], number: u32) -> Option<u32> {
    opt_u64(fields, number).map(|v| v as u32)
}

pub(crate) fn repeated_bytes(fields: &[p::Field], number: u32) -> Vec<&[u8]> {
    fields
        .iter()
        .filter_map(|f| match (f.number == number, &f.value) {
            (true, p::Value::Bytes(b)) => Some(b.as_slice()),
            _ => None,
        })
        .collect()
}

pub(crate) fn float_field(number: u32, value: f32) -> Vec<u8> {
    let mut out = p::varint((u64::from(number) << 3) | 5);
    out.extend_from_slice(&value.to_le_bytes());
    out
}

pub(crate) fn check_base(fields: &[p::Field]) -> Result<()> {
    ServiceRejected::check(Service::GroupAdvanced, p::base_code(fields)?)
}

pub(crate) fn build_oplog_request(cmd_id: u32, cmd_buf: &[u8]) -> Result<Vec<u8>> {
    let item = p::message(&[
        p::uint(1, u64::from(cmd_id)),
        p::bytes(2, &p::buffer(cmd_buf)),
    ])?;
    let list = p::message(&[p::uint(1, 1), p::bytes(2, &item)])?;
    p::message(&[p::bytes(1, &list)])
}

pub(crate) fn decode_checked_oplog(raw: &[u8]) -> Result<()> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Oplog response exceeds limit"
    );
    let fields = p::decode(raw)?;
    if let Some(outer) = opt_u32(&fields, 1).map(|v| v as i32) {
        ServiceRejected::check(Service::GroupAdvanced, outer)?;
    }
    if let Some(list_bytes) = opt_bytes(&fields, 2) {
        let list_fields = p::decode(list_bytes)?;
        for f in list_fields.iter().filter(|f| f.number == 2) {
            match &f.value {
                p::Value::Varint(v) => {
                    ServiceRejected::check(Service::GroupAdvanced, *v as i32)?;
                }
                p::Value::Bytes(bytes) => {
                    let mut at = 0;
                    while at < bytes.len() {
                        let code = p::read_varint(bytes, &mut at)? as i32;
                        ServiceRejected::check(Service::GroupAdvanced, code)?;
                    }
                }
                _ => {}
            }
        }
    }
    Ok(())
}
