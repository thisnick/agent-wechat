use super::*;
use crate::errors::{Service, ServiceRejected};
use crate::favorites_ext::*;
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
fn moments_tags_sticky_withta_and_bgm_roundtrip() {
    let acc = state();

    let list_req = encode_sns_tag_list_request(&acc, 1).unwrap();
    assert_eq!(opt_u64(&p::decode(&list_req).unwrap(), 2).unwrap(), Some(1));
    let tag_msg = p::message(&[
        p::uint(1, 7),
        p::bytes(2, b"Family"),
        p::bytes(4, b"wxid_alice"),
    ])
    .unwrap();
    let list_reply = p::message(&[p::bytes(1, &base_ok()), p::bytes(5, &tag_msg)]).unwrap();
    let tags = decode_sns_tag_list_response(&list_reply).unwrap();
    assert_eq!(tags.len(), 1);
    assert_eq!(tags[0].tag_id, 7);
    assert_eq!(tags[0].tag_name, "Family");
    assert_eq!(tags[0].members, vec!["wxid_alice".to_string()]);

    let _ = encode_sns_tag_option_request(&acc, 1, 7, "Family").unwrap();
    let opt_reply = p::message(&[p::bytes(1, &base_ok()), p::bytes(2, &tag_msg)]).unwrap();
    assert_eq!(
        decode_sns_tag_option_response(&opt_reply)
            .unwrap()
            .unwrap()
            .tag_id,
        7
    );

    let mem_req =
        encode_sns_tag_member_option_request(&acc, 1, 7, "Family", &["wxid_bob".into()]).unwrap();
    assert!(p::optional_data(&p::decode(&mem_req).unwrap(), 6)
        .unwrap()
        .is_some());
    decode_sns_tag_member_option_response(&p::message(&[p::bytes(1, &base_ok())]).unwrap())
        .unwrap();

    let sticky_req = encode_sns_sticky_on_top_request(&acc, 999, true).unwrap();
    assert_eq!(
        opt_u64(&p::decode(&sticky_req).unwrap(), 3).unwrap(),
        Some(1)
    );
    decode_sns_sticky_on_top_response(&p::message(&[p::bytes(1, &base_ok())]).unwrap()).unwrap();

    let wt_req = encode_sns_with_ta_page_request(&acc, "wxid_alice", Some(500), 20).unwrap();
    assert_eq!(opt_u64(&p::decode(&wt_req).unwrap(), 3).unwrap(), Some(500));
    let xml = b"<TimelineObject><contentDesc>Trip</contentDesc><thumb>https://img.example.test/t.jpg</thumb></TimelineObject>";
    let obj = p::message(&[
        p::uint(1, 1001),
        p::bytes(2, b"wxid_alice"),
        p::bytes(3, b"Alice"),
        p::uint(4, 1_700_000_000),
        p::bytes(5, &p::buffer(xml)),
    ])
    .unwrap();
    let wt_reply = p::message(&[
        p::bytes(1, &base_ok()),
        p::bytes(2, &obj),
        p::uint(4, 1001),
        p::uint(5, 1),
    ])
    .unwrap();
    let page = decode_sns_with_ta_page_response(&wt_reply).unwrap();
    assert!(page.has_more);
    assert_eq!(page.min_feed_id.as_deref(), Some("1001"));
    assert_eq!(page.items[0].content_desc, "Trip");
    assert_eq!(
        page.items[0].thumb_url.as_deref(),
        Some("https://img.example.test/t.jpg")
    );

    let _ = encode_sns_bgm_search_request(&acc, "piano").unwrap();
    let bgm_msg = p::message(&[
        p::bytes(1, b"m1"),
        p::bytes(2, b"https://cdn.example.test/m1.mp3"),
        p::uint(3, 15),
        p::bytes(4, b"Nocturne"),
        p::bytes(5, b"Composer"),
        p::bytes(6, b"Line one"),
    ])
    .unwrap();
    let bgm_reply = p::message(&[p::bytes(1, &base_ok()), p::bytes(2, &bgm_msg)]).unwrap();
    let bgm = decode_sns_bgm_search_response(&bgm_reply).unwrap();
    assert_eq!(bgm.len(), 1);
    assert_eq!(bgm[0].song_name, "Nocturne");
    assert_eq!(bgm[0].lyrics, vec!["Line one".to_string()]);
}

#[test]
fn moments_search_object_and_favorites_star_roundtrip() {
    let acc = state();
    let _ = encode_sns_search_object_request(&acc, "coffee", "cur1", "").unwrap();
    let obj_empty = p::message(&[
        p::uint(1, 2002),
        p::bytes(2, b"wxid_bob"),
        p::bytes(3, b"Bob"),
        p::uint(4, 1_700_000_010),
    ])
    .unwrap();
    let item_empty = p::message(&[p::bytes(1, &obj_empty)]).unwrap();
    let reply = p::message(&[p::bytes(1, &base_ok()), p::bytes(2, &item_empty)]).unwrap();
    let hits = decode_sns_search_object_response(&reply).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].title, "Moments post");
    assert_eq!(hits[0].summary, "From Bob");

    let err_reply = p::message(&[p::bytes(1, &base_err(-12))]).unwrap();
    let err = decode_sns_tag_list_response(&err_reply).unwrap_err();
    assert_eq!(
        ServiceRejected::find(&err).unwrap().service,
        Service::Moments
    );

    let _ = encode_enable_fav_star_request(&acc).unwrap();
    decode_enable_fav_star_response(&p::message(&[p::bytes(1, &base_ok())]).unwrap()).unwrap();

    let star_req = encode_star_fav_request(&acc, 77, true).unwrap();
    assert_eq!(
        opt_u64(&p::decode(&star_req).unwrap(), 2).unwrap(),
        Some(77)
    );
    assert_eq!(opt_u64(&p::decode(&star_req).unwrap(), 3).unwrap(), Some(1));
    decode_star_fav_response(&p::message(&[p::bytes(1, &base_ok())]).unwrap()).unwrap();

    let fav_err = decode_star_fav_response(&err_reply).unwrap_err();
    assert_eq!(
        ServiceRejected::find(&fav_err).unwrap().service,
        Service::Favorites
    );
}
