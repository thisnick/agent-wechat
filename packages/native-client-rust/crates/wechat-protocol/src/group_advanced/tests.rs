use super::*;
use crate::client::{AccountState, DeviceProfile};
use crate::errors::{Service, ServiceRejected};
use crate::protobuf as p;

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
fn encodes_and_decodes_admin_owner_and_top_msg_codecs() {
    let state = test_state();
    let top_req = encode_chatroom_top_msg(
        &state,
        &ChatRoomTopMsgInput {
            room: "123@chatroom".into(),
            pin: true,
            new_msg_id: 999,
            msg_type: 1,
            summary: "Pinned notice".into(),
            sender: "synthetic_sender".into(),
            create_time: 1_700_000_000,
            msg_str_id: "999".into(),
            client_buf: Some(vec![0xAA, 0xBB]),
        },
    )
    .unwrap();
    let tf = p::decode(&top_req).unwrap();
    assert_eq!(opt_u32(&tf, 3), Some(1));
    assert_eq!(opt_str(&tf, 10).as_deref(), Some("999"));

    let base_ok = p::message(&[p::int32(1, 0)]).unwrap();
    let item = p::message(&[
        p::uint(1, 7),
        p::bytes(2, b"synthetic_op"),
        p::uint(3, 88888),
        p::uint(4, 1),
        p::bytes(5, b"Pinned Notice"),
        p::bytes(6, b"synthetic_sender"),
        p::bytes(7, &p::buffer(b"\x01\x02")),
    ])
    .unwrap();
    let top_info = p::message(&[p::bytes(1, &item)]).unwrap();
    let detail_resp = p::message(&[p::bytes(1, &base_ok), p::bytes(2, &top_info)]).unwrap();
    let decoded = decode_chatroom_top_msg_detail(&detail_resp).unwrap();
    assert_eq!(decoded.len(), 1);
    assert_eq!(decoded[0].top_id, 7);
    assert_eq!(decoded[0].new_msg_id, 88888);
    assert_eq!(decoded[0].client_buf.as_deref(), Some(&[1u8, 2u8][..]));

    let tool = p::message(&[p::bytes(1, b"tool_app"), p::bytes(2, b"pages/index")]).unwrap();
    let room_tools = p::message(&[p::bytes(2, &tool)]).unwrap();
    let info_resp = p::message(&[
        p::bytes(1, &base_ok),
        p::bytes(2, b"Welcome"),
        p::bytes(4, b"synthetic_admin"),
        p::uint(5, 1_700_000_123),
        p::uint(6, 0x8000_0000),
        p::bytes(8, &room_tools),
        p::bytes(14, &top_info),
    ])
    .unwrap();
    let info = decode_chatroom_info_detail(&info_resp).unwrap();
    assert!(info.only_admin_topic);
    assert_eq!(info.room_tools, vec!["tool_app:pages/index"]);
    assert_eq!(info.top_msgs.len(), 1);
    assert_eq!(
        decode_chatroom_info_detail_top_msgs(&info_resp)
            .unwrap()
            .len(),
        1
    );

    assert!(
        !encode_chatroom_admin_op(&state, "123@chatroom", &["synthetic_a".into()])
            .unwrap()
            .is_empty()
    );
    assert!(encode_chatroom_admin_op(&state, "123@chatroom", &[]).is_err());
    assert!(
        !encode_transfer_owner(&state, "123@chatroom", "synthetic_b")
            .unwrap()
            .is_empty()
    );
    assert!(!encode_mod_chatroom_access_verify("123@chatroom", true)
        .unwrap()
        .is_empty());
    assert!(encode_chatroom_info_detail(&state, "not_a_room").is_err());
}

#[test]
fn encodes_and_decodes_tools_and_facing_chatroom() {
    let state = test_state();
    assert!(!encode_mod_only_admin_topic_oplog("123@chatroom", true)
        .unwrap()
        .is_empty());
    assert!(!encode_room_tools_alter_todo_request(
        &state,
        &RoomTodoAlterRequest {
            room: "123@chatroom".into(),
            todo_id: "todo_1".into(),
            title: "Sync notes".into(),
            created_at: 1_700_000_000,
            active: true,
        },
    )
    .unwrap()
    .is_empty());
    assert!(
        !encode_room_tools_reply_todo_request(&state, "123@chatroom", "todo_1", None)
            .unwrap()
            .is_empty()
    );
    assert!(
        !encode_alter_watch_members_request(&state, "123@chatroom", &["peer_a".into()])
            .unwrap()
            .is_empty()
    );
    assert!(
        !encode_approve_chatroom_member_request(&state, "123@chatroom", "ticket_1", "peer_b",)
            .unwrap()
            .is_empty()
    );
    assert!(
        !encode_revoke_chatroom_qrcode_request(&state, "123@chatroom", "qr_1")
            .unwrap()
            .is_empty()
    );

    let facing_req = encode_facing_chatroom_request(
        &state,
        &FacingChatRoomRequest {
            op_code: 0,
            password: "1234".into(),
            longitude: 121.47,
            latitude: 31.23,
            precision: 50,
            ticket: Some("tkt_1".into()),
        },
    )
    .unwrap();
    let ff = p::decode(&facing_req).unwrap();
    assert_eq!(opt_str(&ff, 3).as_deref(), Some("1234"));
    assert!(encode_facing_chatroom_request(
        &state,
        &FacingChatRoomRequest {
            op_code: 0,
            password: "12".into(),
            longitude: 0.0,
            latitude: 0.0,
            precision: 50,
            ticket: None,
        },
    )
    .is_err());

    let base_ok = p::message(&[p::int32(1, 0)]).unwrap();
    let member = p::message(&[
        p::bytes(1, b"peer_a"),
        p::bytes(2, b"Alice"),
        p::bytes(3, b"https://example.test/avatar.png"),
    ])
    .unwrap();
    let resp = p::message(&[
        p::bytes(1, &base_ok),
        p::bytes(2, b"tkt_2"),
        p::bytes(4, &member),
        p::bytes(5, b"999@chatroom"),
    ])
    .unwrap();
    let decoded = decode_facing_chatroom_response(&resp).unwrap();
    assert_eq!(decoded.ticket.as_deref(), Some("tkt_2"));
    assert_eq!(decoded.chatroom_name.as_deref(), Some("999@chatroom"));
    assert_eq!(decoded.members.len(), 1);

    let err_resp = p::message(&[p::bytes(1, &p::int32(1, -100))]).unwrap();
    let err = decode_simple_group_response(&err_resp).unwrap_err();
    assert_eq!(
        ServiceRejected::find(&err).unwrap().service,
        Service::GroupAdvanced
    );
    assert!(decode_group_oplog_response(
        &p::message(&[
            p::uint(1, 0),
            p::bytes(2, &p::message(&[p::uint(1, 1), p::int32(2, -7)]).unwrap()),
        ])
        .unwrap()
    )
    .is_err());
}
