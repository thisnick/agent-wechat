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
fn werun_rank_and_profile_roundtrip() {
    let acc = account();
    let _ = encode_werun_rank_like_request(&acc, None).unwrap();
    let e1 = p::message(&[
        p::bytes(1, b"wxid_a"),
        p::uint(2, 5000),
        p::uint(3, 0),
        p::uint(4, 2),
        p::uint(5, 1),
    ])
    .unwrap();
    let e2 = p::message(&[p::bytes(1, b"wxid_b"), p::uint(2, 9000), p::uint(3, 1)]).unwrap();
    let rank_resp = p::message(&[
        p::bytes(1, &base_ok()),
        p::bytes(2, &e1),
        p::bytes(2, &e2),
        p::bytes(7, b"rid_1"),
    ])
    .unwrap();
    let rank = decode_werun_rank_like_response(&rank_resp).unwrap();
    assert_eq!(rank.entries[0].username, "wxid_b");
    assert_eq!(rank.entries[1].rank, 2);

    let _ = encode_werun_user_profile_request(&acc, "wxid_a").unwrap();
    let step = p::message(&[p::uint(1, 1700000000), p::uint(2, 8123)]).unwrap();
    let prof_resp = p::message(&[
        p::bytes(1, &base_ok()),
        p::bytes(2, b"https://img.example.test/cover.jpg"),
        p::bytes(14, &step),
        p::uint(19, 3),
        p::uint(22, 4),
    ])
    .unwrap();
    let prof = decode_werun_user_profile_response(&prof_resp, "wxid_a").unwrap();
    assert_eq!(prof.today_steps, 8123);
    assert_eq!(prof.rank, 3);
}

#[test]
fn werun_history_steps_and_follow_roundtrip() {
    let acc = account();
    let _ = encode_werun_history_request(&acc, "").unwrap();
    let _ = encode_werun_add_like_request(&acc, "wxid_a", "rid_1", true).unwrap();
    let _ = encode_werun_update_cover_request(
        &acc,
        Some("https://img.example.test/c.jpg"),
        Some("Keep going"),
    )
    .unwrap();
    let _ = encode_werun_rank_setting_request(&acc, 1).unwrap();
    let _ = encode_werun_step_list_request(&acc, 100, 200).unwrap();
    let _ = encode_werun_upload_step_request(&acc, 7000, 100, 200).unwrap();
    let _ = encode_werun_followers_request(&acc).unwrap();
    let _ = encode_werun_follow_request(&acc, "wxid_a").unwrap();

    let rd = p::message(&[p::bytes(1, b"No.1"), p::uint(2, 10200)]).unwrap();
    let day = p::message(&[p::uint(1, 1700000000), p::bytes(2, &rd), p::uint(4, 6)]).unwrap();
    let hist = decode_werun_history_response(
        &p::message(&[p::bytes(1, &base_ok()), p::bytes(2, &day)]).unwrap(),
    )
    .unwrap();
    assert_eq!(hist[0].steps, 10200);
    assert_eq!(hist[0].rank_desc, "No.1");

    let item = p::message(&[p::uint(1, 1700000000), p::uint(2, 4321)]).unwrap();
    let steps = decode_werun_step_list_response(
        &p::message(&[p::bytes(1, &base_ok()), p::bytes(2, &item)]).unwrap(),
    )
    .unwrap();
    assert_eq!(steps[0].step, 4321);

    let fol = p::message(&[p::bytes(1, b"wxid_f")]).unwrap();
    let followers = decode_werun_followers_response(
        &p::message(&[p::bytes(1, &base_ok()), p::bytes(3, &fol)]).unwrap(),
    )
    .unwrap();
    assert_eq!(followers, vec!["wxid_f"]);
}
