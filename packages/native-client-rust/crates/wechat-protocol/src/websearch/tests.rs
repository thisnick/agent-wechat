use super::*;
use crate::protobuf as p;
use crate::{Service, ServiceRejected};

fn ok_base() -> Vec<u8> {
    p::message(&[p::uint(1, 0), p::bytes(2, b"")]).unwrap()
}

#[test]
fn web_search_and_pardus_and_tts_roundtrip() {
    assert_eq!(search_business_type_for_category("officialAccounts"), 1);
    assert_eq!(search_business_type_for_category("wxindex"), 8192);
    assert_eq!(search_business_type_for_category("channels"), 4_194_304);

    let ws_req =
        encode_web_search_request("AI", 2, 20, 10, "sid", "sess", &[("verticalType", "news")])
            .unwrap();
    let wf = p::decode(&ws_req).unwrap();
    assert_eq!(opt_str(&wf, 2).unwrap().as_deref(), Some("AI"));
    assert_eq!(opt_u32(&wf, 3).unwrap(), Some(10));
    assert_eq!(opt_u32(&wf, 8).unwrap(), Some(20));

    let guide_req = encode_search_guide_request(0, 20, 1, "s", "r").unwrap();
    assert_eq!(
        opt_u32(&p::decode(&guide_req).unwrap(), 1).unwrap(),
        Some(20)
    );
    let cfg_req = encode_web_search_config_request(20, 0).unwrap();
    assert_eq!(
        opt_u32(&p::decode(&cfg_req).unwrap(), 1).unwrap(),
        Some(WEB_SEARCH_CLI_VERSION)
    );
    let q_req = encode_search_web_query_request("{\"query\":\"hi\"}", "r1").unwrap();
    assert_eq!(
        opt_str(&p::decode(&q_req).unwrap(), 2).unwrap().as_deref(),
        Some("r1")
    );
    let p_req = encode_pardus_search_request("rust", 1, 20, "s", "r").unwrap();
    assert_eq!(
        opt_str(&p::decode(&p_req).unwrap(), 1).unwrap().as_deref(),
        Some("rust")
    );

    let json = serde_json::json!({
        "continueFlag": 1,
        "sugWords": ["Rust <b>Lang</b>"],
        "data": [{
            "title": "<em>Hello</em> World",
            "digest": "Summary",
            "docUrl": "https://mp.weixin.qq.com/s/abc",
            "source": "Tech"
        }]
    })
    .to_string();
    let resp = p::message(&[
        p::bytes(1, &ok_base()),
        p::uint(3, 20),
        p::bytes(4, json.as_bytes()),
    ])
    .unwrap();
    let reply = decode_web_search_response(&resp, "articles").unwrap();
    assert_eq!(reply.next_offset, 20);
    assert!(reply.has_more);
    assert_eq!(reply.suggestions, vec!["Rust Lang"]);
    assert_eq!(reply.items.len(), 1);
    assert_eq!(reply.items[0].title, "Hello World");

    let comm = p::message(&[
        p::bytes(1, b"gh_test"),
        p::bytes(2, b"<b>Acct</b>"),
        p::bytes(3, b"Desc"),
    ])
    .unwrap();
    let biz = p::message(&[p::bytes(1, &comm)]).unwrap();
    let bucket = p::message(&[p::bytes(2, &biz)]).unwrap();
    let p_resp = p::message(&[p::bytes(1, &ok_base()), p::bytes(4, &bucket)]).unwrap();
    let pr = decode_pardus_search_response(&p_resp, "officialAccounts").unwrap();
    assert_eq!(pr.items[0].biz_username.as_deref(), Some("gh_test"));
    assert_eq!(pr.items[0].title, "Acct");

    let tts_resp = p::message(&[
        p::bytes(1, &ok_base()),
        p::bytes(
            2,
            br#"{"playUrl":"https://cdn.example/tts.mp3","text":"<b>Hi</b>"}"#,
        ),
    ])
    .unwrap();
    let tts = decode_search_tts_response(&tts_resp).unwrap();
    assert_eq!(tts.play_url.as_deref(), Some("https://cdn.example/tts.mp3"));
    assert_eq!(tts.tts_text.as_deref(), Some("Hi"));
}

#[test]
fn topstory_feeds_comments_and_blocklist_roundtrip() {
    let rec_req = encode_web_recommend_request(0, 100201, 21, 15, "sid", "sess").unwrap();
    assert_eq!(
        opt_u32(&p::decode(&rec_req).unwrap(), 13).unwrap(),
        Some(100201)
    );

    let js = serde_json::json!({
        "data": [{
            "docId": "d1",
            "title": "Top <em>Story</em>",
            "docUrl": "https://mp.weixin.qq.com/s/ts1",
            "source": "News",
            "isColike": true,
            "wowCount": 12
        }]
    })
    .to_string();
    let rec_resp = p::message(&[
        p::bytes(1, &ok_base()),
        p::uint(3, 15),
        p::bytes(4, js.as_bytes()),
    ])
    .unwrap();
    let reply = decode_web_recommend_response(&rec_resp).unwrap();
    assert_eq!(reply.items.len(), 1);
    assert_eq!(reply.items[0].title, "Top Story");
    assert!(reply.items[0].is_wow);
    assert_eq!(reply.items[0].wow_count, 12);

    let article = p::message(&[
        p::bytes(1, b"https://mp.weixin.qq.com/s/f1"),
        p::bytes(2, b"Flow Title"),
        p::bytes(3, b"Author"),
    ])
    .unwrap();
    let lite = p::message(&[p::bytes(3, &article)]).unwrap();
    let item = p::message(&[p::bytes(2, &lite), p::bytes(6, b"id1")]).unwrap();
    let flow_resp = p::message(&[
        p::bytes(1, &ok_base()),
        p::bytes(2, &item),
        p::bytes(3, b"cur"),
        p::uint(4, 1),
    ])
    .unwrap();
    let flow = decode_search_recommend_flow_response(&flow_resp).unwrap();
    assert_eq!(flow.items.len(), 1);
    assert!(flow.has_more);

    let block_item = p::message(&[p::bytes(1, b"wxid_a")]).unwrap();
    let block_resp = p::message(&[
        p::bytes(1, &ok_base()),
        p::bytes(2, &block_item),
        p::uint(3, 0),
        p::uint(6, 42),
    ])
    .unwrap();
    let br = decode_get_colike_block_list_response(&block_resp).unwrap();
    assert_eq!(br.block_usernames, vec!["wxid_a"]);
    assert_eq!(br.block_version, 42);

    assert!(encode_colike_post_request(1, "{}", "hi", "r").is_ok());
    assert!(
        encode_topstory_post_comment_request("r", "d1", "c", "u", "t", "s", 21, None, None).is_ok()
    );
    assert!(encode_topstory_set_comment_request("d1", "c1", 1, "r", "s").is_ok());
    assert!(encode_colike_block_request(1, &["wxid_a".into()]).is_ok());
    assert!(decode_topstory_ok_response(&p::message(&[p::bytes(1, &ok_base())]).unwrap()).is_ok());
    let pc = p::message(&[p::bytes(1, &ok_base()), p::bytes(2, b"cid_1")]).unwrap();
    assert_eq!(
        decode_topstory_post_comment_response(&pc)
            .unwrap()
            .as_deref(),
        Some("cid_1")
    );
}

#[test]
fn web_search_surfaces_negative_json_error_code() {
    let payload = serde_json::json!({ "ret": -10002, "msg": "rejected" }).to_string();
    let resp = p::message(&[p::bytes(1, &ok_base()), p::bytes(4, payload.as_bytes())]).unwrap();
    let err = decode_web_search_response(&resp, "articles").unwrap_err();
    let rejected = ServiceRejected::find(&err).expect("expected ServiceRejected");
    assert_eq!(rejected.service, Service::WebSearch);
    assert_eq!(rejected.code, -10002);
}
