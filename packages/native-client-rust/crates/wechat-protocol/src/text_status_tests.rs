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

fn base_ok() -> Vec<u8> {
    p::message(&[p::uint(1, 0), p::bytes(2, b"")]).unwrap()
}

#[test]
fn mod_text_status_and_ext_decode_roundtrip() {
    let acc = account();
    let input = ModTextStatusInput {
        icon_id: "1021",
        icon_label: Some("Coffee"),
        description: "Morning brew",
        poi_name: Some("Cafe"),
        now_unix: 1700000000,
        ..Default::default()
    };
    let req = encode_mod_text_status_request(&acc, &input).unwrap();
    let rf = p::decode(&req).unwrap();
    let ext_b64 = opt_str(&rf, 2).unwrap().unwrap();
    let decoded = decode_status_ext_info_full(Some("sid_1"), None, Some(&ext_b64)).unwrap();
    assert_eq!(decoded.status_id, "sid_1");
    assert_eq!(decoded.icon_id, "1021");
    assert_eq!(decoded.topic_title.as_deref(), Some("Coffee"));
    assert_eq!(decoded.description, "Morning brew");
    assert_eq!(decoded.expire_time, 1700086400);

    let resp = p::message(&[p::bytes(1, &base_ok()), p::bytes(2, b"sid_2")]).unwrap();
    assert_eq!(
        decode_mod_text_status_response(&resp)
            .unwrap()
            .published_status_id
            .as_deref(),
        Some("sid_2")
    );
}

#[test]
fn text_status_icons_histories_delete_and_social_roundtrip() {
    let acc = account();
    let _ = encode_text_status_icon_config_request(&acc).unwrap();
    let i18n = p::message(&[p::bytes(1, b"zh_CN"), p::bytes(2, b"Happy")]).unwrap();
    let act = p::message(&[p::bytes(3, &i18n), p::bytes(7, b"g1")]).unwrap();
    let icon = p::message(&[p::bytes(1, b"1001"), p::bytes(3, &act)]).unwrap();
    let grp_i18n = p::message(&[p::bytes(1, b"zh_CN"), p::bytes(2, b"Mood")]).unwrap();
    let grp = p::message(&[p::bytes(1, b"g1"), p::bytes(2, &grp_i18n)]).unwrap();
    let cfg = p::message(&[p::bytes(3, &grp), p::bytes(4, &icon)]).unwrap();
    let icon_resp = p::message(&[p::bytes(1, &base_ok()), p::bytes(5, &cfg)]).unwrap();
    let icons = decode_text_status_icon_config_response(&icon_resp)
        .unwrap()
        .icons;
    assert_eq!(icons.len(), 1);
    assert_eq!(icons[0].group_name, "Mood");

    let _ = encode_text_status_histories_request(&acc, 20).unwrap();
    let rec = p::message(&[
        p::bytes(1, b"h1"),
        p::bytes(2, b"1001"),
        p::bytes(3, b"Walk"),
        p::uint(4, 3),
        p::uint(5, 1700000100),
    ])
    .unwrap();
    let h_resp = p::message(&[p::bytes(1, &base_ok()), p::bytes(2, &rec)]).unwrap();
    let hist = decode_text_status_histories_response(&h_resp)
        .unwrap()
        .histories;
    assert_eq!(hist[0].liked_count, 3);

    let _ = encode_text_status_delete_request(&acc, "h1").unwrap();
    assert!(
        decode_text_status_delete_response(&p::message(&[p::bytes(1, &base_ok())]).unwrap())
            .is_ok()
    );

    let _ = encode_text_status_like_request(&acc, "h1", Some("t1"), Some("wxid_f"), false).unwrap();
    assert_eq!(
        decode_text_status_like_response(&p::message(&[p::bytes(1, &base_ok())]).unwrap(), false)
            .unwrap()
            .liked,
        Some(true)
    );

    let _ = encode_text_status_self_likeds_request(&acc, Some("h1")).unwrap();
    let liked_user = p::message(&[p::bytes(1, b"Alice"), p::bytes(3, b"hash1")]).unwrap();
    let l_resp = p::message(&[p::bytes(1, &base_ok()), p::bytes(2, &liked_user)]).unwrap();
    assert_eq!(
        decode_text_status_self_likeds_response(&l_resp)
            .unwrap()
            .liked_count,
        1
    );

    let _ = encode_text_status_self_info_request(&acc).unwrap();
    let info_resp = p::message(&[
        p::bytes(1, &base_ok()),
        p::uint(2, 5),
        p::uint(3, 2),
        p::uint(4, 1),
    ])
    .unwrap();
    let info = decode_text_status_self_info_response(&info_resp).unwrap();
    assert_eq!(
        (
            info.liked_count,
            info.live_member_count,
            info.referenced_count
        ),
        (5, 2, 1)
    );
}
