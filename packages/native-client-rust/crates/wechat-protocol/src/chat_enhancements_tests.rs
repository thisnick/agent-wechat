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
fn remind_batch_revoke_force_push_and_mass_send_roundtrip() {
    let state = test_state();
    assert!(!encode_set_msg_remind(
        &state,
        &SetMsgRemindRequest {
            remind_id: "rem_1".into(),
            chat_name: "peer_a".into(),
            title: "Call back".into(),
            desc: "Afternoon sync".into(),
            trigger_time: 1_700_003_600,
            new_msg_id: 42,
        },
    )
    .unwrap()
    .is_empty());
    assert!(!encode_get_remind(&state, 0, 30).unwrap().is_empty());
    assert!(!encode_clear_remind(&state).unwrap().is_empty());
    assert!(
        !encode_batch_revoke_msg(&state, "peer_a", &[1, 2, 3], 1_700_000_000)
            .unwrap()
            .is_empty()
    );
    assert!(encode_batch_revoke_msg(&state, "peer_a", &[], 1_700_000_000).is_err());
    assert!(!encode_get_force_push(&state).unwrap().is_empty());
    assert!(
        !encode_add_force_push_oplog("peer_a@wxid_forcepush", 10_800, Some("Urgent"))
            .unwrap()
            .is_empty()
    );
    assert!(!encode_del_force_push_oplog("peer_a@wxid_forcepush")
        .unwrap()
        .is_empty());

    let chunk_req = encode_mass_send_chunk(
        &state,
        &MassSendChunkRequest {
            recipients: vec!["peer_a".into(), "peer_b".into()],
            client_id: "mass_1".into(),
            msg_type: 1,
            start_pos: 0,
            total_len: 5,
            chunk: b"hello".to_vec(),
        },
    )
    .unwrap();
    let mf = p::decode(&chunk_req).unwrap();
    assert_eq!(opt_str(&mf, 2).as_deref(), Some("peer_a;peer_b"));
    assert_eq!(opt_u32(&mf, 15), Some(2));

    let base_ok = p::message(&[p::int32(1, 0)]).unwrap();
    let ext = p::message(&[
        p::bytes(1, b"Call back"),
        p::bytes(2, b"Afternoon"),
        p::uint(4, 99),
        p::bytes(5, b"peer_a"),
    ])
    .unwrap();
    let rem = p::message(&[
        p::bytes(1, b"rem_1"),
        p::uint(3, 1_700_003_600),
        p::bytes(5, &ext),
    ])
    .unwrap();
    let rem_list =
        decode_get_remind(&p::message(&[p::bytes(1, &base_ok), p::bytes(2, &rem)]).unwrap())
            .unwrap();
    assert_eq!(rem_list.len(), 1);
    assert_eq!(rem_list[0].title, "Call back");
    assert_eq!(rem_list[0].new_msg_id, 99);

    assert_eq!(
        decode_batch_revoke_msg(
            &p::message(&[p::bytes(1, &base_ok), p::bytes(3, b"a"), p::bytes(3, b"b")]).unwrap()
        )
        .unwrap(),
        2
    );

    let fp_item = p::message(&[
        p::bytes(1, b"fp_1"),
        p::uint(2, 100),
        p::uint(3, 200),
        p::bytes(4, b"Alert"),
        p::bytes(6, b"peer_a"),
    ])
    .unwrap();
    let fps = decode_get_force_push(
        &p::message(&[p::bytes(1, &base_ok), p::bytes(2, &fp_item)]).unwrap(),
    )
    .unwrap();
    assert_eq!(fps.len(), 1);
    assert_eq!(fps[0].username, "peer_a");

    assert_eq!(
        decode_mass_send(&p::message(&[p::bytes(1, &base_ok), p::uint(5, 777)]).unwrap()).unwrap(),
        Some(777)
    );
    assert!(
        decode_message_action_ok(&p::message(&[p::bytes(1, &p::int32(1, -5))]).unwrap()).is_err()
    );
    assert!(decode_message_action_oplog_ok(
        &p::message(&[
            p::uint(1, 0),
            p::bytes(2, &p::message(&[p::uint(1, 1), p::int32(2, -9)]).unwrap()),
        ])
        .unwrap()
    )
    .is_err());
}
