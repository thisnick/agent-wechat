use super::*;
use crate::errors::{Service, ServiceRejected};
use crate::payments_ext::*;
use crate::protobuf as p;
use crate::{AccountState, AuthSnapshot, DeviceProfile};

fn state() -> AccountState {
    AccountState {
        schema: 1,
        device: DeviceProfile {
            device_id: b"0123456789abcdef".to_vec(),
            device_type: "UnifiedPCLinux x86_64".into(),
            client_version: -227271398,
        },
        uin: 42,
        own_username: "wxid_example".into(),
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

fn base_err(code: i32) -> Vec<u8> {
    p::message(&[p::int32(1, code), p::bytes(2, b"")]).unwrap()
}

#[test]
fn payments_aa_detail_cover_and_story_roundtrip() {
    let acc = state();
    let req =
        encode_aa_query_detail_request(&acc, "bill_1", "123@chatroom", 1, Some("sig"), Some(2))
            .unwrap();
    let rf = p::decode(&req).unwrap();
    assert_eq!(
        p::optional_data(&rf, 2).unwrap(),
        Some(b"bill_1".as_slice())
    );
    let payer = p::message(&[p::bytes(1, b"wxid_a"), p::uint(2, 500), p::uint(4, 1)]).unwrap();
    let reply = p::message(&[
        p::bytes(1, &base_ok()),
        p::int32(2, 0),
        p::bytes(4, b"bill_1"),
        p::bytes(5, b"Dinner"),
        p::uint(8, 1000),
        p::uint(9, 2),
        p::bytes(22, &payer),
    ])
    .unwrap();
    let detail = decode_aa_query_detail_response(&reply).unwrap();
    assert_eq!(detail.title, "Dinner");
    assert_eq!(detail.payers.len(), 1);
    assert_eq!(detail.payers[0].total_pay_amount, 500);

    let _ = encode_my_red_packet_covers_request(&acc, 1_700_000_000).unwrap();
    let jump = p::message(&[p::bytes(6, br#"{"packet_id":"pkt_42"}"#)]).unwrap();
    let cover = p::message(&[p::uint(3, 2), p::bytes(4, &jump)]).unwrap();
    let cover_reply = p::message(&[p::bytes(1, &base_ok()), p::bytes(2, &cover)]).unwrap();
    let covers = decode_my_red_packet_covers_response(&cover_reply).unwrap();
    assert_eq!(covers.len(), 1);
    assert_eq!(covers[0].title, "Red Packet Cover");
    assert_eq!(covers[0].packet_id.as_deref(), Some("pkt_42"));
    assert_eq!(covers[0].remain, 2);

    let _ = encode_red_packet_story_request(&acc, "pkt_42").unwrap();
    let media = p::message(&[p::bytes(2, b"https://cdn.example.test/v.mp4")]).unwrap();
    let story_msg = p::message(&[
        p::bytes(1, b"Story"),
        p::bytes(9, b"Corp"),
        p::bytes(15, b"pkt_42"),
        p::bytes(10, &media),
    ])
    .unwrap();
    let story_reply = p::message(&[p::bytes(1, &base_ok()), p::bytes(2, &story_msg)]).unwrap();
    let story = decode_red_packet_story_response(&story_reply)
        .unwrap()
        .unwrap();
    assert_eq!(story.title, "Story");
    assert_eq!(
        story.media_urls,
        vec!["https://cdn.example.test/v.mp4".to_string()]
    );

    let err = decode_red_packet_story_response(&p::message(&[p::bytes(1, &base_err(-7))]).unwrap())
        .unwrap_err();
    assert_eq!(
        ServiceRejected::find(&err).unwrap().service,
        Service::Payments
    );
}

#[test]
fn rcpt_info_uses_exact_base_response_tags() {
    let acc = state();
    let node = RcptAddressNode {
        id: 5,
        name: "Alice".into(),
        phone: "13800138000".into(),
        province: "State".into(),
        city: "City".into(),
        district: "Dist".into(),
        detail: "1 Main St".into(),
        zipcode: "100000".into(),
    };
    let encoded_node = encode_rcpt_node(&node).unwrap();
    let list_msg = p::message(&[p::bytes(2, &encoded_node)]).unwrap();

    let _ = encode_rcpt_query_request(&acc, 100).unwrap();
    let q_reply = p::message(&[p::bytes(1, &list_msg), p::bytes(3, &base_ok())]).unwrap();
    assert_eq!(
        decode_rcpt_query_response(&q_reply).unwrap(),
        vec![node.clone()]
    );

    let _ = encode_rcpt_add_request(&acc, &node).unwrap();
    let _ = encode_rcpt_update_request(&acc, &node).unwrap();
    let add_reply = p::message(&[p::bytes(1, &list_msg), p::bytes(2, &base_ok())]).unwrap();
    assert_eq!(
        decode_rcpt_add_response(&add_reply).unwrap(),
        vec![node.clone()]
    );
    assert_eq!(
        decode_rcpt_update_response(&add_reply).unwrap(),
        vec![node.clone()]
    );

    let _ = encode_rcpt_remove_request(&acc, 5).unwrap();
    let rm_reply = p::message(&[p::bytes(2, &list_msg), p::bytes(3, &base_ok())]).unwrap();
    assert_eq!(
        decode_rcpt_remove_response(&rm_reply).unwrap(),
        vec![node.clone()]
    );

    let _ = encode_rcpt_analyse_request(&acc, "Alice 1 Main St").unwrap();
    let an_reply = p::message(&[p::bytes(1, &base_ok()), p::bytes(2, &encoded_node)]).unwrap();
    assert_eq!(decode_rcpt_analyse_response(&an_reply).unwrap(), Some(node));

    let err_q = p::message(&[p::bytes(3, &base_err(-5))]).unwrap();
    let err = decode_rcpt_query_response(&err_q).unwrap_err();
    assert_eq!(
        ServiceRejected::find(&err).unwrap().service,
        Service::Lifestyle
    );
}

#[test]
fn autofill_invoice_and_card_pack_roundtrip() {
    let acc = state();
    let item = InvoiceTitleItem {
        id: 3,
        title_type: "0".into(),
        title: "Acme Corp".into(),
        tax_number: "TAX123".into(),
        ..Default::default()
    };
    let _ = encode_autofill_get_invoice_request(&acc, "", false).unwrap();
    let json_reply = concat!(
        r#"{"user_info_list":[{"group_key":"invoice_info","group_id":3,"#,
        r#""group_info_list":[{"key":"invoice_info.title","value":"Acme Corp"},"#,
        r#"{"key":"invoice_info.tax_number","value":"TAX123"}]}]}"#
    )
    .as_bytes();
    let get_reply = p::message(&[p::bytes(1, &base_ok()), p::bytes(2, json_reply)]).unwrap();
    let (items, _) = decode_autofill_get_invoice_response(&get_reply).unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].title, "Acme Corp");
    assert_eq!(items[0].tax_number, "TAX123");

    let _ = encode_autofill_save_invoice_request(&acc, "", &item).unwrap();
    decode_autofill_save_invoice_response(&p::message(&[p::bytes(1, &base_ok())]).unwrap())
        .unwrap();
    let _ = encode_autofill_delete_invoice_request(&acc, "", 3).unwrap();
    decode_autofill_delete_invoice_response(&p::message(&[p::bytes(1, &base_ok())]).unwrap())
        .unwrap();

    let layout_req = encode_cards_layout_request(&acc, 25.0, 121.5, 1, b"").unwrap();
    let lf = p::decode(&layout_req).unwrap();
    assert!(matches!(
        p::optional(&lf, 2).unwrap(),
        Some(p::Value::Fixed64(_))
    ));
    let _ = encode_cards_homepage_request(&acc, 25.0, 121.5, b"", b"").unwrap();

    let elem = p::message(&[
        p::uint(1, 9),
        p::bytes(2, b"Passes"),
        p::bytes(4, b"2 items"),
    ])
    .unwrap();
    let home = p::message(&[p::bytes(1, &elem)]).unwrap();
    let cards_reply = p::message(&[
        p::bytes(1, &base_ok()),
        p::bytes(2, br#"{"card_list":[{"card_id":"c1","title":"Coffee"}]}"#),
        p::bytes(4, &home),
    ])
    .unwrap();
    let cards = decode_card_pack_response(&cards_reply).unwrap();
    assert_eq!(cards.len(), 2);
    assert_eq!(cards[0].card_type, "Coupon");
    assert_eq!(cards[1].brand_name, "WeChat Cards");
    assert_eq!(cards[1].card_type, "Card Category");
}
