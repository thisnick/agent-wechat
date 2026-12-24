//! What a group's owner manages: who is an administrator (CGI 889 and 259)
//! and whether new members need approval (operation-log command 66).
//!
//! WeChat can accept a request without carrying it out, so read the group
//! again after each change.
use super::*;

/// The code that leaves open whether WeChat made the change, as for the other
/// group changes.
const UNCERTAIN: i32 = -433;
const JOIN_APPROVAL_OPCODE: u32 = 66;
/// The access type (contact field 56) of a group that approves new members.
const ACCESS_NEEDS_APPROVAL: u64 = 2;

/// Build the request that makes one member of a group an administrator
/// (CGI 889, `addchatroomadmin`) or takes the role away (CGI 259,
/// `delchatroomadmin`).
pub fn group_administrator_request(
    state: &AccountState,
    group_id: &str,
    member: &str,
    administrator: bool,
) -> Result<GroupRpc> {
    group(group_id)?;
    ordinary_identity(member)?;
    let (cgi, name) = if administrator {
        (889, "addchatroomadmin")
    } else {
        (259, "delchatroomadmin")
    };
    Ok(GroupRpc {
        cgi,
        path: format!("/cgi-bin/micromsg-bin/{name}"),
        opcode: None,
        body: p::message(&[
            p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
            p::bytes(2, group_id.as_bytes()),
            p::bytes(3, member.as_bytes()),
        ])?,
    })
}

/// Build the request that turns approval of new members on or off.
pub fn group_join_approval_request(group_id: &str, required: bool) -> Result<GroupRpc> {
    group(group_id)?;
    let access = if required { ACCESS_NEEDS_APPROVAL } else { 0 };
    oplog(
        JOIN_APPROVAL_OPCODE,
        p::message(&[
            p::bytes(1, group_id.as_bytes()),
            p::uint(2, access),
            p::uint(3, required.into()),
        ])?,
    )
}

/// Check the reply to [`group_administrator_request`] or
/// [`group_join_approval_request`]. A refusal is a [`ServiceRejected`], also
/// when only the change itself was refused inside a successful reply.
pub fn decode_group_administration(request: &GroupRpc, raw: &[u8]) -> Result<()> {
    let code = match (request.cgi, request.opcode) {
        (889 | 259, _) => {
            let code = p::base_code(&p::decode(raw)?)?;
            ensure!(code != UNCERTAIN, "group_administration_uncertain");
            code
        }
        (681, Some(JOIN_APPROVAL_OPCODE)) => {
            let reply = decode_group_mutation(request, raw, &[])?;
            ensure!(!reply.uncertain, "group_administration_uncertain");
            let results = [reply.service_code]
                .into_iter()
                .chain(reply.command_results);
            results.into_iter().find(|code| *code != 0).unwrap_or(0)
        }
        _ => bail!("invalid_group_rpc"),
    };
    ServiceRejected::check(Service::GroupAdministration, code)
}

/// Whether new members of a group need approval, from the access type in its
/// contact record (field 56). `None` when the record has another access type,
/// or none.
pub fn group_join_approval(access_type: Option<i64>) -> Option<bool> {
    match access_type.and_then(|value| u64::try_from(value).ok()) {
        Some(0) => Some(false),
        Some(ACCESS_NEEDS_APPROVAL) => Some(true),
        _ => None,
    }
}

/// [`group_join_approval`] of a group's contact record as WeChat sent it.
pub fn decode_group_join_approval(record: &[u8]) -> Result<Option<bool>> {
    let access = match p::optional(&p::decode(record)?, 56)? {
        Some(p::Value::Varint(value)) => i64::try_from(*value).ok(),
        // Protobuf leaves out a zero.
        None => Some(0),
        _ => bail!("invalid_group_access_type"),
    };
    Ok(group_join_approval(access))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(result: Result<()>) -> Option<i32> {
        result
            .err()
            .map(|error| ServiceRejected::find(&error).expect("a refusal").code)
    }

    fn state() -> AccountState {
        AccountState {
            schema: 1,
            device: DeviceProfile {
                device_id: vec![1; 16],
                device_type: "UnifiedPCLinux synthetic x86_64".into(),
                client_version: -227271398,
            },
            uin: 123,
            own_username: "self".into(),
            cookie: vec![],
            session_key: vec![6; 16],
            request_key: vec![7; 24],
            response_key: vec![8; 24],
            auto_auth_key: vec![],
            key_info: vec![],
            database_password: vec![],
            auth_snapshot: AuthSnapshot::default(),
            long_host: "long.weixin.qq.com".into(),
            short_host: "short.weixin.qq.com".into(),
        }
    }

    #[test]
    fn join_approval_requests_match_the_layout_wechat_accepts() {
        // Written out by hand from a request WeChat accepted, for "a@chatroom":
        // 1 { 1: 1, 2 { 1: 66, 2 { 1: 16, 2 { 1: group, 2: 2, 3: 1 } } } }.
        let on = [
            &[
                0x0a, 0x1c, 0x08, 0x01, 0x12, 0x18, 0x08, 0x42, 0x12, 0x14, 0x08, 0x10, 0x12, 0x10,
                0x0a, 0x0a,
            ][..],
            b"a@chatroom",
            &[0x10, 0x02, 0x18, 0x01],
        ]
        .concat();
        let request = group_join_approval_request("a@chatroom", true).unwrap();
        assert_eq!(request.body, on);
        assert_eq!((request.cgi, request.opcode), (681, Some(66)));
        let mut off = on;
        let end = off.len();
        off[end - 3] = 0;
        off[end - 1] = 0;
        let request = group_join_approval_request("a@chatroom", false).unwrap();
        assert_eq!(request.body, off);
        assert!(group_join_approval_request("peer", true).is_err());
    }

    #[test]
    fn a_refused_item_inside_a_successful_reply_is_a_refusal() {
        let request = group_join_approval_request("a@chatroom", true).unwrap();
        let check = |raw: &[u8]| code(decode_group_administration(&request, raw));
        // {1: 0, 2 {1: 1, 2: [0], 3: ""}}
        assert_eq!(check(&[8, 0, 0x12, 7, 8, 1, 0x12, 1, 0, 0x1a, 0]), None);
        // The same with the item status -1.
        let refused = [
            8, 0, 0x12, 16, 8, 1, 0x12, 10, 255, 255, 255, 255, 255, 255, 255, 255, 255, 1, 0x1a, 0,
        ];
        assert_eq!(check(&refused), Some(-1));
        // The whole request refused.
        assert_eq!(
            check(&[8, 255, 255, 255, 255, 255, 255, 255, 255, 255, 1]),
            Some(-1)
        );
        assert!(decode_group_administration(&request, &[8, 0]).is_err());
    }

    #[test]
    fn administrator_requests_name_the_group_and_one_member() {
        let state = state();
        for (administrator, cgi, name) in [
            (true, 889, "addchatroomadmin"),
            (false, 259, "delchatroomadmin"),
        ] {
            let request =
                group_administrator_request(&state, "a@chatroom", "peer", administrator).unwrap();
            assert_eq!(request.cgi, cgi);
            assert_eq!(request.path, format!("/cgi-bin/micromsg-bin/{name}"));
            validate_group_rpc(&request).unwrap();
            // After the base request: 2: group, 3: member.
            assert!(request.body.ends_with(b"\x12\x0aa@chatroom\x1a\x04peer"));
        }
        assert!(group_administrator_request(&state, "peer", "peer", true).is_err());
    }

    #[test]
    fn administrator_replies_carry_only_the_base_response() {
        for administrator in [true, false] {
            let request = GroupRpc {
                cgi: if administrator { 889 } else { 259 },
                path: String::new(),
                opcode: None,
                body: vec![],
            };
            let check = |raw: &[u8]| code(decode_group_administration(&request, raw));
            // {1 {1: 0, 2 {1: ""}}}
            assert_eq!(check(&[0x0a, 6, 8, 0, 0x12, 2, 0x0a, 0]), None);
            // {1 {1: -1}}
            let refused = [0x0a, 11, 8, 255, 255, 255, 255, 255, 255, 255, 255, 255, 1];
            assert_eq!(check(&refused), Some(-1));
            // {1 {1: -433}} may have been carried out, so it isn't a refusal.
            let uncertain = [0x0a, 11, 8, 207, 252, 255, 255, 255, 255, 255, 255, 255, 1];
            let error = decode_group_administration(&request, &uncertain).unwrap_err();
            assert!(ServiceRejected::find(&error).is_none());
        }
    }

    #[test]
    fn a_groups_record_says_whether_new_members_need_approval() {
        // Field 56 as a varint has the tag bytes C0 03.
        for (record, expected) in [
            (&[0xc0, 3, 2][..], Some(true)),
            (&[0xc0, 3, 0], Some(false)),
            (&[], Some(false)),
            (&[0xc0, 3, 1], None),
        ] {
            assert_eq!(decode_group_join_approval(record).unwrap(), expected);
        }
        assert_eq!(group_join_approval(None), None);
    }
}
