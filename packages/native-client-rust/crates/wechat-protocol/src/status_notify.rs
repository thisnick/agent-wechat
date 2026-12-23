//! One-attempt native read-session notifications for the supported profile.
//!
//! This reports an entire conversation through a caller-frozen boundary. It is
//! deliberately separate from an exact set of locally read message IDs. The
//! caller must journal admission and an uncertain outcome before retrying could
//! be considered; an I/O error is never permission to submit it again.
use super::*;

pub(crate) const CGI: u16 = 251;
pub(crate) const PATH: &str = "/cgi-bin/micromsg-bin/statusnotify";
const CODE_READ_SESSION: u64 = 1;
const CODE_FUNCTION: u64 = 7;
const FUNCTION_LAST_MESSAGE: &[u8] = b"lastMessage";
const FUNCTION_MOMENTS_UNREAD_MSG_STATUS: &[u8] = b"MomentsUnreadMsgStatus";

/// `statusnotify` opcode for marking a conversation unread across devices.
pub const STATUS_NOTIFY_CODE_MARK_UNREAD: u64 = 13;
/// `statusnotify` opcode for closing an active migration session.
pub const STATUS_NOTIFY_CODE_MIGRATE_CLOSE: u64 = 19;
/// `statusnotify` opcode for pausing an active migration session.
pub const STATUS_NOTIFY_CODE_MIGRATE_PAUSE: u64 = 20;

/// Frozen conversation read-session notification boundary for `statusnotify`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionReadNotification {
    /// Target peer or group username.
    pub peer_username: String,
    /// Decimal server message ID of the last read message.
    pub last_message_server_id: String,
    /// Creation timestamp (Unix seconds) of that message.
    pub last_message_create_time: u32,
    /// A stable request identity retained with the durable frozen boundary.
    pub client_message_id: String,
}

/// Cross-device Moments notice read notification for `statusnotify` (opcode 7).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MomentNoticesReadNotification {
    /// Highest `create_time` (Unix seconds) among stored Moments notices
    /// marked read. Must be nonzero.
    pub max_create_time: u32,
    /// Request identity sent in `StatusNotifyRequest.ClientMsgId`.
    pub client_message_id: String,
}

/// Cross-device mark-conversation-unread notification for `statusnotify` (opcode 13).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadMarkUnreadNotification {
    /// Target peer or group username (must not match the signed-in account).
    pub peer_username: String,
    /// Stable request identity sent in `StatusNotifyRequest.ClientMsgId`.
    pub client_message_id: String,
}

/// Chat migration lifecycle notification for `statusnotify` (opcodes 19 and 20).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MigrationStatusNotification {
    /// Migration status opcode: [`STATUS_NOTIFY_CODE_MIGRATE_CLOSE`] (19) or
    /// [`STATUS_NOTIFY_CODE_MIGRATE_PAUSE`] (20).
    pub code: u64,
    /// Optional server session ID sent when pausing (`code == 20`).
    pub server_id: Option<String>,
    /// Stable request identity sent in `StatusNotifyRequest.ClientMsgId`.
    pub client_message_id: String,
}

/// Decoded response from `statusnotify`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionReadReply {
    /// Service return code from `BaseResponse`.
    pub service_code: i32,
    /// Whether `service_code == 0`.
    pub accepted: bool,
}

fn bounded_identity(value: &str, max: usize) -> bool {
    !value.is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}

fn encode_request(
    state: &AccountState,
    code: u64,
    to_username: &str,
    client_message_id: &str,
    function_name: &[u8],
    function_arg: &[u8],
) -> Result<Vec<u8>> {
    state.validate()?;
    ensure!(
        bounded_identity(&state.own_username, 256)
            && bounded_identity(to_username, 512)
            && bounded_identity(client_message_id, 256),
        "Invalid read notification identity"
    );
    p::message(&[
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::uint(2, code),
        p::bytes(3, state.own_username.as_bytes()),
        p::bytes(4, to_username.as_bytes()),
        p::bytes(5, client_message_id.as_bytes()),
        p::bytes(
            8,
            &p::message(&[p::bytes(1, function_name), p::bytes(2, function_arg)])?,
        ),
    ])
}

pub(crate) fn request(
    state: &AccountState,
    notification: &SessionReadNotification,
) -> Result<Vec<u8>> {
    let id = notification.last_message_server_id.parse::<u64>();
    ensure!(
        id.is_ok_and(|id| id != 0 && id.to_string() == notification.last_message_server_id)
            && notification.last_message_create_time != 0,
        "Invalid read notification boundary"
    );
    let argument = serde_json::to_vec(&serde_json::json!({
        "messageSvrId": notification.last_message_server_id,
        "MsgCreateTime": notification.last_message_create_time.to_string(),
    }))?;
    encode_request(
        state,
        CODE_READ_SESSION,
        &notification.peer_username,
        &notification.client_message_id,
        FUNCTION_LAST_MESSAGE,
        &argument,
    )
}

pub(crate) fn moment_notices_read_request(
    state: &AccountState,
    notification: &MomentNoticesReadNotification,
) -> Result<Vec<u8>> {
    ensure!(
        notification.max_create_time != 0,
        "Invalid read notification boundary"
    );
    let argument = notification.max_create_time.to_string();
    encode_request(
        state,
        CODE_FUNCTION,
        &state.own_username,
        &notification.client_message_id,
        FUNCTION_MOMENTS_UNREAD_MSG_STATUS,
        argument.as_bytes(),
    )
}

pub(crate) fn mark_unread_request(
    state: &AccountState,
    notification: &ThreadMarkUnreadNotification,
) -> Result<Vec<u8>> {
    state.validate()?;
    let peer = notification.peer_username.trim();
    ensure!(
        bounded_identity(&state.own_username, 256)
            && bounded_identity(peer, 512)
            && !peer.chars().any(char::is_whitespace)
            && !peer.eq_ignore_ascii_case(&state.own_username)
            && bounded_identity(&notification.client_message_id, 256),
        "Invalid mark-unread notification identity"
    );
    p::message(&[
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::uint(2, STATUS_NOTIFY_CODE_MARK_UNREAD),
        p::bytes(3, state.own_username.as_bytes()),
        p::bytes(4, peer.as_bytes()),
        p::bytes(5, notification.client_message_id.as_bytes()),
    ])
}

pub(crate) fn migration_status_request(
    state: &AccountState,
    notification: &MigrationStatusNotification,
) -> Result<Vec<u8>> {
    state.validate()?;
    ensure!(
        notification.code == STATUS_NOTIFY_CODE_MIGRATE_CLOSE
            || notification.code == STATUS_NOTIFY_CODE_MIGRATE_PAUSE,
        "Unsupported migration status notification code"
    );
    ensure!(
        bounded_identity(&state.own_username, 256)
            && bounded_identity(&notification.client_message_id, 256),
        "Invalid migration status notification identity"
    );
    let mut fields = vec![
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::uint(2, notification.code),
        p::bytes(3, state.own_username.as_bytes()),
        p::bytes(4, state.own_username.as_bytes()),
        p::bytes(5, notification.client_message_id.as_bytes()),
    ];
    if notification.code == STATUS_NOTIFY_CODE_MIGRATE_PAUSE {
        if let Some(sid) = notification
            .server_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            ensure!(bounded_identity(sid, 256), "Invalid migration server ID");
            let func = p::message(&[p::bytes(1, b"server_id"), p::bytes(2, sid.as_bytes())])?;
            fields.push(p::bytes(6, &func));
        }
    }
    p::message(&fields)
}

pub(crate) fn response(bytes: &[u8]) -> Result<SessionReadReply> {
    let fields = p::decode(bytes)?;
    let base = p::decode(p::data(&fields, 1)?)?;
    let raw = p::scalar(&base, 1)?;
    let code = raw as u32 as i32;
    ensure!(
        raw <= u32::MAX as u64 || raw == code as i64 as u64,
        "Invalid read notification response status"
    );
    Ok(SessionReadReply {
        service_code: code,
        accepted: code == 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> AccountState {
        AccountState {
            schema: 1,
            device: DeviceProfile {
                device_id: b"0123456789abcdef".to_vec(),
                device_type: "UnifiedPCLinux x86_64".into(),
                client_version: -227271398,
            },
            uin: 42,
            own_username: "synthetic_user".into(),
            cookie: vec![],
            session_key: vec![1; 16],
            request_key: vec![2; 24],
            response_key: vec![3; 24],
            auto_auth_key: vec![4; 16],
            key_info: vec![],
            database_password: vec![],
            auth_snapshot: Default::default(),
            long_host: "long.weixin.qq.com".into(),
            short_host: "short.weixin.qq.com".into(),
        }
    }

    fn notification() -> SessionReadNotification {
        SessionReadNotification {
            peer_username: "synthetic_room@chatroom".into(),
            last_message_server_id: u64::MAX.to_string(),
            last_message_create_time: 1_800_000_000,
            client_message_id: "read-fixture-stable-id".into(),
        }
    }

    #[test]
    fn read_session_uses_proven_fields_and_lossless_boundary_strings() {
        assert_eq!(CGI, 251);
        assert_eq!(PATH, "/cgi-bin/micromsg-bin/statusnotify");
        let input = notification();
        let body = request(&state(), &input).unwrap();
        assert_eq!(body, request(&state(), &input).unwrap());
        let outer = p::decode(&body).unwrap();
        assert_eq!(
            outer.iter().map(|field| field.number).collect::<Vec<_>>(),
            [1, 2, 3, 4, 5, 8]
        );
        let base = p::decode(p::data(&outer, 1).unwrap()).unwrap();
        assert_eq!(p::scalar(&base, 2).unwrap(), 42);
        assert_eq!(p::scalar(&outer, 2).unwrap(), 1);
        assert_eq!(p::data(&outer, 3).unwrap(), b"synthetic_user");
        assert_eq!(p::data(&outer, 4).unwrap(), b"synthetic_room@chatroom");
        assert_eq!(p::data(&outer, 5).unwrap(), b"read-fixture-stable-id");
        let extra = p::decode(p::data(&outer, 8).unwrap()).unwrap();
        assert_eq!(p::data(&extra, 1).unwrap(), b"lastMessage");
        let argument: serde_json::Value =
            serde_json::from_slice(p::data(&extra, 2).unwrap()).unwrap();
        assert_eq!(argument["messageSvrId"], u64::MAX.to_string());
        assert_eq!(argument["MsgCreateTime"], "1800000000");
    }

    #[test]
    fn malformed_boundaries_and_identities_fail_before_transport() {
        for id in ["", "0", "-1", "01", " 1", "+1", "18446744073709551616"] {
            let mut input = notification();
            input.last_message_server_id = id.into();
            assert!(request(&state(), &input).is_err());
        }
        for value in [String::new(), "peer\nother".into(), "x".repeat(513)] {
            let mut input = notification();
            input.peer_username = value;
            assert!(request(&state(), &input).is_err());
        }
        let mut input = notification();
        input.last_message_create_time = 0;
        assert!(request(&state(), &input).is_err());
        let mut input = notification();
        input.client_message_id.clear();
        assert!(request(&state(), &input).is_err());
        let mut invalid = state();
        invalid.uin = 0;
        assert!(request(&invalid, &notification()).is_err());
    }

    #[test]
    fn reply_preserves_rejection_and_requires_unique_initialized_base_status() {
        assert!(response(&p::bytes(1, &p::uint(1, 0))).unwrap().accepted);
        let rejected = response(&p::bytes(1, &p::int32(1, -13))).unwrap();
        assert_eq!(rejected.service_code, -13);
        assert!(!rejected.accepted);
        for invalid in [
            vec![],
            p::bytes(1, &[]),
            p::uint(1, 0),
            p::bytes(1, &p::uint(1, 1u64 << 32)),
            [p::bytes(1, &p::uint(1, 0)), p::bytes(1, &p::uint(1, 0))].concat(),
        ] {
            assert!(response(&invalid).is_err());
        }
        // Hand-encoded StatusNotifyResponse fixtures (not produced by our encoder):
        // BaseResponse { Ret = 0 } and BaseResponse { Ret = -13 }.
        let accepted_wire = [0x0a, 0x02, 0x08, 0x00];
        assert_eq!(
            response(&accepted_wire).unwrap(),
            SessionReadReply {
                service_code: 0,
                accepted: true,
            }
        );
        let rejected_wire = [
            0x0a, 0x0b, 0x08, 0xf3, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01,
        ];
        assert_eq!(
            response(&rejected_wire).unwrap(),
            SessionReadReply {
                service_code: -13,
                accepted: false,
            }
        );
    }

    #[test]
    fn moment_notices_read_encodes_opcode_7_and_matches_hand_built_function_wire() {
        let input = MomentNoticesReadNotification {
            max_create_time: 1_790_000_500,
            client_message_id: "MomentsUnreadMsgStatus:1790000500".into(),
        };
        let body = moment_notices_read_request(&state(), &input).unwrap();
        let outer = p::decode(&body).unwrap();
        assert_eq!(
            outer.iter().map(|field| field.number).collect::<Vec<_>>(),
            [1, 2, 3, 4, 5, 8]
        );
        let base = p::decode(p::data(&outer, 1).unwrap()).unwrap();
        assert_eq!(p::scalar(&base, 2).unwrap(), 42);
        assert_eq!(p::scalar(&outer, 2).unwrap(), 7);
        assert_eq!(p::data(&outer, 3).unwrap(), b"synthetic_user");
        assert_eq!(p::data(&outer, 4).unwrap(), b"synthetic_user");
        assert_eq!(
            p::data(&outer, 5).unwrap(),
            b"MomentsUnreadMsgStatus:1790000500"
        );
        // Independently hand-encoded StatusNotifyFunction:
        // field 1 (wire 2, len 22): "MomentsUnreadMsgStatus"
        // field 2 (wire 2, len 10): "1790000500"
        let mut expected_function = vec![0x0a, 22];
        expected_function.extend_from_slice(b"MomentsUnreadMsgStatus");
        expected_function.extend_from_slice(&[0x12, 10]);
        expected_function.extend_from_slice(b"1790000500");
        assert_eq!(p::data(&outer, 8).unwrap(), expected_function.as_slice());
    }

    #[test]
    fn moment_notices_read_rejects_zero_cutoff_and_invalid_identities() {
        let valid = MomentNoticesReadNotification {
            max_create_time: 1_790_000_500,
            client_message_id: "MomentsUnreadMsgStatus:1790000500".into(),
        };
        let mut zero = valid.clone();
        zero.max_create_time = 0;
        assert!(moment_notices_read_request(&state(), &zero).is_err());
        for bad_id in [String::new(), "bad\nid".into(), "x".repeat(257)] {
            let mut input = valid.clone();
            input.client_message_id = bad_id;
            assert!(moment_notices_read_request(&state(), &input).is_err());
        }
        let mut invalid_state = state();
        invalid_state.uin = 0;
        assert!(moment_notices_read_request(&invalid_state, &valid).is_err());
        let mut empty_user = state();
        empty_user.own_username.clear();
        assert!(moment_notices_read_request(&empty_user, &valid).is_err());
    }

    #[test]
    fn mark_unread_encodes_opcode_13_and_rejects_self_or_bad_peer() {
        let input = ThreadMarkUnreadNotification {
            peer_username: "synthetic_peer".into(),
            client_message_id: "markunread_1700000000".into(),
        };
        let body = mark_unread_request(&state(), &input).unwrap();
        let outer = p::decode(&body).unwrap();
        assert_eq!(
            p::scalar(&outer, 2).unwrap(),
            STATUS_NOTIFY_CODE_MARK_UNREAD
        );
        assert_eq!(p::data(&outer, 3).unwrap(), b"synthetic_user");
        assert_eq!(p::data(&outer, 4).unwrap(), b"synthetic_peer");
        assert_eq!(p::data(&outer, 5).unwrap(), b"markunread_1700000000");

        for peer in ["synthetic_user", "SYNTHETIC_USER", "", "bad peer"] {
            let mut bad = input.clone();
            bad.peer_username = peer.into();
            assert!(mark_unread_request(&state(), &bad).is_err());
        }
    }

    #[test]
    fn migration_status_encodes_opcodes_19_and_20_and_rejects_other_codes() {
        let close = MigrationStatusNotification {
            code: STATUS_NOTIFY_CODE_MIGRATE_CLOSE,
            server_id: None,
            client_message_id: "mig_close_1".into(),
        };
        let close_outer = p::decode(&migration_status_request(&state(), &close).unwrap()).unwrap();
        assert_eq!(p::scalar(&close_outer, 2).unwrap(), 19);
        assert!(p::optional(&close_outer, 6).unwrap().is_none());

        let pause = MigrationStatusNotification {
            code: STATUS_NOTIFY_CODE_MIGRATE_PAUSE,
            server_id: Some("srv_123".into()),
            client_message_id: "mig_pause_1".into(),
        };
        let pause_outer = p::decode(&migration_status_request(&state(), &pause).unwrap()).unwrap();
        assert_eq!(p::scalar(&pause_outer, 2).unwrap(), 20);
        let func = p::decode(p::data(&pause_outer, 6).unwrap()).unwrap();
        assert_eq!(p::data(&func, 1).unwrap(), b"server_id");
        assert_eq!(p::data(&func, 2).unwrap(), b"srv_123");

        let invalid = MigrationStatusNotification {
            code: 99,
            server_id: None,
            client_message_id: "mig_bad".into(),
        };
        assert!(migration_status_request(&state(), &invalid).is_err());
    }
}
