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

fn sample_music_detail() -> Vec<u8> {
    let id_msg = p::message(&[p::uint(1, 12345)]).unwrap();
    let music = p::message(&[
        p::bytes(1, &id_msg),
        p::bytes(2, b"Dawn"),
        p::bytes(3, b"Artist"),
        p::uint(6, 30),
    ])
    .unwrap();
    p::message(&[p::uint(1, 1), p::bytes(2, &music)]).unwrap()
}

#[test]
fn ringback_discover_search_my_and_detail_roundtrip() {
    let acc = account();
    let detail = sample_music_detail();
    let _ = encode_recommend_ringback_request(&acc, 0).unwrap();
    let rec_item = p::message(&[p::uint(1, 5), p::bytes(2, &detail)]).unwrap();
    let rec = decode_recommend_ringback_response(
        &p::message(&[
            p::bytes(1, &base_ok()),
            p::uint(2, 1),
            p::bytes(3, &rec_item),
        ])
        .unwrap(),
        0,
    )
    .unwrap();
    assert!(rec.has_more);
    assert_eq!(rec.next_offset, 5);
    assert_eq!(rec.items[0].ring_id, "12345");
    assert_eq!(rec.items[0].duration_ms, 30_000);

    let _ = encode_search_ringback_request(&acc, "dawn", 0, 99).unwrap();
    let s_item = p::message(&[p::bytes(1, &detail), p::uint(2, 3)]).unwrap();
    let search = decode_search_ringback_response(
        &p::message(&[p::bytes(1, &base_ok()), p::bytes(3, &s_item)]).unwrap(),
        0,
    )
    .unwrap();
    assert_eq!(search.items[0].title, "Dawn");

    let _ = encode_my_ringback_request(&acc).unwrap();
    let my_entry = p::message(&[p::bytes(1, &detail), p::uint(2, 2), p::uint(3, 18)]).unwrap();
    let my = decode_my_ringback_response(
        &p::message(&[p::bytes(1, &base_ok()), p::bytes(2, &my_entry)]).unwrap(),
    )
    .unwrap();
    assert_eq!((my.items[0].start_ts, my.items[0].end_ts), (2, 18));

    let _ = encode_ringback_detail_request(&acc, 1, "12345", None).unwrap();
    let det = decode_ringback_detail_response(
        &p::message(&[p::bytes(1, &base_ok()), p::bytes(2, &detail)]).unwrap(),
    )
    .unwrap();
    assert_eq!(det.items[0].author, "Artist");
}

#[test]
fn ringback_friends_history_and_mutations_roundtrip() {
    let acc = account();
    let detail = sample_music_detail();
    let _ = encode_ringback_seq_request(&acc, 10).unwrap();
    let fr = p::message(&[p::bytes(1, b"wxid_f"), p::bytes(3, &detail), p::uint(4, 7)]).unwrap();
    let friends = decode_all_friend_ringback_response(
        &p::message(&[p::bytes(1, &base_ok()), p::bytes(3, &fr)]).unwrap(),
    )
    .unwrap();
    assert_eq!(friends.next_seq, 7);
    assert!(friends.items[0].is_exclusive);

    let _ = encode_friend_ringback_request(&acc, "wxid_f", false).unwrap();
    let fe = p::message(&[p::bytes(2, &detail)]).unwrap();
    let friend = decode_friend_ringback_response(
        &p::message(&[p::bytes(1, &base_ok()), p::bytes(2, &fe)]).unwrap(),
        "wxid_f",
    )
    .unwrap();
    assert_eq!(friend.items[0].friend_username.as_deref(), Some("wxid_f"));

    let hist_e = p::message(&[p::bytes(1, &detail), p::uint(2, 1700), p::uint(3, 4)]).unwrap();
    let hist = decode_history_ringback_response(
        &p::message(&[p::bytes(1, &base_ok()), p::bytes(3, &hist_e)]).unwrap(),
    )
    .unwrap();
    assert_eq!(hist.next_seq, 4);

    let _ = encode_set_ringback_request(&acc, 2, "99", Some("nonce"), Some("wxid_f"), 0, 20, false)
        .unwrap();
    let _ = encode_delete_history_ringback_request(&acc, 1, "12345", None).unwrap();
    let _ = encode_clear_all_history_ringback_request(&acc).unwrap();
    assert_eq!(
        decode_ringback_ok_response(&p::message(&[p::bytes(1, &base_ok())]).unwrap())
            .unwrap()
            .set_ok,
        Some(true)
    );
}
