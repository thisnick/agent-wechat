use super::*;
use crate::client::{AccountState, DeviceProfile};

fn test_state() -> AccountState {
    AccountState {
        schema: 1,
        device: DeviceProfile::generate("UnifiedPCLinux x86_64".into()).unwrap(),
        uin: 10001,
        own_username: "synthetic_self".into(),
        cookie: vec![],
        session_key: vec![1; 16],
        request_key: vec![2; 24],
        response_key: vec![3; 24],
        auto_auth_key: vec![],
        key_info: vec![],
        database_password: vec![],
        auth_snapshot: Default::default(),
        long_host: "long.example.test".into(),
        short_host: "short.example.test".into(),
    }
}

#[test]
fn decodes_online_devices_and_encodes_control_requests() {
    let state = test_state();
    assert!(!encode_get_online_info(&state, "en").unwrap().is_empty());
    assert!(!encode_get_ext_device_info(&state, "uuid-1")
        .unwrap()
        .is_empty());
    assert!(
        !encode_logout_ext_device(&state, 2, 0x1800_0000, Some("uuid-1"))
            .unwrap()
            .is_empty()
    );
    assert!(!encode_ext_device_control(true, 2, Some("uuid-1"))
        .unwrap()
        .is_empty());
    assert!(
        !encode_ext_device_oplog(&state, Some(b"dev"), 1, Some("uuid-1"), true)
            .unwrap()
            .is_empty()
    );
    assert!(!encode_online_push_mute_oplog(true).unwrap().is_empty());

    let base_ok = p::message(&[p::int32(1, 0)]).unwrap();
    let dev = p::message(&[
        p::uint(1, 2),
        p::bytes(2, b"dev_bytes"),
        p::bytes(
            3,
            b"<online><title>Mac</title><device_name>DeskBox</device_name><summary>Signed in on Mac</summary></online>",
        ),
        p::uint(5, 4),
        p::uint(7, 0xF274_1D1A),
        p::uint(8, 2),
        p::uint(9, (1 << 11) | (1 << 12)),
        p::bytes(10, b"uuid-123"),
    ])
    .unwrap();
    let resp = p::message(&[p::bytes(1, &base_ok), p::uint(2, 1), p::bytes(3, &dev)]).unwrap();
    let decoded = decode_get_online_info(&resp).unwrap();
    assert_eq!(decoded.online_count, 1);
    assert_eq!(decoded.devices[0].device_name, "Mac");
    assert_eq!(
        decoded.devices[0].device_host_name.as_deref(),
        Some("DeskBox")
    );
    assert!(decoded.devices[0].is_locked);
    assert!(decoded.devices[0].show_auto_login);
    assert!(decoded.devices[0].auto_login_enabled);

    let detail_resp = p::message(&[
        p::bytes(1, &base_ok),
        p::bytes(2, b"DeskBox"),
        p::bytes(3, b"Mac"),
        p::uint(4, 1),
        p::uint(5, 1),
        p::uint(6, 1_700_000_000),
        p::uint(7, 0x1800_0000),
        p::uint(8, 1),
        p::bytes(9, b"uuid-123"),
    ])
    .unwrap();
    let detail = decode_get_ext_device_info(&detail_resp).unwrap();
    assert!(detail.ext_device_online);
    assert!(detail.support_ext_device_auto_login);
}

#[test]
fn encodes_and_decodes_login_confirm_flows() {
    let url = "https://login.weixin.qq.com/l/synthetic";
    assert!(!encode_ext_device_login_confirm_get(url, "Phone")
        .unwrap()
        .is_empty());
    assert!(!encode_ext_device_login_confirm_ok(url, true, false)
        .unwrap()
        .is_empty());
    assert!(!encode_ext_device_login_confirm_cancel(url)
        .unwrap()
        .is_empty());
    assert!(encode_ext_device_login_confirm_get("", "Phone").is_err());

    let base_ok = p::message(&[p::int32(1, 0)]).unwrap();
    let okret = p::message(&[
        p::uint(1, 1),
        p::bytes(2, b"Confirm sign-in on Mac"),
        p::bytes(3, b"Sign In"),
        p::bytes(4, b"Cancel"),
        p::bytes(8, b"Mac Sign-In"),
        p::bytes(9, b"Verify device"),
    ])
    .unwrap();
    let resp = p::message(&[
        p::bytes(1, &base_ok),
        p::bytes(2, &okret),
        p::bytes(5, b"SyntheticMac"),
        p::uint(6, 0x1800_0000),
        p::uint(9, 1),
    ])
    .unwrap();
    let dec = decode_ext_device_login_confirm_get(&resp).unwrap();
    assert!(dec.ok);
    assert!(!dec.expired);
    assert_eq!(dec.device_name, "SyntheticMac");
    assert!(dec.need_show_sync_msg_button);

    let expired_resp = p::message(&[p::bytes(1, &base_ok), p::bytes(4, &[])]).unwrap();
    let exp = decode_ext_device_login_confirm_get(&expired_resp).unwrap();
    assert!(!exp.ok);
    assert!(exp.expired);
}
