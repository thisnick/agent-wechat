use super::*;
use crate::client::{AccountState, DeviceProfile};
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
fn qr_inspector_and_cgis_roundtrip() {
    let summary = inspect_migration_qr("weixin://dl/chatmigrate?ip=192.0.2.5&port=8899&id=sess_1");
    assert!(summary.is_valid_migration_qr);
    assert_eq!(summary.host_hint.as_deref(), Some("192.0.2.5"));
    assert_eq!(summary.port_hint, Some(8899));
    assert_eq!(summary.session_id.as_deref(), Some("sess_1"));
    assert!(!inspect_migration_qr("https://example.test/other").is_valid_migration_qr);

    let state = test_state();
    assert!(
        !encode_get_connect_info_request(&state, "weixin://dl/chatmigrate?id=1")
            .unwrap()
            .is_empty()
    );
    let base_ok = p::message(&[p::int32(1, 0)]).unwrap();
    let key_buf = p::buffer(&[0x42; 16]);
    let addr = p::message(&[p::bytes(1, b"192.0.2.10"), p::uint(2, 9999)]).unwrap();
    let conn_resp = p::message(&[
        p::bytes(1, &base_ok),
        p::bytes(2, b"conn_id"),
        p::bytes(3, &key_buf),
        p::bytes(4, b"hello_tok"),
        p::bytes(5, b"ok_tok"),
        p::bytes(8, &addr),
    ])
    .unwrap();
    let resolved = decode_get_connect_info_response(&conn_resp, "synthetic_self").unwrap();
    assert_eq!(resolved.id, "conn_id");
    assert_eq!(resolved.addrs[0].ports, vec![9999]);
    assert!(format!("{resolved:?}").contains("[redacted]"));

    assert!(!encode_bak_chat_create_qrcode_request(
        &state,
        &CreateMigrationQrRequest {
            addrs: vec![ConnectInfoEndpoint {
                ip: "192.0.2.10".into(),
                ports: vec![9999],
            }],
            pc_name: "Desk".into(),
            wifi_name: "LabNet".into(),
            scene: 0,
        },
    )
    .unwrap()
    .is_empty());
    let qr_resp = p::message(&[
        p::uint(1, 0),
        p::bytes(3, b"https://example.test/qr"),
        p::bytes(4, &key_buf),
        p::bytes(5, b"hello"),
        p::bytes(6, b"ok"),
        p::uint(7, 1),
        p::bytes(8, b"srv_1"),
        p::bytes(9, b"tkt_1"),
    ])
    .unwrap();
    let ticket = decode_bak_chat_create_qrcode_response(&qr_resp, "synthetic_self").unwrap();
    assert_eq!(ticket.id, "srv_1");
    assert!(decode_bak_chat_create_qrcode_response(&p::uint(1, 1), "synthetic_self").is_err());
}

#[test]
fn gsmw_rc4_crc32_and_bak_msg_list_roundtrip() {
    assert_eq!(crc32_ieee(b"123456789"), 0xCBF4_3926);
    let key = [0x11u8; 16];
    let raw_cipher = rc4_crypt(b"migration-payload", &key);
    assert_eq!(rc4_crypt(&raw_cipher, &key), b"migration-payload");

    for length_prefixed in [false, true] {
        let frame =
            encode_gsmw_frame(7, PKT_DATA_PUSH, b"chunk-data", &key, length_prefixed).unwrap();
        let decoded = decode_gsmw_frame(&frame, &key).unwrap();
        assert_eq!(decoded.seq, 7);
        assert_eq!(decoded.pkt_type, PKT_DATA_PUSH);
        assert_eq!(decoded.payload, b"chunk-data");
        assert_eq!(decoded.was_length_prefixed, length_prefixed);
    }

    let auth_frame = encode_gsmw_frame(1, PKT_AUTH_REQ, b"plain-auth", &key, false).unwrap();
    assert_eq!(
        decode_gsmw_frame(&auth_frame, &key).unwrap().payload,
        b"plain-auth"
    );
    assert_eq!(
        decrypt_data_push_chunk(b"plain", &key, 0, 5, true, crc32_ieee(b"plain")),
        b"plain"
    );

    let sk = |n: u32, s: &str| p::bytes(n, &p::message(&[p::bytes(1, s.as_bytes())]).unwrap());
    let item = p::message(&[
        p::uint(1, 3),
        sk(3, "peer_a"),
        sk(4, "synthetic_self"),
        sk(5, "image-xml"),
        p::uint(7, 1_700_000_000),
        p::uint(9, 10),
        sk(11, "media_hd"),
        p::uint(12, 3),
        sk(11, "media_thumb"),
        p::uint(12, 1),
    ])
    .unwrap();
    let list = p::message(&[p::uint(1, 1), p::bytes(2, &item)]).unwrap();
    let batch = decode_bak_chat_msg_list(&list, &key, "synthetic_self", "");
    assert_eq!(batch.messages.len(), 1);
    assert_eq!(batch.messages[0].thread_id, "peer_a");
    assert_ne!(batch.messages[0].new_msg_id, 0);
    assert_eq!(batch.media_refs.len(), 2);
    assert_eq!(batch.media_refs[0].media_id, "media_thumb");
    assert_eq!(batch.media_refs[1].media_id, "media_hd");
}
