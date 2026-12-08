use super::{
    action_request, decode_comment_response, decode_moments_sync, decode_operation,
    delete_own_post_request, merge_moments_sync_key, moments_sync_request,
    moments_sync_request_with_mode, operation_request, MomentAction, MomentReplyTarget,
    MomentsSyncWireMode, SnsObject, MOMENTS_SYNC_SELECTOR,
};
use crate::{protobuf as p, AccountState, AuthSnapshot, DeviceProfile};

fn test_state() -> AccountState {
    AccountState {
        schema: 1,
        device: DeviceProfile {
            device_id: b"0123456789abcdef".to_vec(),
            device_type: "UnifiedPCLinux x86_64".into(),
            client_version: -227271398,
        },
        uin: 123_456,
        own_username: "wxid_alice".into(),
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
fn like_and_comment_requests_encode_expected_fields() {
    let state = test_state();
    let like = action_request(
        &state,
        &MomentAction {
            object_id: 9001,
            publisher: "wxid_bob",
            own_display_name: "Alice",
            action_type: 1,
            content: "",
            created_at: 1_700_000_100,
            sequence: 7,
            reply_to: None,
        },
    )
    .expect("like request");
    let top = p::decode(&like).unwrap();
    assert_eq!(p::data(&top, 3).unwrap(), b"sns_comment:9001_1700000100_7");
    let group = p::decode(p::data(&top, 2).unwrap()).unwrap();
    assert_eq!(p::scalar(&group, 1).unwrap(), 9001);
    let actor = p::decode(p::data(&group, 3).unwrap()).unwrap();
    assert_eq!(p::data(&actor, 1).unwrap(), b"wxid_alice");
    assert_eq!(p::data(&actor, 2).unwrap(), b"wxid_bob");
    assert_eq!(p::scalar(&actor, 5).unwrap(), 1);
    assert!(p::optional_data(&group, 4).unwrap().is_none());

    let reply = action_request(
        &state,
        &MomentAction {
            object_id: 9001,
            publisher: "wxid_bob",
            own_display_name: "Alice",
            action_type: 2,
            content: "nice!",
            created_at: 1_700_000_200,
            sequence: 8,
            reply_to: Some(MomentReplyTarget {
                username: "wxid_carol",
                display_name: "Carol",
                comment_id: -12,
            }),
        },
    )
    .expect("reply request");
    let top = p::decode(&reply).unwrap();
    let group = p::decode(p::data(&top, 2).unwrap()).unwrap();
    let actor = p::decode(p::data(&group, 3).unwrap()).unwrap();
    assert_eq!(p::data(&actor, 2).unwrap(), b"wxid_carol");
    assert_eq!(p::data(&actor, 4).unwrap(), b"Carol");
    assert_eq!(p::data(&actor, 8).unwrap(), b"nice!");
    assert_eq!(p::scalar(&actor, 9).unwrap() as i32, -12);
    assert!(p::optional_data(&group, 4).unwrap().is_some());
}

#[test]
fn delete_own_post_and_operation_requests_validate_and_decode() {
    let state = test_state();
    let foreign = SnsObject {
        id: 42,
        username: "wxid_bob".into(),
        ..Default::default()
    };
    assert!(delete_own_post_request(&state, &foreign).is_err());

    let own = SnsObject {
        id: 42,
        username: "wxid_alice".into(),
        ..Default::default()
    };
    let del_raw = delete_own_post_request(&state, &own).unwrap();
    let top = p::decode(&del_raw).unwrap();
    assert_eq!(p::scalar(&top, 2).unwrap(), 1);
    let op = p::decode(p::data(&top, 3).unwrap()).unwrap();
    assert_eq!(p::scalar(&op, 1).unwrap(), 42);
    assert_eq!(p::scalar(&op, 2).unwrap(), 1);

    let unlike_raw = operation_request(&state, 42, None).unwrap();
    let unlike_op = p::decode(p::data(&p::decode(&unlike_raw).unwrap(), 3).unwrap()).unwrap();
    assert_eq!(p::scalar(&unlike_op, 2).unwrap(), 5);
    assert!(p::optional_data(&unlike_op, 3).unwrap().is_none());

    let del_comment_raw = operation_request(&state, 42, Some(-9)).unwrap();
    let del_comment_op =
        p::decode(p::data(&p::decode(&del_comment_raw).unwrap(), 3).unwrap()).unwrap();
    assert_eq!(p::scalar(&del_comment_op, 2).unwrap(), 4);
    let ext = p::unbuffer(p::data(&del_comment_op, 3).unwrap()).unwrap();
    assert_eq!(p::scalar(&p::decode(&ext).unwrap(), 1).unwrap() as i32, -9);

    let ok_reply = p::message(&[
        p::bytes(1, &p::message(&[p::int32(1, 0)]).unwrap()),
        p::uint(2, 1),
        p::uint(3, 0),
    ])
    .unwrap();
    decode_operation(&ok_reply).unwrap();

    let err_reply = p::message(&[
        p::bytes(1, &p::message(&[p::int32(1, 0)]).unwrap()),
        p::uint(2, 1),
        p::int32(3, -100),
    ])
    .unwrap();
    assert!(decode_operation(&err_reply).is_err());
}

#[test]
fn decode_comment_response_reads_updated_object() {
    let obj = p::message(&[
        p::uint(1, 777),
        p::bytes(2, b"wxid_bob"),
        p::bytes(3, b"Bob"),
        p::uint(4, 1_700_000_000),
    ])
    .unwrap();
    let reply = p::message(&[
        p::bytes(1, &p::message(&[p::int32(1, 0)]).unwrap()),
        p::bytes(2, &obj),
    ])
    .unwrap();
    let decoded = decode_comment_response(&reply, 777).unwrap().unwrap();
    assert_eq!(decoded.id, 777);
    assert_eq!(decoded.username, "wxid_bob");
}

#[test]
fn moments_sync_roundtrip_and_key_merge() {
    let state = test_state();
    let req = moments_sync_request(&state, b"").unwrap();
    let top = p::decode(&req).unwrap();
    assert_eq!(
        p::scalar(&top, 2).unwrap(),
        u64::from(MOMENTS_SYNC_SELECTOR)
    );
    let swapped =
        moments_sync_request_with_mode(&state, b"", MomentsSyncWireMode::SwappedCountZeroKey)
            .unwrap();
    let top_swapped = p::decode(&swapped).unwrap();
    assert_eq!(
        p::scalar(&top_swapped, 3).unwrap(),
        u64::from(MOMENTS_SYNC_SELECTOR)
    );

    let prior_key = p::message(&[
        p::uint(1, 1),
        p::bytes(2, &p::message(&[p::uint(1, 1), p::uint(2, 10)]).unwrap()),
    ])
    .unwrap();
    let delta_key = p::message(&[
        p::uint(1, 2),
        p::bytes(2, &p::message(&[p::uint(1, 1), p::uint(2, 12)]).unwrap()),
        p::bytes(2, &p::message(&[p::uint(1, 2), p::uint(2, 5)]).unwrap()),
    ])
    .unwrap();

    let action = p::message(&[
        p::bytes(1, b"wxid_bob"),
        p::bytes(2, b"wxid_alice"),
        p::bytes(3, b"Bob"),
        p::bytes(4, b"Alice"),
        p::uint(5, 2),
        p::uint(7, 1_700_000_333),
        p::bytes(8, b"hello"),
        p::int32(10, -5),
    ])
    .unwrap();
    let group = p::message(&[p::uint(1, 8888), p::bytes(3, &action)]).unwrap();
    let cmd46 = p::message(&[p::uint(1, 46), p::bytes(2, &p::buffer(&group))]).unwrap();
    let obj45 = p::message(&[
        p::uint(1, 8888),
        p::bytes(2, b"wxid_alice"),
        p::bytes(3, b"Alice"),
        p::uint(4, 1_700_000_000),
    ])
    .unwrap();
    let cmd45 = p::message(&[p::uint(1, 45), p::bytes(2, &p::buffer(&obj45))]).unwrap();
    let list = p::message(&[p::uint(1, 2), p::bytes(2, &cmd46), p::bytes(2, &cmd45)]).unwrap();
    let resp = p::message(&[
        p::bytes(1, &p::message(&[p::int32(1, 0)]).unwrap()),
        p::bytes(2, &list),
        p::uint(3, 1),
        p::bytes(4, &p::buffer(&delta_key)),
    ])
    .unwrap();

    let batch = decode_moments_sync(&resp, &prior_key).unwrap();
    assert_eq!(batch.continuation_flags, Some(1));
    assert_eq!(batch.commands.len(), 2);
    let parsed_group = batch.commands[0].action_group().unwrap().unwrap();
    assert_eq!(parsed_group.object_id, "8888");
    assert_eq!(parsed_group.action.kind, 2);
    assert_eq!(parsed_group.action.content, "hello");
    assert_eq!(parsed_group.action.comment_id, Some(-5));
    let parsed_obj = batch.commands[1].object().unwrap().unwrap();
    assert_eq!(parsed_obj.id, 8888);

    let merged = batch.merged_key().unwrap();
    assert_eq!(
        merged,
        merge_moments_sync_key(&prior_key, &delta_key).unwrap()
    );
}
