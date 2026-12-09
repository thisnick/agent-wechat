//! Ordinary Linux group mutations. Each call submits exactly once. The caller
//! must journal request admission and retain raw replies before decoding them.
use super::*;
use std::collections::HashSet;
#[path = "thread_fold.rs"]
mod thread_fold;
pub use thread_fold::contact_folding_requests;

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(
    tag = "action",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum GroupMutation {
    Create {
        members: Vec<String>,
        name: Option<String>,
    },
    Rename {
        group_id: String,
        name: String,
    },
    Leave {
        group_id: String,
    },
    AddMembers {
        group_id: String,
        members: Vec<String>,
    },
    RemoveMembers {
        group_id: String,
        members: Vec<String>,
    },
    MyName {
        group_id: String,
        display_name: String,
    },
    ClearAnnouncement {
        group_id: String,
    },
    /// Publish a text-only announcement, as the Linux editor's publisher sends
    /// it without attachments. Built with [`group_announcement_request`].
    SetAnnouncement {
        /// The joined group, ending in `@chatroom`.
        group_id: String,
        /// Announcement text, at most 2000 characters, with no outer spaces or
        /// line breaks.
        text: String,
    },
    Mute {
        thread_id: String,
        muted: bool,
    },
    Pin {
        thread_id: String,
        pinned: bool,
    },
    /// Fold a chat into "Minimized Groups", or take it out, as the official
    /// client offers for a muted chat. Folding a pinned chat also unpins it.
    /// An ordinary direct chat's fold needs WeChat's current copy of the
    /// contact: build it with [`contact_folding_requests`].
    Fold {
        /// An ordinary contact's username, or a joined group ending in
        /// `@chatroom`.
        thread_id: String,
        /// True to fold the chat, false to unfold it.
        folded: bool,
    },
    /// Set or clear this account's private name for a joined group. Only this
    /// account sees it.
    Remark {
        /// The joined group, ending in `@chatroom`.
        group_id: String,
        /// New remark, up to 256 bytes with no outer whitespace. Empty clears
        /// it, as clearing on the phone does.
        remark: String,
    },
    /// Show or hide a joined group under Contacts → Groups. Membership is
    /// unchanged either way.
    SaveToContacts {
        /// The joined group, ending in `@chatroom`.
        group_id: String,
        /// True to save the group to Contacts, false to remove it.
        saved: bool,
    },
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GroupMemberResult {
    pub username: String,
    /// Delete replies have no member status. Never synthesize one.
    pub status: Option<u32>,
    pub nickname: Option<String>,
}
/// Server-supplied nickname phonetic fields (`PYInitial`, `QuanPin`) for a
/// member returned by `CreateChatRoom` (CGI 119) or `AddChatRoomMember` (CGI 120).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct GroupMemberPinyin {
    /// The member's WeChat username (`MemberResp` field 1).
    pub username: String,
    /// Server-supplied pinyin initials for the member's nickname (`MemberResp` field 4).
    pub nickname_initials: String,
    /// Server-supplied full pinyin for the member's nickname (`MemberResp` field 5).
    pub nickname_pinyin: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupMutationReply {
    pub service_code: i32,
    pub command_results: Vec<i32>,
    pub group_id: Option<String>,
    pub name: Option<String>,
    pub name_initials: Option<String>,
    pub name_pinyin: Option<String>,
    pub members: Vec<GroupMemberResult>,
    pub declared_count: Option<u32>,
    pub accepted: bool,
    pub uncertain: bool,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct GroupRpc {
    pub cgi: u16,
    pub path: String,
    pub opcode: Option<u32>,
    pub body: Vec<u8>,
}
pub fn ordinary_identity(value: &str) -> Result<()> {
    ensure!(
        !value.is_empty()
            && value.len() <= 256
            && !value.chars().any(|c| c.is_control() || c.is_whitespace()),
        "invalid_group_identity"
    );
    Ok(())
}
fn group(value: &str) -> Result<()> {
    ordinary_identity(value)?;
    ensure!(
        value.ends_with("@chatroom") && value.len() > 9,
        "invalid_group_identity"
    );
    Ok(())
}
fn title(value: &str, empty: bool) -> Result<()> {
    ensure!(
        (empty || !value.trim().is_empty())
            && value.len() <= 512
            && !value.chars().any(char::is_control),
        "invalid_group_text"
    );
    Ok(())
}
/// A group remark has no outer whitespace (Linux trims it before sending);
/// an empty one clears it.
fn remark_text(value: &str) -> Result<()> {
    ensure!(
        value.trim() == value
            && value.len() <= MAX_CONTACT_REMARK_BYTES
            && !value.chars().any(char::is_control),
        "invalid_group_text"
    );
    Ok(())
}
/// Longest announcement the Linux editor saves, in characters.
pub const MAX_GROUP_ANNOUNCEMENT_CHARS: usize = 2000;
/// Linux trims outer ASCII spaces and line breaks and refuses 2001 or more
/// characters. Line breaks inside the text are kept.
fn announcement_text(value: &str) -> Result<()> {
    ensure!(
        !value.is_empty()
            && value.trim_matches([' ', '\n', '\r']) == value
            && value.chars().count() <= MAX_GROUP_ANNOUNCEMENT_CHARS
            && !value.chars().any(|c| c.is_control() && c != '\n'),
        "invalid_group_text"
    );
    Ok(())
}
impl GroupMutation {
    pub fn target(&self) -> Option<&str> {
        match self {
            Self::Create { .. } => None,
            Self::Mute { thread_id, .. }
            | Self::Pin { thread_id, .. }
            | Self::Fold { thread_id, .. } => Some(thread_id),
            Self::Rename { group_id, .. }
            | Self::Leave { group_id }
            | Self::AddMembers { group_id, .. }
            | Self::RemoveMembers { group_id, .. }
            | Self::MyName { group_id, .. }
            | Self::ClearAnnouncement { group_id }
            | Self::SetAnnouncement { group_id, .. }
            | Self::Remark { group_id, .. }
            | Self::SaveToContacts { group_id, .. } => Some(group_id),
        }
    }
    pub fn validate(&self, own: &str) -> Result<()> {
        ordinary_identity(own)?;
        if let Some(id) = self.target() {
            let thread = matches!(
                self,
                Self::Mute { .. } | Self::Pin { .. } | Self::Fold { .. }
            );
            if thread && !id.ends_with("@chatroom") {
                ordinary_identity(id)?;
                ensure!(id != own && !id.contains('@'), "ordinary_contact_required");
            } else {
                group(id)?;
            }
        }
        match self {
            Self::Create { members, name } => {
                validate_members(members, own)?;
                ensure!(members.len() >= 2, "invalid_group_members");
                if let Some(name) = name {
                    title(name, true)?;
                }
            }
            Self::AddMembers { members, .. } | Self::RemoveMembers { members, .. } => {
                validate_members(members, own)?
            }
            Self::Rename { name, .. } => title(name, false)?,
            Self::MyName { display_name, .. } => title(display_name, true)?,
            Self::Remark { remark, .. } => remark_text(remark)?,
            Self::SetAnnouncement { text, .. } => announcement_text(text)?,
            _ => {}
        }
        Ok(())
    }
}
fn validate_members(members: &[String], own: &str) -> Result<()> {
    ensure!(
        !members.is_empty() && members.len() <= 40,
        "invalid_group_members"
    );
    let mut seen = HashSet::new();
    for id in members {
        ordinary_identity(id)?;
        ensure!(
            id != own && !id.contains('@') && seen.insert(id),
            "invalid_group_members"
        );
    }
    Ok(())
}
fn sk(value: &str) -> Vec<u8> {
    p::bytes(1, value.as_bytes())
}
fn text_field(fields: &[p::Field], n: u32) -> Result<String> {
    let raw = p::data(fields, n)?;
    // The Linux MemberResp requires the outer wrapper, but accepts an empty
    // SKString message. A missing outer field remains invalid.
    if raw.is_empty() {
        return Ok(String::new());
    }
    Ok(std::str::from_utf8(p::data(&p::decode(raw)?, 1)?)?.to_owned())
}
fn u32_field(fields: &[p::Field], n: u32) -> Result<u32> {
    Ok(u32::try_from(p::scalar(fields, n)?)?)
}
fn signed(value: u64) -> Result<i32> {
    let code = value as u32 as i32;
    ensure!(
        value <= u64::from(u32::MAX) || value == code as i64 as u64,
        "invalid_group_response"
    );
    Ok(code)
}
fn oplog(opcode: u32, payload: Vec<u8>) -> Result<GroupRpc> {
    let item = p::message(&[p::uint(1, opcode.into()), p::bytes(2, &p::buffer(&payload))])?;
    Ok(GroupRpc {
        cgi: 681,
        path: "/cgi-bin/micromsg-bin/oplog".into(),
        opcode: Some(opcode),
        body: p::bytes(1, &p::message(&[p::uint(1, 1), p::bytes(2, &item)])?),
    })
}
/// Direct contact writes use the official full-contact oplog shape. Fetch a
/// current record first; change only the mute bit and preserve all other bytes.
/// Unmuting a folded chat also unfolds it in the same write, as Linux does:
/// secondary bit 0x80 (field 83) is cleared and field 82 sent as all ones.
/// That needs field 82 to cover the whole word (all ones in 32 or 64 bits);
/// with a narrower mask, fields 82 and 83 are left as they are.
pub fn contact_notification_request(record: &ContactRecord, muted: bool) -> Result<GroupRpc> {
    ordinary_identity(&record.username)?;
    ensure!(!record.username.contains('@'), "ordinary_contact_required");
    let fields = p::decode(&record.raw)?;
    ensure!(
        wire::decode_contact_record(&record.raw)?.username == record.username,
        "contact_identity_mismatch"
    );
    for number in 1..=14 {
        ensure!(
            p::optional(&fields, number)?.is_some(),
            "contact_snapshot_incomplete"
        );
    }
    ensure!(
        p::scalar(&fields, 7)? == u64::from(u32::MAX)
            && !controlled_contact_fields(&record.raw)?.contains(&8),
        "contact_flags_unresolved"
    );
    let flag = u32::try_from(p::scalar(&fields, 8)?)?;
    ensure!(flag & 1 != 0, "ordinary_contact_required");
    let flag = (flag & !0x200) | if muted { 0x200 } else { 0 };
    // Unfold only when WeChat sent the whole secondary word: field 82's mask
    // all ones, as a full-contact write needs. Otherwise fields 82 and 83 are
    // copied as they are and the unmute alone is sent.
    let unfolded = match (p::optional(&fields, 82)?, p::optional(&fields, 83)?) {
        (Some(_), Some(_)) if !muted && !controlled_contact_fields(&record.raw)?.contains(&83) => {
            let mask = p::scalar(&fields, 82)?;
            let whole = mask == u64::MAX || mask == u64::from(u32::MAX);
            u32::try_from(p::scalar(&fields, 83)?)
                .ok()
                .filter(|secondary| whole && secondary & 0x80 != 0)
                .map(|secondary| secondary & !0x80)
        }
        _ => None,
    };
    let payload = p::rewrite_fields(&record.raw, |number| match (number, unfolded) {
        (8, _) => Some(p::uint(8, flag.into())),
        (82, Some(_)) => Some(p::uint(82, u64::MAX)),
        (83, Some(secondary)) => Some(p::uint(83, secondary.into())),
        _ => None,
    })?;
    oplog(2, payload)
}

/// Ordinary Linux pin/unpin copies the complete contact, changes primary bit
/// 0x800, and sends ModContact through oplog2. The secondary mask is a uint64.
/// A folded group is removed from its message box in a preceding oplog74 step.
pub fn contact_pinning_requests(record: &ContactRecord, pinned: bool) -> Result<Vec<GroupRpc>> {
    let words = thread_fold::FlagWords::read(record)?;
    let folded = words.folded();
    let mut new_flag = (words.flag & !0x800) | if pinned { 0x800 } else { 0 };
    if pinned && folded {
        // This branch changes the primary flags only. The official producer
        // restores the prior secondary value, unlike notification unmute.
        new_flag &= !0x10000080;
    }
    let mut requests = Vec::new();
    if words.group && pinned && folded {
        requests.push(thread_fold::chat_room_msg_box(&record.username, false)?);
    }
    requests.push(thread_fold::full_contact_write(
        record,
        new_flag,
        words.secondary,
    )?);
    Ok(requests)
}

/// Build the Linux full-contact write (oplog opcode 2, `ModContact`) for a
/// group remark or save-to-contacts change. `record` must be WeChat's current
/// copy of the group from an exact lookup.
///
/// Linux builds this payload from its own contact fields rather than copying
/// the received record: the avatar buffer (field 6) is sent empty, the member
/// count (field 14) is 0, the member list (field 15) is left out, and both
/// flag masks (fields 7 and 82) are all ones. A remark replaces field 10 and
/// sends its phonetic fields 11 and 12 empty; save-to-contacts changes only
/// bit 0x1 of the primary flags (field 8). Every other field is copied.
pub fn group_contact_request(record: &ContactRecord, action: &GroupMutation) -> Result<GroupRpc> {
    group(&record.username)?;
    ensure!(
        action.target() == Some(record.username.as_str())
            && wire::decode_contact_record(&record.raw)?.username == record.username,
        "contact_identity_mismatch"
    );
    let fields = p::decode(&record.raw)?;
    for number in 1..=14 {
        ensure!(
            p::optional(&fields, number)?.is_some(),
            "contact_snapshot_incomplete"
        );
    }
    let controlled = controlled_contact_fields(&record.raw)?;
    let secondary_mask = p::scalar(&fields, 82)?;
    ensure!(
        p::scalar(&fields, 7)? == u64::from(u32::MAX)
            && (secondary_mask == u64::MAX || secondary_mask == u64::from(u32::MAX))
            && !controlled.contains(&8)
            && !controlled.contains(&83),
        "contact_flags_unresolved"
    );
    let flag = u32::try_from(p::scalar(&fields, 8)?)?;
    // Without bit 0x2 WeChat no longer counts this account as a member.
    ensure!(flag & 2 != 0, "ordinary_group_required");
    let (remark, flag) = match action {
        GroupMutation::Remark { remark, .. } => {
            remark_text(remark)?;
            (Some(remark.as_str()), flag)
        }
        GroupMutation::SaveToContacts { saved, .. } => (None, (flag & !1) | u32::from(*saved)),
        _ => bail!("invalid_group_operation"),
    };
    let payload = p::rewrite_fields(&record.raw, |number| match number {
        6 => Some(p::bytes(6, &p::uint(1, 0))),
        7 => Some(p::uint(7, u64::from(u32::MAX))),
        8 => Some(p::uint(8, flag.into())),
        10 => remark.map(|remark| p::bytes(10, &sk(remark))),
        11 | 12 => remark.map(|_| p::bytes(number, &sk(""))),
        14 => Some(p::uint(14, 0)),
        15 => Some(vec![]),
        82 => Some(p::uint(82, u64::MAX)),
        _ => None,
    })?;
    oplog(2, payload)
}

/// The `<sourceid>` Linux writes into an announcement: the MD5, in lowercase
/// hex, of the group ID, this account's ID and the realtime clock in
/// microseconds as decimal text, concatenated.
pub fn group_announcement_source_id(group: &str, own: &str, micros: u64) -> String {
    hex::encode(crate::crypto::md5(
        format!("{group}{own}{micros}").as_bytes(),
    ))
}

/// Build the Linux text-only announcement publish: CGI 993 with the group in
/// field 2, the text in field 3, a one-item `<group_notice_item>` XML in
/// field 5, no attachments (field 6 = 0, field 7 absent) and field 8 = 1,
/// which Linux sets when every item is text. Field 4 is never sent.
/// `source_id` and `data_id` are 32 lowercase hex characters; see
/// [`group_announcement_source_id`].
pub fn group_announcement_request(
    state: &AccountState,
    action: &GroupMutation,
    edit_time: u32,
    source_id: &str,
    data_id: &str,
) -> Result<GroupRpc> {
    state.validate()?;
    action.validate(&state.own_username)?;
    let GroupMutation::SetAnnouncement { group_id, text } = action else {
        bail!("invalid_group_operation");
    };
    let hex32 =
        |id: &str| id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    ensure!(
        hex32(source_id) && hex32(data_id),
        "invalid_group_operation"
    );
    let escape = |value: &str| quick_xml::escape::escape(value).into_owned();
    let xml = format!(
        "<group_notice_item><edittime>{edit_time}</edittime><source><tousr>{}</tousr>\
         <fromusr>{}</fromusr><sourceid>{source_id}</sourceid></source><datalist count=\"1\">\
         <dataitem datatype=\"1\" dataid=\"{data_id}\" htmlid=\"-1\"><datadesc>{}</datadesc>\
         </dataitem></datalist></group_notice_item>",
        escape(group_id),
        escape(&state.own_username),
        escape(text),
    );
    Ok(GroupRpc {
        cgi: 993,
        path: "/cgi-bin/micromsg-bin/setchatroomannouncement".into(),
        opcode: None,
        body: p::message(&[
            p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
            p::bytes(2, group_id.as_bytes()),
            p::bytes(3, text.as_bytes()),
            p::bytes(5, xml.as_bytes()),
            p::uint(6, 0),
            p::uint(8, 1),
        ])?,
    })
}

/// Steps are separate requests. An uncertain step must stop the entire flow.
/// A known cleanup rejection can be retained while a later quit is attempted.
pub fn group_mutation_requests(
    state: &AccountState,
    action: &GroupMutation,
    minimized: bool,
) -> Result<Vec<GroupRpc>> {
    state.validate()?;
    action.validate(&state.own_username)?;
    let target = action.target().unwrap_or_default();
    let base = || wire::base_request(&state.device, state.uin, 0);
    let rpc = |cgi, path: &str, body| GroupRpc {
        cgi,
        path: path.into(),
        opcode: None,
        body,
    };
    Ok(match action {
        GroupMutation::Pin { .. }
        | GroupMutation::Remark { .. }
        | GroupMutation::SaveToContacts { .. } => bail!("contact_snapshot_required"),
        // Needs the clock and fresh IDs: use group_announcement_request.
        GroupMutation::SetAnnouncement { .. } => bail!("invalid_group_operation"),
        GroupMutation::Create { members, name } => {
            let mut fields = vec![
                p::bytes(1, &base()?),
                p::bytes(2, &sk(name.as_deref().unwrap_or_default())),
                p::uint(3, members.len() as u64),
            ];
            fields.extend(members.iter().map(|m| p::bytes(4, &p::bytes(1, &sk(m)))));
            vec![rpc(
                119,
                "/cgi-bin/micromsg-bin/createchatroom",
                p::message(&fields)?,
            )]
        }
        GroupMutation::AddMembers { members, .. }
        | GroupMutation::RemoveMembers { members, .. } => {
            let add = matches!(action, GroupMutation::AddMembers { .. });
            let mut fields = vec![p::bytes(1, &base()?), p::uint(2, members.len() as u64)];
            fields.extend(members.iter().map(|m| p::bytes(3, &p::bytes(1, &sk(m)))));
            fields.push(p::bytes(
                4,
                &if add {
                    sk(target)
                } else {
                    target.as_bytes().to_vec()
                },
            ));
            if !add {
                fields.push(p::uint(5, 0));
            }
            vec![rpc(
                if add { 120 } else { 179 },
                if add {
                    "/cgi-bin/micromsg-bin/addchatroommember"
                } else {
                    "/cgi-bin/micromsg-bin/delchatroommember"
                },
                p::message(&fields)?,
            )]
        }
        GroupMutation::Rename { name, .. } => vec![oplog(
            27,
            p::message(&[p::bytes(1, &sk(target)), p::bytes(2, &sk(name))])?,
        )?],
        GroupMutation::Leave { .. } => vec![
            oplog(4, p::bytes(1, &sk(target)))?,
            oplog(7, p::bytes(1, &sk(target)))?,
            oplog(
                16,
                p::message(&[
                    p::bytes(1, &sk(target)),
                    p::bytes(2, &sk(&state.own_username)),
                ])?,
            )?,
        ],
        GroupMutation::MyName { display_name, .. } => vec![oplog(
            48,
            p::message(&[
                p::bytes(1, target.as_bytes()),
                p::bytes(2, state.own_username.as_bytes()),
                p::bytes(3, display_name.as_bytes()),
            ])?,
        )?],
        GroupMutation::ClearAnnouncement { .. } => vec![rpc(
            993,
            "/cgi-bin/micromsg-bin/setchatroomannouncement",
            p::message(&[
                p::bytes(1, &base()?),
                p::bytes(2, target.as_bytes()),
                p::bytes(3, b""),
                p::bytes(5, b""),
                p::uint(8, 1),
            ])?,
        )],
        GroupMutation::Mute { .. } | GroupMutation::Fold { .. }
            if !target.ends_with("@chatroom") =>
        {
            bail!("contact_snapshot_required")
        }
        // Folding a pinned group also unpins it with a full-contact write:
        // build that with contact_folding_requests.
        GroupMutation::Fold { folded, .. } => {
            vec![thread_fold::chat_room_msg_box(target, *folded)?]
        }
        GroupMutation::Mute { muted, .. } => {
            let mut out = vec![oplog(
                20,
                p::message(&[p::bytes(1, &sk(target)), p::uint(2, u64::from(!muted))])?,
            )?];
            if !muted && minimized {
                out.push(oplog(
                    74,
                    p::message(&[p::bytes(1, &sk(target)), p::uint(2, 0)])?,
                )?);
            }
            out
        }
    })
}
/// Recover a valid create identity even when another success field is malformed.
/// This is evidence for review, never permission to repeat the creation.
pub fn observed_created_group(raw: &[u8]) -> Option<String> {
    let fields = p::decode(raw).ok()?;
    let id = text_field(&fields, 7).ok()?;
    group(&id).ok()?;
    Some(id)
}
pub fn decode_group_mutation(
    rpc: &GroupRpc,
    raw: &[u8],
    requested: &[String],
) -> Result<GroupMutationReply> {
    let f = p::decode(raw)?;
    let mut out = GroupMutationReply {
        service_code: 0,
        command_results: vec![],
        group_id: None,
        name: None,
        name_initials: None,
        name_pinyin: None,
        members: vec![],
        declared_count: None,
        accepted: false,
        uncertain: false,
    };
    if rpc.cgi == 681 {
        out.service_code = signed(p::scalar(&f, 1)?)?;
        if out.service_code != 0 {
            out.uncertain = out.service_code == -433;
            return Ok(out);
        }
        let ret = p::decode(p::data(&f, 2)?)?;
        let count = u32_field(&ret, 1)?;
        let mut values = vec![];
        for field in ret.iter().filter(|f| f.number == 2) {
            match &field.value {
                p::Value::Bytes(bytes) => {
                    let mut at = 0;
                    while at < bytes.len() {
                        values.push(signed(p::read_varint(bytes, &mut at)?)?);
                    }
                }
                p::Value::Varint(value) => values.push(signed(*value)?),
                _ => bail!("invalid_group_response"),
            }
        }
        ensure!(
            count == 1 && values.len() == 1,
            "invalid_group_result_count"
        );
        out.accepted = values[0] == 0;
        out.uncertain = values[0] == -433;
        out.command_results = values;
        return Ok(out);
    }
    out.service_code = p::base_code(&f)?;
    if rpc.cgi == 119 {
        out.group_id = observed_created_group(raw);
    }
    if out.service_code != 0 {
        out.uncertain = out.service_code == -433;
        return Ok(out);
    }
    if rpc.cgi == 993 {
        out.accepted = true;
        return Ok(out);
    }
    let create = rpc.cgi == 119;
    let remove = rpc.cgi == 179;
    ensure!(create || remove || rpc.cgi == 120, "invalid_group_rpc");
    out.declared_count = Some(u32_field(&f, if create { 5 } else { 2 })?);
    if create {
        ensure!(out.group_id.is_some(), "missing_created_group");
        out.name = Some(text_field(&f, 2)?);
        out.name_initials = Some(text_field(&f, 3)?);
        out.name_pinyin = Some(text_field(&f, 4)?);
        p::unbuffer(p::data(&f, 8)?)?;
    }
    let mut seen = HashSet::new();
    for field in f.iter().filter(|x| x.number == if create { 6 } else { 3 }) {
        let p::Value::Bytes(bytes) = &field.value else {
            bail!("invalid_group_member_reply")
        };
        let m = p::decode(bytes)?;
        let username = text_field(&m, 1)?;
        ensure!(
            requested.contains(&username) && seen.insert(username.clone()),
            "foreign_group_member_reply"
        );
        let (status, nickname) = if remove {
            (None, None)
        } else {
            for n in [3, 4, 5, 9, 10, 11] {
                text_field(&m, n)?;
            }
            signed(p::scalar(&m, 6)?)?;
            u32_field(&m, 12)?;
            (Some(u32_field(&m, 2)?), Some(text_field(&m, 3)?))
        };
        out.members.push(GroupMemberResult {
            username,
            status,
            nickname,
        });
    }
    // Acceptance and completeness remain distinct. Preserve unknown statuses,
    // subsets and count-like values rather than inventing missing successes.
    out.accepted = true;
    Ok(out)
}
/// Decode server-supplied nickname pinyin (`MemberResp` fields 4 and 5) from an
/// accepted `CreateChatRoom` (CGI 119) or `AddChatRoomMember` (CGI 120) reply.
/// Returns an empty list for other group RPCs or non-zero service codes.
pub fn decode_group_member_pinyin(
    rpc: &GroupRpc,
    raw: &[u8],
    requested: &[String],
) -> Result<Vec<GroupMemberPinyin>> {
    if !matches!(rpc.cgi, 119 | 120) {
        return Ok(Vec::new());
    }
    let f = p::decode(raw)?;
    if p::base_code(&f)? != 0 {
        return Ok(Vec::new());
    }
    let create = rpc.cgi == 119;
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for field in f.iter().filter(|x| x.number == if create { 6 } else { 3 }) {
        let p::Value::Bytes(bytes) = &field.value else {
            bail!("invalid_group_member_reply")
        };
        let m = p::decode(bytes)?;
        let username = text_field(&m, 1)?;
        ensure!(
            requested.contains(&username) && seen.insert(username.clone()),
            "foreign_group_member_reply"
        );
        for n in [3, 9, 10, 11] {
            text_field(&m, n)?;
        }
        let nickname_initials = text_field(&m, 4)?;
        let nickname_pinyin = text_field(&m, 5)?;
        signed(p::scalar(&m, 6)?)?;
        u32_field(&m, 12)?;
        u32_field(&m, 2)?;
        out.push(GroupMemberPinyin {
            username,
            nickname_initials,
            nickname_pinyin,
        });
    }
    Ok(out)
}
pub(crate) fn validate_group_rpc(request: &GroupRpc) -> Result<()> {
    ensure!(
        matches!(request.cgi, 119 | 120 | 179 | 681 | 993),
        "invalid_group_rpc"
    );
    let expected = match request.cgi {
        119 => "createchatroom",
        120 => "addchatroommember",
        179 => "delchatroommember",
        681 => "oplog",
        _ => "setchatroomannouncement",
    };
    ensure!(
        request.path == format!("/cgi-bin/micromsg-bin/{expected}"),
        "invalid_group_rpc"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn member(id: &str, status: u32) -> Vec<u8> {
        let mut f = vec![
            p::bytes(1, &sk(id)),
            p::uint(2, status.into()),
            p::int32(6, 0),
            p::uint(12, 1),
        ];
        for n in [3, 4, 5, 9, 10, 11] {
            f.push(p::bytes(n, &sk("")));
        }
        p::message(&f).unwrap()
    }
    #[test]
    fn pinning_full_contact_preserves_unknown_fields_and_uses_u64_secondary_mask() {
        fn record(name: &str, flag: u32, secondary: u32) -> ContactRecord {
            let mut fields = vec![
                p::bytes(1, &sk(name)),
                p::uint(7, u32::MAX.into()),
                p::uint(8, flag.into()),
                p::uint(82, u32::MAX.into()),
                p::uint(83, secondary.into()),
                p::bytes(123, b"untouched"),
            ];
            for n in [2, 3, 4, 10, 11, 12] {
                fields.push(p::bytes(n, &sk("")));
            }
            for n in [5, 9, 13, 14] {
                fields.push(p::uint(n, 0));
            }
            fields.push(p::bytes(6, &p::buffer(b"")));
            wire::decode_contact_record(&p::message(&fields).unwrap()).unwrap()
        }
        fn payload(rpc: &GroupRpc) -> Vec<p::Field> {
            assert_eq!(rpc.cgi, 681);
            assert_eq!(rpc.path, "/cgi-bin/micromsg-bin/oplog");
            let outer = p::decode(&rpc.body).unwrap();
            let list = p::decode(p::data(&outer, 1).unwrap()).unwrap();
            assert_eq!(p::scalar(&list, 1).unwrap(), 1);
            let item = p::decode(p::data(&list, 2).unwrap()).unwrap();
            assert_eq!(p::scalar(&item, 1).unwrap(), u64::from(rpc.opcode.unwrap()));
            p::decode(&p::unbuffer(p::data(&item, 2).unwrap()).unwrap()).unwrap()
        }
        for (name, baseline, secondary, pinned, expected, steps) in [
            ("peer", 0x421, 0x400, true, 0xc21, 1),
            ("peer", 0xe21, 0x400, false, 0x621, 1),
            // Direct folded state is in the secondary flags. Pinning preserves
            // those bytes while clearing these primary bits, as Linux does.
            ("peer", 0x10000081, 0x480, true, 0x801, 1),
            ("room@chatroom", 0x10000082, 0x400, true, 0x802, 2),
            ("room@chatroom", 0x10000882, 0x400, false, 0x10000082, 1),
        ] {
            let source = record(name, baseline, secondary);
            let requests = contact_pinning_requests(&source, pinned).unwrap();
            assert_eq!(requests.len(), steps);
            if steps == 2 {
                assert_eq!(requests[0].opcode, Some(74));
                let fields = payload(&requests[0]);
                assert_eq!(text_field(&fields, 1).unwrap(), name);
                assert_eq!(p::scalar(&fields, 2).unwrap(), 0);
            }
            let fields = payload(requests.last().unwrap());
            assert_eq!(requests.last().unwrap().opcode, Some(2));
            assert_eq!(p::scalar(&fields, 7).unwrap(), u64::from(u32::MAX));
            assert_eq!(p::scalar(&fields, 8).unwrap(), expected);
            assert_eq!(p::scalar(&fields, 82).unwrap(), u64::MAX);
            assert_eq!(p::scalar(&fields, 83).unwrap(), u64::from(secondary));
            assert_eq!(p::data(&fields, 123).unwrap(), b"untouched");
        }
        let mut missing = record("peer", 1, 0);
        missing.raw = p::message(
            &p::decode(&missing.raw)
                .unwrap()
                .into_iter()
                .filter(|f| f.number != 83)
                .map(|f| match f.value {
                    p::Value::Varint(n) => p::uint(f.number, n),
                    p::Value::Bytes(b) => p::bytes(f.number, &b),
                    _ => unreachable!(),
                })
                .collect::<Vec<_>>(),
        )
        .unwrap();
        assert!(contact_pinning_requests(&missing, true).is_err());
        let mut mismatch = record("peer", 1, 0);
        mismatch.username = "other".into();
        assert!(contact_pinning_requests(&mismatch, true).is_err());
        assert!(contact_pinning_requests(&record("peer", 0, 0), true).is_err());
    }
    #[test]
    fn packed_signed_results_and_uncertain_special_code() {
        let rpc = oplog(16, vec![]).unwrap();
        for n in [0, -1, -433, i32::MIN] {
            let raw = p::message(&[
                p::int32(1, 0),
                p::bytes(
                    2,
                    &p::message(&[
                        p::uint(1, 1),
                        p::bytes(2, &p::varint(n as i64 as u64)),
                        p::bytes(3, b""),
                    ])
                    .unwrap(),
                ),
            ])
            .unwrap();
            let out = decode_group_mutation(&rpc, &raw, &[]).unwrap();
            assert_eq!(out.command_results, [n]);
            assert_eq!(out.accepted, n == 0);
            assert_eq!(out.uncertain, n == -433);
        }
        assert!(decode_group_mutation(
            &rpc,
            &p::message(&[p::uint(1, 0), p::bytes(2, &p::uint(1, 1))]).unwrap(),
            &[]
        )
        .is_err());
    }
    #[test]
    fn create_preserves_partial_unknown_status_and_identity_on_malformed_member() {
        let rpc = GroupRpc {
            cgi: 119,
            path: String::new(),
            opcode: None,
            body: vec![],
        };
        let mut f = vec![
            p::bytes(1, &p::int32(1, 0)),
            p::uint(5, 17),
            p::bytes(7, &sk("synthetic@chatroom")),
            p::bytes(8, &p::uint(1, 0)),
        ];
        for n in [2, 3, 4] {
            f.push(p::bytes(n, &sk("")));
        }
        f.push(p::bytes(6, &member("peer", u32::MAX)));
        let raw = p::message(&f).unwrap();
        let out = decode_group_mutation(&rpc, &raw, &["peer".into()]).unwrap();
        assert!(out.accepted);
        assert_eq!(out.declared_count, Some(17));
        assert_eq!(out.members[0].status, Some(u32::MAX));
        f.push(p::bytes(6, &p::bytes(1, &sk("other"))));
        let bad = p::message(&f).unwrap();
        assert!(decode_group_mutation(&rpc, &bad, &["peer".into(), "other".into()]).is_err());
        assert_eq!(
            observed_created_group(&bad).as_deref(),
            Some("synthetic@chatroom")
        );
    }
    #[test]
    fn required_outer_wrappers_can_be_empty_but_cannot_be_missing() {
        let rpc = GroupRpc {
            cgi: 119,
            path: String::new(),
            opcode: None,
            body: vec![],
        };
        let mut member = vec![
            p::bytes(1, &sk("peer")),
            p::uint(2, 0),
            p::uint(6, 0),
            p::uint(12, 1),
        ];
        for n in [3, 4, 5, 9, 10, 11] {
            member.push(p::bytes(n, b""));
        }
        let f = [
            p::bytes(1, &p::int32(1, 0)),
            p::bytes(2, b""),
            p::bytes(3, b""),
            p::bytes(4, b""),
            p::uint(5, 1),
            p::bytes(6, &p::message(&member).unwrap()),
            p::bytes(7, &sk("room@chatroom")),
            p::bytes(8, &p::uint(1, 0)),
        ];
        assert!(
            decode_group_mutation(&rpc, &p::message(&f).unwrap(), &["peer".into()])
                .unwrap()
                .accepted
        );
        let missing = f
            .into_iter()
            .enumerate()
            .filter_map(|(i, f)| (i != 1).then_some(f))
            .collect::<Vec<_>>();
        assert!(
            decode_group_mutation(&rpc, &p::message(&missing).unwrap(), &["peer".into()]).is_err()
        );
    }
    #[test]
    fn decode_group_member_pinyin_extracts_fields_four_and_five() {
        let member_bytes = p::message(&[
            p::bytes(1, &sk("peer")),
            p::uint(2, 0),
            p::bytes(3, &sk("陈明")),
            p::bytes(4, &sk("CM")),
            p::bytes(5, &sk("chenming")),
            p::int32(6, 0),
            p::bytes(9, &sk("")),
            p::bytes(10, &sk("")),
            p::bytes(11, &sk("")),
            p::uint(12, 1),
        ])
        .unwrap();
        let create_rpc = GroupRpc {
            cgi: 119,
            path: "/cgi-bin/micromsg-bin/createchatroom".into(),
            opcode: None,
            body: vec![],
        };
        let create_raw = p::message(&[
            p::bytes(1, &p::int32(1, 0)),
            p::bytes(2, &sk("Team")),
            p::bytes(3, &sk("TEAM")),
            p::bytes(4, &sk("Team")),
            p::uint(5, 1),
            p::bytes(6, &member_bytes),
            p::bytes(7, &sk("room@chatroom")),
            p::bytes(8, &p::uint(1, 0)),
        ])
        .unwrap();
        assert_eq!(
            decode_group_member_pinyin(&create_rpc, &create_raw, &["peer".into()]).unwrap(),
            vec![GroupMemberPinyin {
                username: "peer".into(),
                nickname_initials: "CM".into(),
                nickname_pinyin: "chenming".into(),
            }]
        );
        let add_rpc = GroupRpc {
            cgi: 120,
            path: "/cgi-bin/micromsg-bin/addchatroommember".into(),
            opcode: None,
            body: vec![],
        };
        let add_raw = p::message(&[
            p::bytes(1, &p::int32(1, 0)),
            p::uint(2, 1),
            p::bytes(3, &member_bytes),
        ])
        .unwrap();
        assert_eq!(
            decode_group_member_pinyin(&add_rpc, &add_raw, &["peer".into()]).unwrap(),
            vec![GroupMemberPinyin {
                username: "peer".into(),
                nickname_initials: "CM".into(),
                nickname_pinyin: "chenming".into(),
            }]
        );
        let del_rpc = GroupRpc {
            cgi: 179,
            path: "/cgi-bin/micromsg-bin/delchatroommember".into(),
            opcode: None,
            body: vec![],
        };
        assert!(
            decode_group_member_pinyin(&del_rpc, &add_raw, &["peer".into()])
                .unwrap()
                .is_empty()
        );
    }

    /// Hand-written `ModContact` for a joined group (not produced by our
    /// encoder): fields 1-15 with an avatar buffer, a member count of 3 and
    /// one member entry, notify field 17, a 32-bit secondary mask and flags.
    const GROUP_RECORD: &[u8] = &[
        0x0a, 0x0c, 0x0a, 0x0a, b'r', b'@', b'c', b'h', b'a', b't', b'r', b'o', b'o',
        b'm', // 1
        0x12, 0x03, 0x0a, 0x01, b'G', // 2
        0x1a, 0x02, 0x0a, 0x00, // 3
        0x22, 0x02, 0x0a, 0x00, // 4
        0x28, 0x00, // 5
        0x32, 0x05, 0x08, 0x01, 0x12, 0x01, 0xff, // 6: buffer {1: 1, 2: ff}
        0x38, 0xff, 0xff, 0xff, 0xff, 0x0f, // 7: u32::MAX
        0x40, 0x82, 0x10, // 8: 0x802
        0x48, 0x00, // 9
        0x52, 0x02, 0x0a, 0x00, // 10
        0x5a, 0x02, 0x0a, 0x00, // 11
        0x62, 0x02, 0x0a, 0x00, // 12
        0x68, 0x00, // 13
        0x70, 0x03, // 14: 3 members
        0x7a, 0x03, 0x0a, 0x01, b'a', // 15: one member entry
        0x88, 0x01, 0x01, // 17
        0x90, 0x05, 0xff, 0xff, 0xff, 0xff, 0x0f, // 82: u32::MAX
        0x98, 0x05, 0x00, // 83
    ];
    fn mod_contact(rpc: &GroupRpc) -> Vec<u8> {
        assert_eq!((rpc.cgi, rpc.opcode), (681, Some(2)));
        assert_eq!(rpc.path, "/cgi-bin/micromsg-bin/oplog");
        let outer = p::decode(&rpc.body).unwrap();
        let list = p::decode(p::data(&outer, 1).unwrap()).unwrap();
        assert_eq!(p::scalar(&list, 1).unwrap(), 1);
        let item = p::decode(p::data(&list, 2).unwrap()).unwrap();
        assert_eq!(p::scalar(&item, 1).unwrap(), 2);
        p::unbuffer(p::data(&item, 2).unwrap()).unwrap()
    }
    /// Expected payload with fields 8, 10, 11 and 12 supplied by the caller.
    fn expected_group_write(flag: &[u8], remark: &[u8]) -> Vec<u8> {
        let mut out = GROUP_RECORD[..29].to_vec(); // fields 1-5
        out.extend([0x32, 0x02, 0x08, 0x00]); // 6: empty buffer
        out.extend([0x38, 0xff, 0xff, 0xff, 0xff, 0x0f, 0x40]); // 7, then the tag of 8
        out.extend(flag);
        out.extend([0x48, 0x00]); // 9
        out.extend(remark); // 10, 11, 12
        out.extend([0x68, 0x00, 0x70, 0x00]); // 13; 14 sent as 0; 15 left out
        out.extend([0x88, 0x01, 0x01]); // 17 copied
        out.extend([0x90, 0x05]); // 82: u64::MAX
        out.extend([0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01]);
        out.extend([0x98, 0x05, 0x00]); // 83 copied
        out
    }
    #[test]
    fn group_contact_writes_follow_the_linux_mod_contact_shape() {
        assert_eq!(GROUP_RECORD[29], 0x32);
        let record = wire::decode_contact_record(GROUP_RECORD).unwrap();
        let empty_remark = [
            0x52, 0x02, 0x0a, 0x00, 0x5a, 0x02, 0x0a, 0x00, 0x62, 0x02, 0x0a, 0x00,
        ];
        let save = |saved| GroupMutation::SaveToContacts {
            group_id: "r@chatroom".into(),
            saved,
        };
        let rpc = group_contact_request(&record, &save(true)).unwrap();
        assert_eq!(
            mod_contact(&rpc),
            expected_group_write(&[0x83, 0x10], &empty_remark)
        );
        let rpc = group_contact_request(&record, &save(false)).unwrap();
        assert_eq!(
            mod_contact(&rpc),
            expected_group_write(&[0x82, 0x10], &empty_remark)
        );

        let remark = GroupMutation::Remark {
            group_id: "r@chatroom".into(),
            remark: "Team".into(),
        };
        let rpc = group_contact_request(&record, &remark).unwrap();
        let mut fields = vec![0x52, 0x06, 0x0a, 0x04, b'T', b'e', b'a', b'm'];
        fields.extend([0x5a, 0x02, 0x0a, 0x00, 0x62, 0x02, 0x0a, 0x00]);
        assert_eq!(
            mod_contact(&rpc),
            expected_group_write(&[0x82, 0x10], &fields)
        );
        // Clearing sends the remark and its phonetic fields present but empty.
        let clear = GroupMutation::Remark {
            group_id: "r@chatroom".into(),
            remark: String::new(),
        };
        let rpc = group_contact_request(&record, &clear).unwrap();
        assert_eq!(
            mod_contact(&rpc),
            expected_group_write(&[0x82, 0x10], &empty_remark)
        );
    }
    #[test]
    fn group_contact_writes_reject_unsafe_input() {
        let record = wire::decode_contact_record(GROUP_RECORD).unwrap();
        let remark = |group: &str, text: &str| GroupMutation::Remark {
            group_id: group.into(),
            remark: text.into(),
        };
        for text in [" Team", "Team ", "a\nb", &"x".repeat(257)] {
            assert!(group_contact_request(&record, &remark("r@chatroom", text)).is_err());
            assert!(remark("r@chatroom", text).validate("wxid_self").is_err());
        }
        assert!(group_contact_request(&record, &remark("other@chatroom", "Team")).is_err());
        let rename = GroupMutation::Rename {
            group_id: "r@chatroom".into(),
            name: "Team".into(),
        };
        assert!(group_contact_request(&record, &rename).is_err());
        // Bit 0x2 marks a joined group; without it there is nothing to write.
        let mut left = GROUP_RECORD.to_vec();
        left[43] = 0x80;
        let left = wire::decode_contact_record(&left).unwrap();
        assert!(group_contact_request(&left, &remark("r@chatroom", "Team")).is_err());
        // A record without the member count (field 14) is incomplete.
        let mut partial = GROUP_RECORD.to_vec();
        assert_eq!(&partial[61..63], &[0x70, 0x03]);
        partial.drain(61..63);
        let partial = wire::decode_contact_record(&partial).unwrap();
        assert!(group_contact_request(&partial, &remark("r@chatroom", "Team")).is_err());
    }

    #[test]
    fn a_text_announcement_follows_the_linux_publisher() {
        let state = AccountState {
            schema: 1,
            device: crate::DeviceProfile {
                device_id: vec![b'A'; 16],
                device_type: "UnifiedPCLinux x86_64".into(),
                client_version: -227271398,
            },
            uin: 7,
            own_username: "wxid_self".into(),
            cookie: vec![1; 15],
            session_key: vec![1; 16],
            request_key: vec![2; 24],
            response_key: vec![3; 24],
            auto_auth_key: p::message(&[
                p::bytes(1, &p::buffer(b"a")),
                p::bytes(2, &p::buffer(b"b")),
            ])
            .unwrap(),
            key_info: vec![4; 180],
            database_password: vec![42; 32],
            auth_snapshot: Default::default(),
            long_host: "long.weixin.qq.com".into(),
            short_host: "short.weixin.qq.com".into(),
        };
        // MD5 computed outside this code.
        let source = group_announcement_source_id("r@chatroom", "wxid_self", 1_700_000_000_123_456);
        assert_eq!(source, "f8d1c4e8adf2a29b9488e8e1801a6da2");
        let action = GroupMutation::SetAnnouncement {
            group_id: "r@chatroom".into(),
            text: "Hike <Sat>\nBring water & snacks".into(),
        };
        let data = "0123456789abcdef0123456789abcdef";
        let rpc =
            group_announcement_request(&state, &action, 1_700_000_000, &source, data).unwrap();
        assert_eq!((rpc.cgi, rpc.opcode), (993, None));
        validate_group_rpc(&rpc).unwrap();
        let fields = p::decode(&rpc.body).unwrap();
        let numbers: Vec<u32> = fields.iter().map(|f| f.number).collect();
        assert_eq!(numbers, [1, 2, 3, 5, 6, 8]);
        assert_eq!(p::data(&fields, 2).unwrap(), b"r@chatroom");
        assert_eq!(
            p::data(&fields, 3).unwrap(),
            b"Hike <Sat>\nBring water & snacks"
        );
        // Typed out by hand from the Linux single-item text shape.
        let xml = "<group_notice_item><edittime>1700000000</edittime><source>\
            <tousr>r@chatroom</tousr><fromusr>wxid_self</fromusr>\
            <sourceid>f8d1c4e8adf2a29b9488e8e1801a6da2</sourceid></source>\
            <datalist count=\"1\"><dataitem datatype=\"1\" dataid=\"0123456789abcdef0123456789abcdef\" \
            htmlid=\"-1\"><datadesc>Hike &lt;Sat&gt;\nBring water &amp; snacks</datadesc></dataitem>\
            </datalist></group_notice_item>";
        assert_eq!(
            std::str::from_utf8(p::data(&fields, 5).unwrap()).unwrap(),
            xml
        );
        assert_eq!(p::scalar(&fields, 6).unwrap(), 0);
        assert_eq!(p::scalar(&fields, 8).unwrap(), 1);
        for text in ["", " Hike", "Hike\n", "a\tb", &"x".repeat(2001)] {
            let bad = GroupMutation::SetAnnouncement {
                group_id: "r@chatroom".into(),
                text: text.into(),
            };
            assert!(group_announcement_request(&state, &bad, 1, &source, data).is_err());
        }
        assert!(group_announcement_request(&state, &action, 1, "short", data).is_err());
        assert!(group_mutation_requests(&state, &action, false).is_err());
    }
}
