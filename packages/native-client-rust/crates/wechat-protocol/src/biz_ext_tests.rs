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

#[test]
fn biz_profile_v2_and_menu_ecs_roundtrip() {
    let acc = account();
    let req = encode_biz_profile_v2_request(&acc, "gh_demo", b"", 10, 123).unwrap();
    let rf = p::decode(&req).unwrap();
    assert_eq!(opt_u32(&rf, 3).unwrap(), Some(0));

    let ma = p::message(&[p::bytes(1, b"wxshop"), p::bytes(3, b"pages/shop")]).unwrap();
    let jump = p::message(&[p::bytes(2, &ma)]).unwrap();
    let ecs = p::message(&[p::bytes(2, &jump)]).unwrap();
    let btn = p::message(&[
        p::uint(1, 7),
        p::uint(2, 1),
        p::bytes(3, b"Shop"),
        p::bytes(4, b"menu_shop"),
        p::bytes(10, &ecs),
    ])
    .unwrap();
    let menu_info = p::message(&[p::bytes(4, &btn)]).unwrap();
    let svc_info = p::message(&[p::bytes(1, &menu_info)]).unwrap();
    let detail = p::message(&[
        p::bytes(1, b"Hello Biz"),
        p::bytes(2, b"Digest"),
        p::bytes(5, b"https://mp.weixin.qq.com/s/demo"),
        p::uint(42, 1700000000),
    ])
    .unwrap();
    let app_msg = p::message(&[p::bytes(2, &detail)]).unwrap();
    let msg = p::message(&[p::bytes(6, &app_msg)]).unwrap();
    let paging = p::message(&[p::bytes(1, b"cur1"), p::uint(2, 0)]).unwrap();
    let msg_list = p::message(&[p::bytes(1, &msg), p::bytes(5, &paging)]).unwrap();
    let base_info =
        p::message(&[p::uint(1, 12), p::uint(3, 1), p::bytes(8, b"Demo Account")]).unwrap();
    let name_card = p::message(&[p::bytes(2, b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789")]).unwrap();
    let resp = p::message(&[
        p::bytes(1, &base_ok()),
        p::bytes(3, &base_info),
        p::bytes(4, &msg_list),
        p::bytes(7, &svc_info),
        p::bytes(23, &name_card),
    ])
    .unwrap();
    let decoded = decode_biz_profile_v2_response(&resp, "gh_demo").unwrap();
    assert_eq!(decoded.nickname.as_deref(), Some("Demo Account"));
    assert!(decoded.is_subscribed);
    assert!(decoded.signature.is_none());
    assert!(decoded.has_more);
    assert_eq!(decoded.articles.len(), 1);
    assert_eq!(
        decoded.menu_buttons[0].ecs_mini_app_id.as_deref(),
        Some("wxshop")
    );
}

#[test]
fn click_command_and_subscribe_msg_roundtrip() {
    let acc = account();
    let click = encode_click_command_request(&acc, "gh_demo", 3, "k1", 0).unwrap();
    let cf = p::decode(&click).unwrap();
    assert_eq!(opt_u32(&cf, 2).unwrap(), Some(1));
    assert!(
        decode_click_command_response(&p::message(&[p::bytes(1, &base_ok())]).unwrap()).is_ok()
    );

    let _ = encode_get_subscribe_msg_request(&acc, "gh_demo").unwrap();
    let _ = encode_set_subscribe_msg_request(&acc, "gh_demo", false).unwrap();
    let item = p::message(&[
        p::bytes(1, b"tpl_1"),
        p::bytes(4, b"Order Update"),
        p::uint(8, 1),
    ])
    .unwrap();
    let sub_resp =
        p::message(&[p::bytes(1, &base_ok()), p::bytes(2, &item), p::uint(9, 1)]).unwrap();
    let sub = decode_subscribe_msg_response(&sub_resp).unwrap();
    assert!(sub.is_open);
    assert_eq!(sub.items[0].template_id, "tpl_1");
}

#[test]
fn recommend_feeds_v2_and_routes_roundtrip() {
    let acc = account();
    let req = encode_recommend_feeds_v2_request(&acc, 1, Some(b"buf")).unwrap();
    assert!(!req.is_empty());
    let biz_info = p::message(&[p::bytes(1, b"gh_news"), p::bytes(2, b"News")]).unwrap();
    let im = p::message(&[
        p::bytes(1, b"<em>Top</em> Story"),
        p::bytes(3, b"https://mp.weixin.qq.com/s/1"),
        p::bytes(4, b"https://img.example.test/1.jpg"),
        p::uint(7, 5),
    ])
    .unwrap();
    let item = p::message(&[p::bytes(1, &biz_info), p::bytes(2, &im)]).unwrap();
    let card = p::message(&[p::bytes(2, &item), p::bytes(5, b"card1")]).unwrap();
    let resp = p::message(&[
        p::bytes(1, &base_ok()),
        p::bytes(2, &card),
        p::bytes(5, b"next"),
    ])
    .unwrap();
    let page = decode_recommend_feeds_v2_response(&resp).unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].title, "Top Story");
    assert_eq!(page.items[0].item_type, "video");
    assert!(page.has_more);
}
