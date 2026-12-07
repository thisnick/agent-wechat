//! Ordinary Linux group mutations. Each call submits exactly once. The caller
//! must journal request admission and retain raw replies before decoding them.
use super::*;
use std::collections::HashSet;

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
    Mute {
        thread_id: String,
        muted: bool,
    },
    Pin {
        thread_id: String,
        pinned: bool,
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
impl GroupMutation {
    pub fn target(&self) -> Option<&str> {
        match self {
            Self::Create { .. } => None,
            Self::Mute { thread_id, .. } | Self::Pin { thread_id, .. } => Some(thread_id),
            Self::Rename { group_id, .. }
            | Self::Leave { group_id }
            | Self::AddMembers { group_id, .. }
            | Self::RemoveMembers { group_id, .. }
            | Self::MyName { group_id, .. }
            | Self::ClearAnnouncement { group_id } => Some(group_id),
        }
    }
    pub fn validate(&self, own: &str) -> Result<()> {
        ordinary_identity(own)?;
        if let Some(id) = self.target() {
            if matches!(self, Self::Mute { .. } | Self::Pin { .. }) && !id.ends_with("@chatroom") {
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
    let mut payload = Vec::new();
    let mut at = 0;
    while at < record.raw.len() {
        let start = at;
        let tag = p::read_varint(&record.raw, &mut at)?;
        match tag & 7 {
            0 => {
                p::read_varint(&record.raw, &mut at)?;
            }
            1 => {
                at = at
                    .checked_add(8)
                    .ok_or_else(|| anyhow::anyhow!("invalid_contact_snapshot"))?
            }
            2 => {
                let length = usize::try_from(p::read_varint(&record.raw, &mut at)?)?;
                at = at
                    .checked_add(length)
                    .ok_or_else(|| anyhow::anyhow!("invalid_contact_snapshot"))?;
            }
            5 => {
                at = at
                    .checked_add(4)
                    .ok_or_else(|| anyhow::anyhow!("invalid_contact_snapshot"))?
            }
            _ => bail!("invalid_contact_snapshot"),
        }
        ensure!(at <= record.raw.len(), "invalid_contact_snapshot");
        if tag >> 3 == 8 {
            payload.extend(p::uint(8, flag.into()));
        } else {
            payload.extend_from_slice(&record.raw[start..at]);
        }
    }
    oplog(2, payload)
}

/// Ordinary Linux pin/unpin copies the complete contact, changes primary bit
/// 0x800, and sends ModContact through oplog2. The secondary mask is a uint64.
/// A folded group is removed from its message box in a preceding oplog74 step.
pub fn contact_pinning_requests(record: &ContactRecord, pinned: bool) -> Result<Vec<GroupRpc>> {
    ordinary_identity(&record.username)?;
    let group = record.username.ends_with("@chatroom");
    ensure!(
        group || !record.username.contains('@'),
        "ordinary_contact_required"
    );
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
    let controlled = controlled_contact_fields(&record.raw)?;
    ensure!(
        p::scalar(&fields, 7)? == u64::from(u32::MAX)
            && !controlled.contains(&8)
            && !controlled.contains(&83),
        "contact_flags_unresolved"
    );
    let flag = u32::try_from(p::scalar(&fields, 8)?)?;
    ensure!(
        flag & if group { 2 } else { 1 } != 0,
        "ordinary_contact_required"
    );
    let secondary_mask = p::scalar(&fields, 82)?;
    ensure!(
        secondary_mask == u64::MAX || secondary_mask == u64::from(u32::MAX),
        "contact_flags_unresolved"
    );
    let secondary = u32::try_from(p::scalar(&fields, 83)?)?;
    let folded = if group {
        flag & 0x10000000 != 0
    } else {
        secondary & 0x80 != 0
    };
    let mut new_flag = (flag & !0x800) | if pinned { 0x800 } else { 0 };
    if pinned && folded {
        // This branch changes the primary flags only. The official producer
        // restores the prior secondary value, unlike notification unmute.
        new_flag &= !0x10000080;
    }
    let mut payload = Vec::new();
    let mut at = 0;
    while at < record.raw.len() {
        let start = at;
        let tag = p::read_varint(&record.raw, &mut at)?;
        match tag & 7 {
            0 => {
                p::read_varint(&record.raw, &mut at)?;
            }
            1 => {
                at = at
                    .checked_add(8)
                    .ok_or_else(|| anyhow::anyhow!("invalid_contact_snapshot"))?
            }
            2 => {
                let length = usize::try_from(p::read_varint(&record.raw, &mut at)?)?;
                at = at
                    .checked_add(length)
                    .ok_or_else(|| anyhow::anyhow!("invalid_contact_snapshot"))?;
            }
            5 => {
                at = at
                    .checked_add(4)
                    .ok_or_else(|| anyhow::anyhow!("invalid_contact_snapshot"))?
            }
            _ => bail!("invalid_contact_snapshot"),
        }
        ensure!(at <= record.raw.len(), "invalid_contact_snapshot");
        match tag >> 3 {
            7 => payload.extend(p::uint(7, u64::from(u32::MAX))),
            8 => payload.extend(p::uint(8, new_flag.into())),
            82 => payload.extend(p::uint(82, u64::MAX)),
            83 => payload.extend(p::uint(83, secondary.into())),
            _ => payload.extend_from_slice(&record.raw[start..at]),
        }
    }
    let mut requests = Vec::new();
    if group && pinned && folded {
        requests.push(oplog(
            74,
            p::message(&[p::bytes(1, &sk(&record.username)), p::uint(2, 0)])?,
        )?);
    }
    requests.push(oplog(2, payload)?);
    Ok(requests)
}

fn rewrite_chatroom_fields<F>(record: &ContactRecord, mut transform: F) -> Result<Vec<u8>>
where
    F: FnMut(u32, &[u8]) -> Result<Option<Vec<u8>>>,
{
    group(&record.username)?;
    ensure!(
        wire::decode_contact_record(&record.raw)?.username == record.username,
        "contact_identity_mismatch"
    );
    let mut payload = Vec::with_capacity(record.raw.len() + 32);
    let mut at = 0usize;
    while at < record.raw.len() {
        let start = at;
        let tag = p::read_varint(&record.raw, &mut at)?;
        match tag & 7 {
            0 => {
                p::read_varint(&record.raw, &mut at)?;
            }
            1 => {
                at = at
                    .checked_add(8)
                    .ok_or_else(|| anyhow::anyhow!("invalid_contact_snapshot"))?
            }
            2 => {
                let length = usize::try_from(p::read_varint(&record.raw, &mut at)?)?;
                at = at
                    .checked_add(length)
                    .ok_or_else(|| anyhow::anyhow!("invalid_contact_snapshot"))?;
            }
            5 => {
                at = at
                    .checked_add(4)
                    .ok_or_else(|| anyhow::anyhow!("invalid_contact_snapshot"))?
            }
            _ => bail!("invalid_contact_snapshot"),
        }
        ensure!(at <= record.raw.len(), "invalid_contact_snapshot");
        let field_number = u32::try_from(tag >> 3)?;
        if let Some(replacement) = transform(field_number, &record.raw[start..at])? {
            payload.extend_from_slice(&replacement);
        } else {
            payload.extend_from_slice(&record.raw[start..at]);
        }
    }
    Ok(payload)
}

/// Build an oplog2 (`ModContact`) CGI `681` request updating a group's local remark (field 10).
pub fn group_remark_oplog_request(record: &ContactRecord, remark: &str) -> Result<GroupRpc> {
    title(remark, true)?;
    let mut replaced = false;
    let remark_bytes = p::bytes(10, &sk(remark));
    let mut payload = rewrite_chatroom_fields(record, |number, _| {
        if number == 10 {
            replaced = true;
            Ok(Some(remark_bytes.clone()))
        } else {
            Ok(None)
        }
    })?;
    if !replaced {
        payload.extend_from_slice(&remark_bytes);
    }
    oplog(2, payload)
}

/// Build an oplog2 (`ModContact`) CGI `681` request toggling bit `0x1` (Save to Contacts)
/// on a `@chatroom` contact record while preserving all other fields.
pub fn group_save_to_contacts_oplog_request(
    record: &ContactRecord,
    saved: bool,
) -> Result<GroupRpc> {
    let fields = p::decode(&record.raw)?;
    let current_flag = match p::optional(&fields, 8)? {
        Some(p::Value::Varint(v)) => u32::try_from(*v)?,
        _ => bail!("contact_flags_unresolved"),
    };
    let next_flag = if saved {
        current_flag | 0x1
    } else {
        current_flag & !0x1
    };
    let current_mask = match p::optional(&fields, 7)? {
        Some(p::Value::Varint(v)) => u32::try_from(*v).unwrap_or(u32::MAX),
        _ => u32::MAX,
    };
    let next_mask = current_mask | 0x1;

    let mut replaced_mask = false;
    let mut replaced_flag = false;
    let mut payload = rewrite_chatroom_fields(record, |number, _| match number {
        7 => {
            replaced_mask = true;
            Ok(Some(p::uint(7, u64::from(next_mask))))
        }
        8 => {
            replaced_flag = true;
            Ok(Some(p::uint(8, u64::from(next_flag))))
        }
        _ => Ok(None),
    })?;
    if !replaced_mask {
        payload.extend_from_slice(&p::uint(7, u64::from(next_mask)));
    }
    if !replaced_flag {
        payload.extend_from_slice(&p::uint(8, u64::from(next_flag)));
    }
    oplog(2, payload)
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
        GroupMutation::Pin { .. } => bail!("contact_snapshot_required"),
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
        GroupMutation::Mute { .. } if !target.ends_with("@chatroom") => {
            bail!("contact_snapshot_required")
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

    #[test]
    fn group_remark_and_save_to_contacts_oplogs_preserve_other_fields() {
        let raw = p::message(&[
            p::bytes(1, &sk("room@chatroom")),
            p::bytes(2, &sk("Original Group")),
            p::uint(7, u64::from(u32::MAX)),
            p::uint(8, 0x800),
        ])
        .unwrap();
        let record = ContactRecord {
            username: "room@chatroom".into(),
            nickname: Some("Original Group".into()),
            remark: None,
            alias: None,
            large_avatar_url: None,
            small_avatar_url: None,
            raw,
        };

        let remark_rpc = group_remark_oplog_request(&record, "Team Room").unwrap();
        validate_group_rpc(&remark_rpc).unwrap();
        assert_eq!(remark_rpc.opcode, Some(2));

        let save_rpc = group_save_to_contacts_oplog_request(&record, true).unwrap();
        validate_group_rpc(&save_rpc).unwrap();
        let outer = p::decode(&save_rpc.body).unwrap();
        let list = p::decode(p::data(&outer, 1).unwrap()).unwrap();
        let item = p::decode(p::data(&list, 2).unwrap()).unwrap();
        let mod_contact = p::decode(&p::unbuffer(p::data(&item, 2).unwrap()).unwrap()).unwrap();
        assert_eq!(p::scalar(&mod_contact, 8).unwrap(), 0x801);
    }
}
