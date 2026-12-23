//! Extended WeCom (`@im.chatroom`) group administration, member management,
//! QR code lifecycle, and upgrade CGIs.

use crate::client::AccountState;
use crate::{protobuf as p, wire, ContactRpc, Service, ServiceRejected, MAX_MESSAGE_BYTES};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

/// CGI and path for `getopenimchatroommemberdetail` (942).
pub const OPENIM_CHATROOM_MEMBER_DETAIL_CGI: (u16, &str) =
    (942, "/cgi-bin/micromsg-bin/getopenimchatroommemberdetail");
/// CGI and path for `getopenimchatroomqrcode` (890).
pub const OPENIM_CHATROOM_QRCODE_CGI: (u16, &str) =
    (890, "/cgi-bin/micromsg-bin/getopenimchatroomqrcode");
/// CGI and path for `revokeopenimchatroomqrcode` (772).
pub const OPENIM_CHATROOM_REVOKE_QRCODE_CGI: (u16, &str) =
    (772, "/cgi-bin/micromsg-bin/revokeopenimchatroomqrcode");
/// CGI and path for `addopenimchatroommember` (814).
pub const OPENIM_CHATROOM_ADD_MEMBER_CGI: (u16, &str) =
    (814, "/cgi-bin/micromsg-bin/addopenimchatroommember");
/// CGI and path for `delopenimchatroommember` (943).
pub const OPENIM_CHATROOM_DEL_MEMBER_CGI: (u16, &str) =
    (943, "/cgi-bin/micromsg-bin/delopenimchatroommember");
/// CGI and path for `addopenimchatroomadmin` (776).
pub const OPENIM_CHATROOM_ADD_ADMIN_CGI: (u16, &str) =
    (776, "/cgi-bin/micromsg-bin/addopenimchatroomadmin");
/// CGI and path for `delopenimchatroomadmin` (3677).
pub const OPENIM_CHATROOM_DEL_ADMIN_CGI: (u16, &str) =
    (3677, "/cgi-bin/micromsg-bin/delopenimchatroomadmin");
/// CGI and path for `modopenimchatroomowner` (811).
pub const OPENIM_CHATROOM_MOD_OWNER_CGI: (u16, &str) =
    (811, "/cgi-bin/micromsg-bin/modopenimchatroomowner");
/// CGI and path for `approveaddopenimchatroommember` (941).
pub const OPENIM_CHATROOM_APPROVE_INVITE_CGI: (u16, &str) =
    (941, "/cgi-bin/micromsg-bin/approveaddopenimchatroommember");
/// CGI and path for `getassociatechatroommanageinfo` (3553).
pub const ASSOCIATE_CHATROOM_MANAGE_INFO_CGI: (u16, &str) =
    (3553, "/cgi-bin/micromsg-bin/getassociatechatroommanageinfo");
/// CGI and path for `upgradeassociatechatroom` (3927).
pub const UPGRADE_ASSOCIATE_CHATROOM_CGI: (u16, &str) =
    (3927, "/cgi-bin/micromsg-bin/upgradeassociatechatroom");
/// CGI and path for `upgradechatroom` (482).
pub const UPGRADE_CHATROOM_CGI: (u16, &str) = (482, "/cgi-bin/micromsg-bin/upgradechatroom");

/// Member summary returned by `getopenimchatroommemberdetail` (CGI 942).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OpenImChatRoomMemberSummary {
    /// Member username.
    pub username: String,
    /// Member nickname.
    pub nickname: String,
    /// Group display name, if customized.
    pub display_name: String,
    /// Large avatar URL, if present.
    pub big_head_img_url: Option<String>,
    /// Small avatar URL, if present.
    pub small_head_img_url: Option<String>,
    /// Bitmask flags describing member role and status.
    pub member_flag: u32,
    /// WeCom application ID, if external.
    pub app_id: Option<String>,
    /// Description wording ID, if external.
    pub desc_wording_id: Option<String>,
    /// Inviter username, if supplied.
    pub inviter_username: Option<String>,
}

/// Decoded QR code payload returned by `getopenimchatroomqrcode` (CGI 890).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OpenImChatRoomQrCode {
    /// Raw QR image bytes.
    pub image_bytes: Vec<u8>,
    /// Footer expiration/help wording, if present.
    pub footer_wording: Option<String>,
}

/// Decoded manage info returned by `getassociatechatroommanageinfo` (CGI 3553).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AssociateChatRoomManageInfo {
    /// Upgrade ticket returned by the server, if present.
    pub upgrade_ticket: Option<String>,
    /// Optional wording shown before upgrading.
    pub popup_wording: Option<String>,
}

fn validate_openim_room(room: &str) -> Result<&str> {
    let trimmed = room.trim();
    ensure!(
        trimmed
            .strip_suffix("@im.chatroom")
            .is_some_and(|prefix| !prefix.is_empty())
            && trimmed.len() <= 128
            && !trimmed.chars().any(|c| c.is_control() || c.is_whitespace()),
        "Invalid OpenIM chatroom identity"
    );
    Ok(trimmed)
}

fn validate_any_chatroom(room: &str) -> Result<&str> {
    let trimmed = room.trim();
    ensure!(
        (trimmed.ends_with("@im.chatroom") || trimmed.ends_with("@chatroom"))
            && trimmed.len() > 9
            && trimmed.len() <= 128
            && !trimmed.chars().any(|c| c.is_control() || c.is_whitespace()),
        "Invalid chatroom identity"
    );
    Ok(trimmed)
}

fn opt_str(fields: &[p::Field], number: u32) -> Option<String> {
    fields
        .iter()
        .rev()
        .find_map(|f| match (f.number == number, &f.value) {
            (true, p::Value::Bytes(b)) => Some(b.as_slice()),
            _ => None,
        })
        .and_then(|b| std::str::from_utf8(b).ok())
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 64 * 1024)
        .map(str::to_owned)
}

fn opt_u32(fields: &[p::Field], number: u32) -> Option<u32> {
    fields
        .iter()
        .rev()
        .find_map(|f| match (f.number == number, &f.value) {
            (true, p::Value::Varint(v)) => Some(*v as u32),
            _ => None,
        })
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

fn clean_members(members: &[String]) -> Result<Vec<&str>> {
    let out: Vec<&str> = members
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty() && s.len() <= 128 && !s.chars().any(char::is_control))
        .collect();
    ensure!(!out.is_empty(), "Member list must not be empty");
    Ok(out)
}

fn decode_member_list(member_data_bytes: &[u8]) -> Result<Vec<OpenImChatRoomMemberSummary>> {
    let mdf = p::decode(member_data_bytes)?;
    let mut members = Vec::new();
    for entry in repeated_bytes(&mdf, 1) {
        let mf = p::decode(entry)?;
        let Some(username) = opt_str(&mf, 1) else {
            continue;
        };
        members.push(OpenImChatRoomMemberSummary {
            username,
            nickname: opt_str(&mf, 2).unwrap_or_default(),
            display_name: opt_str(&mf, 3).unwrap_or_default(),
            big_head_img_url: opt_str(&mf, 4),
            small_head_img_url: opt_str(&mf, 5),
            member_flag: opt_u32(&mf, 6).unwrap_or(0),
            app_id: opt_str(&mf, 7),
            desc_wording_id: opt_str(&mf, 8),
            inviter_username: opt_str(&mf, 9),
        });
    }
    Ok(members)
}

/// Build a `getopenimchatroommemberdetail` (CGI 942) request.
pub fn chatroom_member_detail_request(room: &str, client_version: u32) -> Result<ContactRpc> {
    let room = validate_openim_room(room)?;
    Ok(ContactRpc {
        cgi: OPENIM_CHATROOM_MEMBER_DETAIL_CGI.0,
        path: OPENIM_CHATROOM_MEMBER_DETAIL_CGI.1.into(),
        body: p::message(&[
            p::bytes(1, room.as_bytes()),
            p::uint(2, u64::from(client_version)),
        ])?,
    })
}

/// Decode a `getopenimchatroommemberdetail` (CGI 942) response payload.
pub fn decode_chatroom_member_detail(raw: &[u8]) -> Result<Vec<OpenImChatRoomMemberSummary>> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "OpenIM member detail exceeds limit"
    );
    let f = p::decode(raw)?;
    ServiceRejected::check(Service::Contact, p::base_code(&f)?)?;
    match p::optional_data(&f, 3)? {
        Some(md_bytes) => decode_member_list(md_bytes),
        None => Ok(Vec::new()),
    }
}

/// Build a `getopenimchatroomqrcode` (CGI 890) request.
pub fn chatroom_qrcode_request(room: &str) -> Result<ContactRpc> {
    let room = validate_openim_room(room)?;
    Ok(ContactRpc {
        cgi: OPENIM_CHATROOM_QRCODE_CGI.0,
        path: OPENIM_CHATROOM_QRCODE_CGI.1.into(),
        body: p::message(&[p::bytes(1, room.as_bytes())])?,
    })
}

/// Decode a `getopenimchatroomqrcode` (CGI 890) response payload.
pub fn decode_chatroom_qrcode(raw: &[u8]) -> Result<OpenImChatRoomQrCode> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "OpenIM QR response exceeds limit"
    );
    let f = p::decode(raw)?;
    ServiceRejected::check(Service::Contact, p::base_code(&f)?)?;
    Ok(OpenImChatRoomQrCode {
        image_bytes: p::optional_data(&f, 2)?.unwrap_or(&[]).to_vec(),
        footer_wording: opt_str(&f, 3),
    })
}

/// Build a `revokeopenimchatroomqrcode` (CGI 772) request.
pub fn revoke_chatroom_qrcode_request(room: &str, qrcode: &str) -> Result<ContactRpc> {
    let room = validate_openim_room(room)?;
    let qr = qrcode.trim();
    ensure!(
        !qr.is_empty() && qr.len() <= 2048,
        "Invalid QR code to revoke"
    );
    Ok(ContactRpc {
        cgi: OPENIM_CHATROOM_REVOKE_QRCODE_CGI.0,
        path: OPENIM_CHATROOM_REVOKE_QRCODE_CGI.1.into(),
        body: p::message(&[p::bytes(1, room.as_bytes()), p::bytes(2, qr.as_bytes())])?,
    })
}

/// Build an `addopenimchatroommember` (CGI 814) request.
pub fn add_chatroom_member_request(
    room: &str,
    members: &[String],
    desc: Option<&str>,
) -> Result<ContactRpc> {
    let room = validate_openim_room(room)?;
    let clean = clean_members(members)?;
    let mut fields = vec![p::bytes(1, room.as_bytes())];
    for m in clean {
        let mi = p::message(&[p::bytes(1, m.as_bytes())])?;
        fields.push(p::bytes(2, &mi));
    }
    if let Some(d) = desc.map(str::trim).filter(|s| !s.is_empty()) {
        fields.push(p::bytes(3, d.as_bytes()));
    }
    Ok(ContactRpc {
        cgi: OPENIM_CHATROOM_ADD_MEMBER_CGI.0,
        path: OPENIM_CHATROOM_ADD_MEMBER_CGI.1.into(),
        body: p::message(&fields)?,
    })
}

/// Decode an `addopenimchatroommember` (CGI 814) reply, returning optional popup wording.
pub fn decode_add_chatroom_member(raw: &[u8]) -> Result<Option<String>> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "OpenIM add-member response exceeds limit"
    );
    let f = p::decode(raw)?;
    ServiceRejected::check(Service::Contact, p::base_code(&f)?)?;
    Ok(opt_str(&f, 3))
}

/// Build a `delopenimchatroommember` (CGI 943) request.
pub fn del_chatroom_member_request(room: &str, members: &[String]) -> Result<ContactRpc> {
    let room = validate_openim_room(room)?;
    let clean = clean_members(members)?;
    let mut fields = vec![p::bytes(1, room.as_bytes())];
    for m in clean {
        let mi = p::message(&[p::bytes(1, m.as_bytes())])?;
        fields.push(p::bytes(2, &mi));
    }
    Ok(ContactRpc {
        cgi: OPENIM_CHATROOM_DEL_MEMBER_CGI.0,
        path: OPENIM_CHATROOM_DEL_MEMBER_CGI.1.into(),
        body: p::message(&fields)?,
    })
}

/// Build an `addopenimchatroomadmin` (CGI 776) or `delopenimchatroomadmin` (CGI 3677) request.
pub fn set_chatroom_admin_request(room: &str, members: &[String], add: bool) -> Result<ContactRpc> {
    let room = validate_openim_room(room)?;
    let clean = clean_members(members)?;
    let mut fields = vec![p::bytes(1, room.as_bytes())];
    for m in clean {
        fields.push(p::bytes(2, m.as_bytes()));
    }
    let (cgi, path) = if add {
        OPENIM_CHATROOM_ADD_ADMIN_CGI
    } else {
        OPENIM_CHATROOM_DEL_ADMIN_CGI
    };
    Ok(ContactRpc {
        cgi,
        path: path.into(),
        body: p::message(&fields)?,
    })
}

/// Build a `modopenimchatroomowner` (CGI 811) request.
pub fn mod_chatroom_owner_request(room: &str, new_owner: &str) -> Result<ContactRpc> {
    let room = validate_openim_room(room)?;
    let owner = new_owner.trim();
    ensure!(
        !owner.is_empty() && owner.len() <= 128,
        "Invalid new owner username"
    );
    let owner_in = p::message(&[p::bytes(1, owner.as_bytes())])?;
    Ok(ContactRpc {
        cgi: OPENIM_CHATROOM_MOD_OWNER_CGI.0,
        path: OPENIM_CHATROOM_MOD_OWNER_CGI.1.into(),
        body: p::message(&[p::bytes(1, room.as_bytes()), p::bytes(2, &owner_in)])?,
    })
}

/// Build an `approveaddopenimchatroommember` (CGI 941) request.
pub fn approve_chatroom_invite_request(
    room: &str,
    inviter: &str,
    members: &[String],
    ticket: &str,
) -> Result<ContactRpc> {
    let room = validate_openim_room(room)?;
    let inv = inviter.trim();
    let tkt = ticket.trim();
    ensure!(
        !inv.is_empty() && !tkt.is_empty(),
        "Inviter and ticket are required"
    );
    let clean = clean_members(members)?;
    let inv_msg = p::message(&[p::bytes(1, inv.as_bytes())])?;
    let mut fields = vec![p::bytes(1, room.as_bytes()), p::bytes(2, &inv_msg)];
    for m in clean {
        let mi = p::message(&[p::bytes(1, m.as_bytes())])?;
        fields.push(p::bytes(3, &mi));
    }
    fields.push(p::bytes(4, tkt.as_bytes()));
    Ok(ContactRpc {
        cgi: OPENIM_CHATROOM_APPROVE_INVITE_CGI.0,
        path: OPENIM_CHATROOM_APPROVE_INVITE_CGI.1.into(),
        body: p::message(&fields)?,
    })
}

/// Build a `getassociatechatroommanageinfo` (CGI 3553) request.
pub fn associate_chatroom_manage_info_request(room: &str) -> Result<ContactRpc> {
    let room = validate_any_chatroom(room)?;
    Ok(ContactRpc {
        cgi: ASSOCIATE_CHATROOM_MANAGE_INFO_CGI.0,
        path: ASSOCIATE_CHATROOM_MANAGE_INFO_CGI.1.into(),
        body: p::message(&[p::bytes(1, room.as_bytes()), p::uint(2, 1)])?,
    })
}

/// Decode a `getassociatechatroommanageinfo` (CGI 3553) response payload.
pub fn decode_associate_chatroom_manage_info(raw: &[u8]) -> Result<AssociateChatRoomManageInfo> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "OpenIM manage-info response exceeds limit"
    );
    let f = p::decode(raw)?;
    ServiceRejected::check(Service::Contact, p::base_code(&f)?)?;
    Ok(AssociateChatRoomManageInfo {
        upgrade_ticket: opt_str(&f, 2).or_else(|| opt_str(&f, 3)),
        popup_wording: opt_str(&f, 4).or_else(|| opt_str(&f, 5)),
    })
}

/// Build an `upgradeassociatechatroom` (CGI 3927) request.
pub fn upgrade_associate_chatroom_request(room: &str, ticket: Option<&str>) -> Result<ContactRpc> {
    let room = validate_any_chatroom(room)?;
    let mut fields = vec![p::bytes(1, room.as_bytes())];
    if let Some(tkt) = ticket.map(str::trim).filter(|s| !s.is_empty()) {
        fields.push(p::bytes(2, tkt.as_bytes()));
    }
    fields.push(p::uint(3, 1));
    Ok(ContactRpc {
        cgi: UPGRADE_ASSOCIATE_CHATROOM_CGI.0,
        path: UPGRADE_ASSOCIATE_CHATROOM_CGI.1.into(),
        body: p::message(&fields)?,
    })
}

/// Decode an `upgradeassociatechatroom` (CGI 3927) response, returning optional popup wording.
pub fn decode_upgrade_associate_chatroom(raw: &[u8]) -> Result<Option<String>> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "OpenIM upgrade response exceeds limit"
    );
    let f = p::decode(raw)?;
    ServiceRejected::check(Service::Contact, p::base_code(&f)?)?;
    Ok(opt_str(&f, 2))
}

/// Build an `upgradechatroom` (CGI 482) request.
pub fn upgrade_chatroom_request(state: &AccountState, room: &str) -> Result<ContactRpc> {
    let room = validate_any_chatroom(room)?;
    Ok(ContactRpc {
        cgi: UPGRADE_CHATROOM_CGI.0,
        path: UPGRADE_CHATROOM_CGI.1.into(),
        body: p::message(&[
            p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
            p::bytes(2, room.as_bytes()),
        ])?,
    })
}

/// Decode an `upgradechatroom` (CGI 482) response, returning optional popup wording.
pub fn decode_upgrade_chatroom(raw: &[u8]) -> Result<Option<String>> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Upgrade chatroom response exceeds limit"
    );
    let f = p::decode(raw)?;
    ServiceRejected::check(Service::Contact, p::base_code(&f)?)?;
    Ok(opt_str(&f, 3))
}

/// Decode a `BaseResponse`-only OpenIM chatroom mutation reply.
pub fn decode_chatroom_mutation_ok(raw: &[u8]) -> Result<()> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "OpenIM chatroom response exceeds limit"
    );
    let f = p::decode(raw)?;
    ServiceRejected::check(Service::Contact, p::base_code(&f)?)
}
