use super::*;
use crate::{AuthSnapshot, DeviceProfile};

fn state() -> AccountState {
    AccountState {
        schema: 1,
        device: DeviceProfile {
            device_id: b"0123456789abcdef".to_vec(),
            device_type: "UnifiedPCLinux x86_64".into(),
            client_version: -227271398,
        },
        uin: 42,
        own_username: "synthetic_self".into(),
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

fn record(raw: &[u8]) -> ContactRecord {
    ContactRecord {
        username: "peer".into(),
        nickname: None,
        remark: None,
        alias: None,
        large_avatar_url: None,
        small_avatar_url: None,
        raw: raw.to_vec(),
    }
}

// The reply byte strings are written out by hand from the layout the Linux
// 4.1.13.26 parser accepts (proto2, f2 required count, f3 repeated
// {1: name, 2: required uint32 id}); none is produced by our encoder.

#[test]
fn list_reply_keeps_server_order_and_checks_the_count() {
    // {1: {1: 0}, 2: 2, 3: {1: "VIP", 2: 7}, 3: {1: "Work", 2: 3}}
    let reply = b"\x0a\x02\x08\x00\x10\x02\x1a\x07\x0a\x03VIP\x10\x07\x1a\x08\x0a\x04Work\x10\x03";
    assert_eq!(
        decode_label_list(reply).unwrap(),
        vec![
            ContactLabel {
                id: 7,
                name: "VIP".into()
            },
            ContactLabel {
                id: 3,
                name: "Work".into()
            },
        ]
    );
    // An account with no labels: count 0, no entries.
    assert!(decode_label_list(b"\x0a\x02\x08\x00\x10\x00")
        .unwrap()
        .is_empty());
    // Count says 2, one entry.
    assert!(decode_label_list(b"\x0a\x02\x08\x00\x10\x02\x1a\x07\x0a\x03VIP\x10\x07").is_err());
    // Missing required count.
    assert!(decode_label_list(b"\x0a\x02\x08\x00\x1a\x07\x0a\x03VIP\x10\x07").is_err());
    // Repeated ID, and ID 0.
    assert!(decode_label_list(
        b"\x0a\x02\x08\x00\x10\x02\x1a\x05\x0a\x01a\x10\x07\x1a\x05\x0a\x01b\x10\x07"
    )
    .is_err());
    assert!(decode_label_list(b"\x0a\x02\x08\x00\x10\x01\x1a\x05\x0a\x01a\x10\x00").is_err());
    // Service rejection (ret = -1 as a 10-byte varint).
    assert!(
        decode_label_list(b"\x0a\x0b\x08\xff\xff\xff\xff\xff\xff\xff\xff\xff\x01\x10\x00").is_err()
    );
}

#[test]
fn ack_replies_need_a_zero_base_response() {
    assert!(decode_label_ack(b"\x0a\x02\x08\x00").is_ok());
    assert!(decode_label_ack(b"\x0a\x02\x08\x01").is_err());
    assert!(decode_label_ack(b"").is_err());
}

#[test]
fn requests_match_the_official_field_layout() {
    let state = state();
    let base = wire::base_request(&state.device, state.uin, 0).unwrap();
    let with_base = |rest: &[u8]| {
        let mut out = vec![0x0a, base.len() as u8];
        out.extend_from_slice(&base);
        out.extend_from_slice(rest);
        out
    };
    let list = label_list_request(&state).unwrap();
    assert_eq!((list.cgi, list.path.as_str()), LIST_CGI);
    assert_eq!(list.body, with_base(b""));
    crate::validate_contact_rpc(&list).unwrap();
    // Create sends ID 0xffffffff as a 5-byte varint.
    assert_eq!(
        add_labels_request(&state, &["VIP"]).unwrap().body,
        with_base(b"\x10\x01\x1a\x0b\x0a\x03VIP\x10\xff\xff\xff\xff\x0f")
    );
    assert_eq!(
        rename_label_request(
            &state,
            &ContactLabel {
                id: 7,
                name: "Gold".into()
            }
        )
        .unwrap()
        .body,
        with_base(b"\x12\x08\x0a\x04Gold\x10\x07")
    );
    assert_eq!(
        delete_labels_request(&state, &[7, 12]).unwrap().body,
        with_base(b"\x12\x047,12")
    );
    // Clearing still writes field 2 as the empty string.
    let assignments = [
        ContactLabelAssignment {
            username: "peer".into(),
            label_ids: vec![3, 7],
        },
        ContactLabelAssignment {
            username: "other".into(),
            label_ids: vec![],
        },
    ];
    assert_eq!(
        modify_contact_labels_request(&state, &assignments)
            .unwrap()
            .body,
        with_base(b"\x10\x02\x1a\x0b\x0a\x04peer\x12\x033,7\x1a\x09\x0a\x05other\x12\x00")
    );
    // Every builder's CGI and path is on the contact RPC allowlist.
    for rpc in [
        add_labels_request(&state, &["VIP"]).unwrap(),
        delete_labels_request(&state, &[7]).unwrap(),
        modify_contact_labels_request(&state, &assignments).unwrap(),
    ] {
        crate::validate_contact_rpc(&rpc).unwrap();
    }
}

#[test]
fn requests_refuse_what_the_official_client_would_not_send() {
    let state = state();
    for name in ["", "  ", "a,b", "a;b", "a、b", "a，b", "a；b", "tab\there"] {
        assert!(add_labels_request(&state, &[name]).is_err(), "{name:?}");
    }
    assert!(add_labels_request(&state, &[&"x".repeat(36)]).is_ok());
    assert!(add_labels_request(&state, &[&"x".repeat(37)]).is_err());
    // 36 UTF-16 units of CJK text is allowed even though it is 108 bytes.
    assert!(validate_label_name(&"标".repeat(36)).is_ok());
    assert!(add_labels_request(&state, &[]).is_err());
    assert!(delete_labels_request(&state, &[]).is_err());
    assert!(delete_labels_request(&state, &[0]).is_err());
    assert!(delete_labels_request(&state, &[7, 7]).is_err());
    let repeated = ContactLabelAssignment {
        username: "peer".into(),
        label_ids: vec![],
    };
    assert!(modify_contact_labels_request(&state, &[repeated.clone(), repeated]).is_err());
}

#[test]
fn label_id_lists_parse_like_the_official_comma_string() {
    assert_eq!(parse_label_ids("3,7").unwrap(), vec![3, 7]);
    assert_eq!(parse_label_ids("").unwrap(), Vec::<u32>::new());
    assert_eq!(parse_label_ids("3,,7,").unwrap(), vec![3, 7]);
    assert_eq!(parse_label_ids("7,3,7").unwrap(), vec![7, 3]);
    for invalid in ["a", "0", "-1", "+3", "4294967296", "3;7"] {
        assert!(parse_label_ids(invalid).is_err(), "{invalid}");
    }
    // ModContact field 61: absent, empty and set are three different answers.
    assert_eq!(contact_label_list(&record(b"\x0a\x00")).unwrap(), None);
    assert_eq!(
        contact_label_list(&record(b"\xea\x03\x00")).unwrap(),
        Some(String::new())
    );
    assert_eq!(
        contact_label_list(&record(b"\xea\x03\x033,7")).unwrap(),
        Some("3,7".into())
    );
}
