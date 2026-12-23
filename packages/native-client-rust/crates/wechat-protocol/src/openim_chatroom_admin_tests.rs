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
fn kefu_contact_roundtrip_and_validation() {
    let kf_user = "1234567890@kefu.openim";
    let rpc = kefu_contact_request(kf_user, OPENIM_KEFU_DEFAULT_SCENE).unwrap();
    assert_eq!(rpc.cgi, 4010);
    assert!(kefu_contact_request("bad@openim", 13).is_err());
    assert!(kefu_contact_request("@kefu.openim", 13).is_err());

    let custom_json =
        r#"{"custom_info":[{"title":"Support","detail":[{"desc":"Online Desk","desc_type":0}]}]}"#;
    let custom_msg = p::message(&[p::uint(1, 1), p::bytes(2, custom_json.as_bytes())]).unwrap();
    let contact = p::message(&[
        p::bytes(1, kf_user.as_bytes()),
        p::bytes(2, b"Synthetic Support"),
        p::bytes(3, b"https://example.test/big.png"),
        p::bytes(4, b"https://example.test/small.png"),
        p::bytes(7, b"wording_1"),
        p::bytes(10, &custom_msg),
        p::bytes(11, b"3552365301"),
        p::bytes(13, b"v2_finder_kefu"),
    ])
    .unwrap();
    let base_ok = p::message(&[p::uint(1, 0)]).unwrap();
    let resp = p::message(&[p::bytes(1, &base_ok), p::bytes(2, &contact)]).unwrap();
    let detail = decode_kefu_contact(&resp, kf_user).unwrap();
    assert_eq!(detail.nickname.as_deref(), Some("Synthetic Support"));
    assert_eq!(detail.custom_info.len(), 1);
    assert_eq!(detail.custom_info[0].value, "Online Desk");
    assert!(decode_kefu_contact(&resp, "other@kefu.openim").is_err());
}

#[test]
fn openim_chatroom_admin_requests_and_decoders() {
    let room = "123@im.chatroom";
    assert_eq!(chatroom_member_detail_request(room, 0).unwrap().cgi, 942);
    assert_eq!(chatroom_qrcode_request(room).unwrap().cgi, 890);
    assert_eq!(
        revoke_chatroom_qrcode_request(room, "qr_1").unwrap().cgi,
        772
    );
    assert_eq!(
        add_chatroom_member_request(room, &["peer_a".into()], Some("hi"))
            .unwrap()
            .cgi,
        814
    );
    assert_eq!(
        del_chatroom_member_request(room, &["peer_a".into()])
            .unwrap()
            .cgi,
        943
    );
    assert_eq!(
        set_chatroom_admin_request(room, &["peer_a".into()], true)
            .unwrap()
            .cgi,
        776
    );
    assert_eq!(
        set_chatroom_admin_request(room, &["peer_a".into()], false)
            .unwrap()
            .cgi,
        3677
    );
    assert_eq!(mod_chatroom_owner_request(room, "peer_b").unwrap().cgi, 811);
    assert_eq!(
        approve_chatroom_invite_request(room, "inviter", &["peer_c".into()], "tkt")
            .unwrap()
            .cgi,
        941
    );
    assert_eq!(
        associate_chatroom_manage_info_request("123@chatroom")
            .unwrap()
            .cgi,
        3553
    );
    assert_eq!(
        upgrade_associate_chatroom_request("123@chatroom", Some("tkt"))
            .unwrap()
            .cgi,
        3927
    );
    assert_eq!(
        upgrade_chatroom_request(&test_state(), "123@chatroom")
            .unwrap()
            .cgi,
        482
    );
    assert!(chatroom_qrcode_request("123@chatroom").is_err());

    let base_ok = p::message(&[p::int32(1, 0)]).unwrap();
    let member = p::message(&[
        p::bytes(1, b"peer_1"),
        p::bytes(2, b"Alice"),
        p::bytes(3, b"Alice (Corp)"),
        p::uint(6, 1),
    ])
    .unwrap();
    let member_data = p::message(&[p::bytes(1, &member)]).unwrap();
    let members_resp = p::message(&[p::bytes(1, &base_ok), p::bytes(3, &member_data)]).unwrap();
    let members = decode_chatroom_member_detail(&members_resp).unwrap();
    assert_eq!(members.len(), 1);
    assert_eq!(members[0].display_name, "Alice (Corp)");

    let qr_resp = p::message(&[
        p::bytes(1, &base_ok),
        p::bytes(2, b"PNG_BYTES"),
        p::bytes(3, b"Valid for 7 days"),
    ])
    .unwrap();
    let qr = decode_chatroom_qrcode(&qr_resp).unwrap();
    assert_eq!(qr.image_bytes, b"PNG_BYTES");
    assert_eq!(qr.footer_wording.as_deref(), Some("Valid for 7 days"));

    let info_resp = p::message(&[
        p::bytes(1, &base_ok),
        p::bytes(2, b"up_tkt"),
        p::bytes(4, b"Ready to upgrade"),
    ])
    .unwrap();
    let info = decode_associate_chatroom_manage_info(&info_resp).unwrap();
    assert_eq!(info.upgrade_ticket.as_deref(), Some("up_tkt"));
    assert_eq!(info.popup_wording.as_deref(), Some("Ready to upgrade"));
}
