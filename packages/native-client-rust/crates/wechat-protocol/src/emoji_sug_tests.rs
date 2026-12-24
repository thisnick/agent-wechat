use super::*;
use crate::{AccountState, AuthSnapshot, DeviceProfile};

fn account() -> AccountState {
    AccountState {
        schema: 1,
        device: DeviceProfile {
            device_id: b"0123456789abcdef".to_vec(),
            device_type: "UnifiedPCLinux x86_64".into(),
            client_version: -227271398,
        },
        uin: 42,
        own_username: "wxid_me".into(),
        cookie: vec![],
        session_key: vec![1; 16],
        request_key: vec![2; 24],
        response_key: vec![3; 24],
        auto_auth_key: vec![4; 16],
        key_info: vec![],
        database_password: vec![],
        auth_snapshot: AuthSnapshot::default(),
        long_host: "long.weixin.qq.com".into(),
        short_host: "short.weixin.qq.com".into(),
    }
}

#[test]
fn recommend_panel_emoji_accepts_ret_2_has_more() {
    let req = encode_recommend_panel_emoji_request("happy", "wxid_f", "sess1", Some(b"c1"), 2, 1)
        .unwrap();
    let rf = p::decode(&req).unwrap();
    assert_eq!(opt_str(&rf, 1).unwrap().as_deref(), Some("happy"));

    let base_more = p::message(&[p::int32(1, 2), p::bytes(2, b"")]).unwrap();
    let emoji = p::message(&[
        p::bytes(1, b"deadbeef"),
        p::bytes(2, b"https://cdn.example.test/e.gif"),
        p::bytes(16, b"fallback meaning"),
    ])
    .unwrap();
    let row = p::message(&[p::bytes(1, &emoji), p::bytes(2, b"smile")]).unwrap();
    let resp = p::message(&[
        p::bytes(1, &base_more),
        p::bytes(2, &row),
        p::bytes(3, b"sess1"),
        p::bytes(4, b"next"),
    ])
    .unwrap();
    let decoded = decode_recommend_panel_emoji_response(&resp).unwrap();
    assert!(decoded.has_more);
    assert_eq!(decoded.items.len(), 1);
    assert_eq!(decoded.items[0].md5, "deadbeef");
    assert_eq!(decoded.items[0].meaning, "smile");
}

#[test]
fn keyboard_sug_roundtrip() {
    let acc = account();
    let req = encode_keyboard_sug_request(&acc, "cat").unwrap();
    assert!(!req.is_empty());
    let base_ok = p::message(&[p::uint(1, 0), p::bytes(2, b"")]).unwrap();
    let resp = p::message(&[
        p::bytes(1, &base_ok),
        p::bytes(3, b"cat meme"),
        p::bytes(3, b"cute cat"),
    ])
    .unwrap();
    let list = decode_keyboard_sug_response(&resp).unwrap();
    assert_eq!(list, vec!["cat meme", "cute cat"]);
}
