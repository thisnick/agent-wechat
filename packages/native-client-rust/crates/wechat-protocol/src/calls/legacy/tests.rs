use super::*;
use crate::{AuthSnapshot, DeviceProfile};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

fn test_state() -> AccountState {
    AccountState {
        schema: 1,
        device: DeviceProfile {
            device_id: vec![b'd'; 16],
            device_type: "Linux".into(),
            client_version: -227271398,
        },
        uin: 1001,
        own_username: "synthetic_callee".into(),
        cookie: vec![],
        session_key: vec![1; 16],
        request_key: vec![2; 24],
        response_key: vec![3; 24],
        auto_auth_key: vec![],
        key_info: vec![],
        database_password: vec![],
        auth_snapshot: AuthSnapshot::default(),
        long_host: "long.weixin.qq.com".into(),
        short_host: "short.weixin.qq.com".into(),
    }
}

fn type50_message(xml: &str) -> AddMessage {
    AddMessage {
        from: "synthetic_caller".into(),
        to: "synthetic_callee".into(),
        peer: "synthetic_caller".into(),
        sender_id: None,
        outgoing: false,
        server_message_id: Some("100".into()),
        numbered1: 0,
        message_type: VOIP_INVITE_MESSAGE_TYPE,
        content: xml.as_bytes().to_vec(),
        content_text: None,
        numbered6: 0,
        numbered7: 0,
        inline_data: vec![],
        created_at: 100,
        msgsource: None,
        opaque11: None,
        numbered13: None,
        server_sequence: None,
        raw: vec![],
    }
}

#[test]
fn decodes_legacy_voice_invite_and_ignores_bubbles() {
    let xml = "<voipinvitemsg><roomid>123456</roomid><key>9876543210123456</key><status>1</status><invite_type>1</invite_type></voipinvitemsg><voipextinfo><recvtime>100</recvtime></voipextinfo>";
    let invite = decode_legacy_invite(&type50_message(xml))
        .unwrap()
        .expect("legacy invite");
    assert_eq!(invite.room_id, 123456);
    assert_eq!(invite.room_key, 9876543210123456);
    assert!(invite.is_voice());
    assert!(invite.is_live_invite());

    let video_xml = "<voipinvitemsg><roomid>123</roomid><key>456</key><status>1</status><invite_type>0</invite_type></voipinvitemsg>";
    let video = decode_legacy_invite(&type50_message(video_xml))
        .unwrap()
        .expect("video invite");
    assert!(!video.is_voice());
    assert!(video.is_live_invite());

    let cancel_xml = "<voipinvitemsg><roomid>123</roomid><key>456</key><status>2</status><invite_type>1</invite_type></voipinvitemsg>";
    let cancel = decode_legacy_invite(&type50_message(cancel_xml))
        .unwrap()
        .expect("cancel invite");
    assert!(cancel.is_voice());
    assert!(!cancel.is_live_invite());

    let bubble = "<voipmsg type=\"VoIPBubbleMsg\"><VoIPBubbleMsg><roomid>42</roomid></VoIPBubbleMsg></voipmsg>";
    assert!(decode_legacy_invite(&type50_message(bubble))
        .unwrap()
        .is_none());

    let zero_room = "<voipinvitemsg><roomid>0</roomid><key>0</key><status>0</status><invite_type>1</invite_type></voipinvitemsg>";
    assert!(decode_legacy_invite(&type50_message(zero_room))
        .unwrap()
        .is_none());
}

#[test]
fn decodes_hand_encoded_voipsync_response_and_merges_sync_keys() {
    // Independently constructed VoipSyncResp wire fixture matching the legacy
    // protobuf layout: BaseResponse(ret=0), room_id=42, SyncKey([(1,1),(2,0),(3,2)]),
    // CmdList([Status(4=ShutDown)]), continue_flag=0, room_key=99.
    #[rustfmt::skip]
    const RAW_SYNC_RESP: &[u8] = &[
        0x0a, 0x02, 0x08, 0x00, // f1: BaseResponse { f1: 0 }
        0x18, 0x2a, // f3: room_id = 42
        0x22, 0x18, // f4: SKBuiltinBuffer_t (24 bytes)
            0x08, 0x14, // len = 20
            0x12, 0x14, // SyncKey (20 bytes)
                0x08, 0x03, // count = 3
                0x12, 0x04, 0x08, 0x01, 0x10, 0x01, // (1, 1)
                0x12, 0x04, 0x08, 0x02, 0x10, 0x00, // (2, 0)
                0x12, 0x04, 0x08, 0x03, 0x10, 0x02, // (3, 2)
        0x2a, 0x16, // f5: VoipCmdList (22 bytes)
            0x08, 0x01, // count = 1
            0x12, 0x12, // VoipCmdItem (18 bytes)
                0x08, 0x01, // cmd_id = 1 (Status)
                0x12, 0x0c, // SKBuiltinBuffer_t (12 bytes)
                    0x08, 0x08, // len = 8
                    0x12, 0x08, // VoipStatusItem (8 bytes)
                        0x0a, 0x04, b'p', b'e', b'e', b'r', // username
                        0x10, 0x04, // status = 4 (ShutDown)
                0x1a, 0x00,
        0x38, 0x00, // f7: continue_flag = 0
        0x40, 0x63, // f8: room_key = 99
    ];
    let decoded = decode_voip_sync_response(RAW_SYNC_RESP).unwrap();
    assert_eq!(decoded.ret, 0);
    assert_eq!(decoded.room_id, 42);
    assert_eq!(decoded.room_key, 99);
    assert_eq!(decoded.continue_flag, 0);
    assert_eq!(decoded.commands.len(), 1);
    match &decoded.commands[0] {
        LegacySyncCommand::Status { username, status } => {
            assert_eq!(username, "peer");
            assert_eq!(*status, LegacyPeerStatus::ShutDown);
            assert!(status.is_terminal());
        }
        _ => panic!("expected Status command"),
    }
    let merged = merge_voip_sync_key(&[], decoded.sync_key_buf.as_deref().unwrap()).unwrap();
    assert!(!merged.is_empty());
    let merged_again =
        merge_voip_sync_key(&merged, decoded.sync_key_buf.as_deref().unwrap()).unwrap();
    assert_eq!(merged, merged_again);
}

#[test]
fn decodes_hand_encoded_ack_answer_heartbeat_and_shutdown_responses() {
    // Independently constructed wire fixtures for BaseResponse + room fields.
    #[rustfmt::skip]
    const RAW_ACK: &[u8] = &[
        0x0a, 0x02, 0x08, 0x00, // BaseResponse(0)
        0x10, 0x2a,             // room_id = 42
        0x18, 0x63,             // room_key = 99
        0x20, 0x01,             // room_member_id = 1
        0x30, 0x01,             // pre_connect = 1
    ];
    let ack = decode_voip_ack_response(RAW_ACK).unwrap();
    assert_eq!(ack.ret, 0);
    assert_eq!(ack.room_id, 42);
    assert_eq!(ack.room_key, 99);
    assert_eq!(ack.room_member_id, 1);
    assert_eq!(ack.pre_connect, 1);

    #[rustfmt::skip]
    const RAW_ANSWER: &[u8] = &[
        0x0a, 0x02, 0x08, 0x00, // BaseResponse(0)
        0x20, 0x2a,             // room_id = 42
        0x28, 0x63,             // room_key = 99
        0x30, 0x01,             // room_member_id = 1
    ];
    let ans = decode_voip_answer_response(RAW_ANSWER).unwrap();
    assert_eq!(ans.ret, 0);
    assert_eq!(ans.room_id, 42);
    assert_eq!(ans.room_key, 99);
    assert_eq!(ans.room_member_id, 1);

    #[rustfmt::skip]
    const RAW_HEARTBEAT_CLOSED: &[u8] = &[
        0x0a, 0x03, 0x08, 0xd6, 0x01, // BaseResponse(214)
        0x10, 0x2a,                   // room_id = 42
        0x18, 0x63,                   // room_key = 99
        0x20, 0x00,                   // timestamp = 0
    ];
    let hb = decode_voip_heartbeat_response(RAW_HEARTBEAT_CLOSED).unwrap();
    assert_eq!(hb.ret, LEGACY_RET_ROOM_CLOSED_214);
    assert!(is_legacy_room_closed(hb.ret));

    #[rustfmt::skip]
    const RAW_SHUTDOWN: &[u8] = &[
        0x0a, 0x02, 0x08, 0x00, // BaseResponse(0)
        0x10, 0x2a,             // room_id = 42
        0x18, 0x63,             // room_key = 99
    ];
    let sd = decode_voip_shutdown_response(RAW_SHUTDOWN).unwrap();
    assert_eq!(sd.ret, 0);
    assert_eq!(sd.room_id, 42);
    assert_eq!(sd.room_key, 99);
}

#[test]
fn checks_room_closed_codes_and_opus_capability_flag() {
    for code in [
        LEGACY_RET_ROOM_CLOSED_214,
        LEGACY_RET_ROOM_CLOSED_222,
        LEGACY_RET_ROOM_CLOSED_231,
        LEGACY_RET_ROOM_CLOSED_242,
    ] {
        assert!(is_legacy_room_closed(code));
    }
    assert!(!is_legacy_room_closed(0));
    assert!(!is_legacy_room_closed(-1));

    // Default capability advertises Opus (0x40000 in u32[4]).
    assert!(legacy_peer_supports_opus(&DEFAULT_LINUX_CAP_INFO));
    // Clearing 0x40000 in u32[4] leaves SILK-only capability.
    let mut silk_only = DEFAULT_LINUX_CAP_INFO;
    silk_only[18] &= !0x04;
    assert!(!legacy_peer_supports_opus(&silk_only));
    assert!(!legacy_peer_supports_opus(&[0u8; 8]));
}

#[test]
fn encodes_ack_answer_reject_and_parses_multi_relay_data() {
    let state = test_state();
    let peer_id = [0x11u8; 12];
    let ack = encode_voip_ack_request(
        &state,
        42,
        99,
        "caller",
        LegacyAckStatus::Ringing,
        &peer_id,
        &DEFAULT_LINUX_CAP_INFO,
        123456,
    )
    .unwrap();
    assert!(!ack.is_empty());

    let accept = encode_voip_answer_request(
        &state,
        42,
        99,
        LegacyAnswerChoice::Accept,
        true,
        &peer_id,
        &DEFAULT_LINUX_CAP_INFO,
        123457,
    )
    .unwrap();
    assert!(!is_legacy_reject_request(&accept).unwrap());

    let reject = encode_voip_answer_request(
        &state,
        42,
        99,
        LegacyAnswerChoice::Reject,
        true,
        &[],
        &[],
        123458,
    )
    .unwrap();
    assert!(is_legacy_reject_request(&reject).unwrap());

    let hb = encode_voip_heartbeat_request(&state, 42, 99, 123459).unwrap();
    assert!(!hb.is_empty());
    let sd = encode_voip_shutdown_request(&state, 42, 99, 10, 123460).unwrap();
    assert!(!sd.is_empty());

    // VoipAddr packs IPv4 as big-endian u32 in field 1 when f3 is absent, or text in f3.
    let addr_be = p::message(&[p::uint(1, 0x0a010203), p::uint(2, 16285)]).unwrap();
    let addr_v6 = p::message(&[p::uint(2, 8080), p::bytes(3, b"2001:db8::1")]).unwrap();
    let addr_set =
        p::message(&[p::uint(1, 2), p::bytes(2, &addr_be), p::bytes(2, &addr_v6)]).unwrap();
    let relay = p::message(&[
        p::bytes(4, &addr_set),
        p::uint(18, 6),
        p::bytes(23, &p::buffer(&[0x55u8; 32])),
    ])
    .unwrap();
    let parsed = decode_multi_relay_data(&relay).unwrap();
    assert_eq!(parsed.encrypt_strategy, Some(6));
    assert_eq!(
        parsed.encrypt_key.as_deref().map(Vec::as_slice),
        Some(&[0x55u8; 32][..])
    );
    assert_eq!(
        parsed.voip_svr_addrs,
        vec![
            SocketAddr::new(IpAddr::V4(Ipv4Addr::new(10, 1, 2, 3)), 16285),
            SocketAddr::new(IpAddr::V6("2001:db8::1".parse::<Ipv6Addr>().unwrap()), 8080),
        ]
    );
}

#[test]
fn decodes_hand_encoded_multi_relay_data_and_negative_closed_replies() {
    // Independently constructed VoipMultiRelayData wire fixture:
    // f4 = VoipAddrSet([VoipAddr(f1=0x0a020304, f2=8080), VoipAddr(f2=-1 skipped)]),
    // f18 = 6 (encrypt_strategy), f23 = SKBuiltinBuffer(4 bytes).
    #[rustfmt::skip]
    const RAW_RELAY: &[u8] = &[
        0x22, 0x1e, // f4: VoipAddrSet (30 bytes)
            0x08, 0x02, // count = 2
            0x12, 0x0b, // VoipAddr #1 (11 bytes)
                0x08, 0x84, 0x86, 0x88, 0xd0, 0x00, // f1 = 0x0a020304 (167904004)
                0x10, 0x90, 0x3f, // f2 = 8080
                0x1a, 0x00,
            0x12, 0x0d, // VoipAddr #2 with negative sentinel port (-1) skipped (13 bytes)
                0x10, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01,
                0x1a, 0x00,
        0x90, 0x01, 0x06, // f18 = 6
        0xba, 0x01, 0x08, // f23: SKBuiltinBuffer (8 bytes)
            0x08, 0x04,
            0x12, 0x04, 0xde, 0xad, 0xbe, 0xef,
    ];
    let parsed = decode_multi_relay_data(RAW_RELAY).unwrap();
    assert_eq!(parsed.encrypt_strategy, Some(6));
    assert_eq!(
        parsed.encrypt_key.as_deref().map(Vec::as_slice),
        Some(&[0xde, 0xad, 0xbe, 0xef][..])
    );
    assert_eq!(
        parsed.voip_svr_addrs,
        vec![SocketAddr::new(
            IpAddr::V4(Ipv4Addr::new(10, 2, 3, 4)),
            8080
        )]
    );

    // Room-closed VoipSyncResp with -1 sentinel varint in f3 (room_id) must still
    // decode cleanly and surface ret = 222.
    #[rustfmt::skip]
    const RAW_SYNC_CLOSED_SENTINEL: &[u8] = &[
        0x0a, 0x03, 0x08, 0xde, 0x01, // f1: BaseResponse(222)
        0x18, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01, // f3 = -1
    ];
    let closed = decode_voip_sync_response(RAW_SYNC_CLOSED_SENTINEL).unwrap();
    assert_eq!(closed.ret, LEGACY_RET_ROOM_CLOSED_222);
    assert!(is_legacy_room_closed(closed.ret));
}

#[test]
fn handles_high_bit_int32_room_id_and_ipv4_varints() {
    let high_room: u32 = 0x8000_0001;
    let sign_extended_room: u64 = i64::from(high_room as i32) as u64;
    let room_key: u64 = 987_654_321_012;

    // Both unsigned ("2147483649") and signed ("-2147483647") XML <roomid> forms parse identically.
    for text in ["2147483649", "-2147483647"] {
        let xml = format!(
            "<voipinvitemsg><roomid>{text}</roomid><key>{room_key}</key><status>1</status><invite_type>1</invite_type></voipinvitemsg>"
        );
        let parsed = decode_legacy_invite(&type50_message(&xml))
            .unwrap()
            .unwrap();
        assert_eq!(parsed.room_id, high_room);
    }

    // 10-byte sign-extended negative varint encoding of int32(-2147483647) = 0x8000_0001.
    #[rustfmt::skip]
    const RAW_ACK_HIGH_ROOM: &[u8] = &[
        0x0a, 0x02, 0x08, 0x00, // f1: BaseResponse(0)
        0x10, 0x81, 0x80, 0x80, 0x80, 0xf8, 0xff, 0xff, 0xff, 0xff, 0x01, // f2: room_id = -2147483647 (0x8000_0001)
        0x18, 0xf4, 0xe6, 0xa3, 0xa6, 0xdf, 0x1c, // f3: room_key = 987654321012
        0x20, 0x01, // f4: room_member_id = 1
    ];
    let ack = decode_voip_ack_response(RAW_ACK_HIGH_ROOM).unwrap();
    assert_eq!(ack.ret, 0);
    assert_eq!(ack.room_id, high_room);
    assert_eq!(ack.room_key, room_key);
    assert_eq!(ack.room_member_id, 1);

    // VoipAnswer / VoipSync / VoipHeartBeat / VoipShutDown also accept sign-extended int32 room_id.
    let base_ok = p::message(&[p::uint(1, 0)]).unwrap();
    let ans_raw = p::message(&[
        p::bytes(1, &base_ok),
        p::uint(4, sign_extended_room),
        p::uint(5, room_key),
        p::uint(6, 1),
    ])
    .unwrap();
    assert_eq!(
        decode_voip_answer_response(&ans_raw).unwrap().room_id,
        high_room
    );

    let sync_raw = p::message(&[
        p::bytes(1, &base_ok),
        p::uint(3, sign_extended_room),
        p::uint(7, 0),
        p::uint(8, room_key),
    ])
    .unwrap();
    assert_eq!(
        decode_voip_sync_response(&sync_raw).unwrap().room_id,
        high_room
    );

    let hb_raw = p::message(&[
        p::bytes(1, &base_ok),
        p::uint(2, sign_extended_room),
        p::uint(3, room_key),
        p::uint(4, 123),
    ])
    .unwrap();
    assert_eq!(
        decode_voip_heartbeat_response(&hb_raw).unwrap().room_id,
        high_room
    );

    let sd_raw = p::message(&[
        p::bytes(1, &base_ok),
        p::uint(2, sign_extended_room),
        p::uint(3, room_key),
    ])
    .unwrap();
    assert_eq!(
        decode_voip_shutdown_response(&sd_raw).unwrap().room_id,
        high_room
    );

    // Reject request classifier recognizes encoded high-bit room_id as well.
    let state = test_state();
    let reject_req = encode_voip_answer_request(
        &state,
        high_room,
        room_key,
        LegacyAnswerChoice::Reject,
        true,
        &[],
        &[],
        1234,
    )
    .unwrap();
    assert!(LegacyCallRoute::VoipAnswer
        .is_reject_request(&reject_req)
        .unwrap());

    // Sign-extended int32 IPv4 in VoipAddr.f1 (e.g. 198.51.100.10 = 0xc633_640a has bit 31 set).
    let ipv4_high = u32::from(Ipv4Addr::new(198, 51, 100, 10));
    let sign_extended_ip = i64::from(ipv4_high as i32) as u64;
    let addr = p::message(&[p::uint(1, sign_extended_ip), p::uint(2, 8080)]).unwrap();
    let set = p::message(&[p::uint(1, 1), p::bytes(2, &addr)]).unwrap();
    let relay_raw = p::message(&[p::bytes(4, &set)]).unwrap();
    let relay = decode_multi_relay_data(&relay_raw).unwrap();
    assert_eq!(
        relay.voip_svr_addrs,
        vec![SocketAddr::new(
            IpAddr::V4(Ipv4Addr::new(198, 51, 100, 10)),
            8080
        )]
    );

    // Out-of-range 64-bit integer (neither u32 nor sign-extended i32) is still rejected.
    let bad_room = p::message(&[
        p::bytes(1, &base_ok),
        p::uint(2, 0x0000_0002_0000_0001),
        p::uint(3, room_key),
    ])
    .unwrap();
    assert!(decode_voip_ack_response(&bad_room).is_err());
}
