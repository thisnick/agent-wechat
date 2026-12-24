use super::*;
#[test]
fn recommend_panel_emoji_accepts_ret_2_has_more() {
    let req = encode_recommend_panel_emoji_request("happy", "wxid_f", "sess1", Some(b"c1"), 2, 1)
        .unwrap();
    let rf = p::decode(&req).unwrap();
    assert_eq!(opt_str(&rf, 1).unwrap().as_deref(), Some("happy"));

    let base_more = p::message(&[p::int32(1, 2), p::bytes(2, b"")]).unwrap();
    let emoji = p::message(&[
        p::bytes(1, b"deadbeef"),
        p::bytes(2, b"https://cdn.example.test/e.gif"),
        p::bytes(16, b"fallback meaning"),
    ])
    .unwrap();
    let row = p::message(&[p::bytes(1, &emoji), p::bytes(2, b"smile")]).unwrap();
    let resp = p::message(&[
        p::bytes(1, &base_more),
        p::bytes(2, &row),
        p::bytes(3, b"sess1"),
        p::bytes(4, b"next"),
    ])
    .unwrap();
    let decoded = decode_recommend_panel_emoji_response(&resp).unwrap();
    assert!(decoded.has_more);
    assert_eq!(decoded.items.len(), 1);
    assert_eq!(decoded.items[0].md5, "deadbeef");
    assert_eq!(decoded.items[0].meaning, "smile");
}

#[test]
fn keyboard_sug_roundtrip() {
    let req = encode_keyboard_sug_request("cat").unwrap();
    assert!(!req.is_empty());
    let base_ok = p::message(&[p::uint(1, 0), p::bytes(2, b"")]).unwrap();
    let resp = p::message(&[
        p::bytes(1, &base_ok),
        p::bytes(3, b"cat meme"),
        p::bytes(3, b"cute cat"),
    ])
    .unwrap();
    let list = decode_keyboard_sug_response(&resp).unwrap();
    assert_eq!(list, vec!["cat meme", "cute cat"]);
}
