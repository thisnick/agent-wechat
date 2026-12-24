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

fn sample_obj() -> Vec<u8> {
    let media = p::message(&[
        p::bytes(1, b"http://wxapp.tc.qq.com/v/1.mp4"),
        p::uint(3, 4),
        p::uint(4, 15),
        p::bytes(12, b"key123"),
        p::bytes(13, b"token=abc"),
    ])
    .unwrap();
    let desc = p::message(&[p::bytes(1, b"<em>Clip</em>"), p::bytes(2, &media)]).unwrap();
    p::message(&[
        p::uint(1, 9001),
        p::bytes(2, b"Creator"),
        p::bytes(3, b"v2_demo@finder"),
        p::bytes(4, &desc),
        p::uint(14, 12),
        p::uint(15, 3),
        p::bytes(25, b"nonce9001"),
    ])
    .unwrap()
}

#[test]
fn finder_stream_search_and_user_page_roundtrip() {
    let acc = account();
    let obj = sample_obj();
    let _ = encode_finder_stream_request(&acc, 1, None, 1700).unwrap();
    let st = decode_finder_stream_response(
        &p::message(&[p::bytes(1, &base_ok()), p::bytes(2, &obj), p::uint(24, 1)]).unwrap(),
    )
    .unwrap();
    assert!(st.has_more);
    assert_eq!(st.feeds[0].object_id, "9001");
    assert_eq!(
        st.feeds[0].media_url.as_deref(),
        Some("https://finder.video.qq.com/v/1.mp4?token=abc")
    );

    let _ = encode_finder_search_request(&acc, "clip", 0, None, 1700).unwrap();
    let sr = decode_finder_search_response(
        &p::message(&[
            p::bytes(1, &base_ok()),
            p::uint(3, 1),
            p::uint(4, 1),
            p::bytes(5, &obj),
        ])
        .unwrap(),
        0,
    )
    .unwrap();
    assert_eq!(sr.offset, 1);
    assert!(sr.has_more);

    let _ = encode_finder_user_page_request(&acc, "v2_demo@finder", 0, None, 1700).unwrap();
    let contact = p::message(&[p::bytes(1, b"v2_demo@finder"), p::bytes(2, b"Creator")]).unwrap();
    let up = decode_finder_user_page_response(
        &p::message(&[
            p::bytes(1, &base_ok()),
            p::bytes(2, &obj),
            p::bytes(5, &contact),
            p::uint(6, 5),
            p::uint(9, 100),
        ])
        .unwrap(),
    )
    .unwrap();
    assert_eq!(up.creator.unwrap().fans_count, 100);
}

#[test]
fn finder_interactions_lists_and_comments_roundtrip() {
    let acc = account();
    let obj = sample_obj();
    let _ = encode_finder_user_page_preview_request(&acc, "wxid_f", "", 1, 1700).unwrap();
    let _ = encode_finder_comments_request(&acc, 9001, "n1", "v2_demo@finder", None, 1700).unwrap();
    let cm = p::message(&[
        p::bytes(2, b"Bob"),
        p::bytes(3, b"Nice!"),
        p::uint(4, 7),
        p::uint(9, 1700),
        p::uint(13, 2),
    ])
    .unwrap();
    let cm_resp = decode_finder_comments_response(
        &p::message(&[p::bytes(1, &base_ok()), p::bytes(2, &cm), p::bytes(3, &obj)]).unwrap(),
    )
    .unwrap();
    assert_eq!(cm_resp.comments[0].comment_id, "7");

    let _ = encode_finder_like_request(&acc, 9001, "n1", false, 1700).unwrap();
    let _ = encode_finder_fav_request(&acc, 9001, "n1", true, 1700).unwrap();
    let _ = encode_finder_comment_post_request(&acc, 9001, "n1", "hi", "c1", 1700).unwrap();
    assert_eq!(
        decode_finder_comment_post_response(
            &p::message(&[p::bytes(1, &base_ok()), p::uint(2, 88)]).unwrap()
        )
        .unwrap()
        .comment_id
        .as_deref(),
        Some("88")
    );
    let _ = encode_finder_follow_request(&acc, "v2_demo@finder", 9001, "n1", false, 1700).unwrap();
    let _ = encode_finder_follow_list_request(&acc, None, 1700).unwrap();
    let _ = encode_finder_liked_list_request(&acc, None, 1700).unwrap();
    let _ = encode_finder_history_request(&acc, None, 1700).unwrap();
    let _ = encode_finder_topic_list_request(&acc, "travel", None, 1700).unwrap();
    assert!(decode_finder_ok_response(&p::message(&[p::bytes(1, &base_ok())]).unwrap()).is_ok());
    assert_eq!(
        decode_finder_feed_list_response(
            &p::message(&[p::bytes(1, &base_ok()), p::bytes(2, &obj)]).unwrap()
        )
        .unwrap()
        .feeds
        .len(),
        1
    );
}
