use super::*;

fn first_page() -> TimelineFirstPageInput<'static> {
    TimelineFirstPageInput {
        cached_first_page_md5: "",
        timeline_session_data: &[],
        ad_request_data_json: r#"{"snsAdRequestDataType":1}"#,
        weishang_session_data: &[],
    }
}

#[test]
fn first_page_matches_independent_cold_wire_vector() {
    // Manually written tags, wire types, presence and lengths, not an expected
    // message constructed with the encoder under test. BaseRequest is synthetic.
    let expected = [
        &b"\x0a\x02\x08\x01\x12\x00\x18\x00\x20\x00\x28\x00\x30\x00\x3a\x04\x08\x00\x12\x00\x40\x01\x58\x00\x68\x00\x70\x00\x78\x00\x80\x01\x00\xa2\x01\x1e\x08\x1a\x12\x1a"[..],
        &br#"{"snsAdRequestDataType":1}"#[..],
        &b"\xea\x01\x04\x08\x00\x12\x00"[..],
    ].concat();
    let body = timeline_first_page_request(&[8, 1], &first_page()).unwrap();
    assert_eq!(body, expected);
    let fields = p::decode(&body).unwrap();
    assert_eq!(
        fields.iter().map(|f| f.number).collect::<Vec<_>>(),
        [1, 2, 3, 4, 5, 6, 7, 8, 11, 13, 14, 15, 16, 20, 29]
    );
    for number in [3, 4, 5, 6, 11, 13, 14, 15, 16] {
        assert_eq!(p::scalar(&fields, number).unwrap(), 0);
    }
    assert_eq!(p::scalar(&fields, 8).unwrap(), 1);
}

#[test]
fn first_page_keeps_inner_buffers_utf8_and_source_inputs() {
    let timeline = [0xff, 0, 0x80];
    let secondary = [0x08, 0x01, 0x12, 0x00];
    let json = " {\"snsAdRequestDataType\":1,\"label\":\"中文\"}\n";
    let input = TimelineFirstPageInput {
        cached_first_page_md5: "same-account-cache",
        timeline_session_data: &timeline,
        ad_request_data_json: json,
        weishang_session_data: &secondary,
    };
    let fields = p::decode(&timeline_first_page_request(&[8, 1], &input).unwrap()).unwrap();
    assert_eq!(p::data(&fields, 2).unwrap(), b"same-account-cache");
    for (number, bytes) in [
        (7, timeline.as_slice()),
        (20, json.as_bytes()),
        (29, secondary.as_slice()),
    ] {
        let nested = p::decode(p::data(&fields, number).unwrap()).unwrap();
        assert_eq!(nested.len(), 2);
        assert_eq!(p::scalar(&nested, 1).unwrap(), bytes.len() as u64);
        assert_eq!(p::data(&nested, 2).unwrap(), bytes);
    }
    assert_eq!(input.timeline_session_data, &[0xff, 0, 0x80]);
    assert_eq!(input.weishang_session_data, &[0x08, 0x01, 0x12, 0x00]);
    assert_eq!(input.ad_request_data_json, json);
}

#[test]
fn first_page_refuses_missing_malformed_or_unbounded_inputs() {
    let mut input = first_page();
    for base in [&[][..], &[0][..], &[8, 0x80][..], &[0x0a, 3, 0][..]] {
        assert!(timeline_first_page_request(base, &input).is_err());
    }
    for blank in ["", " \n\t", "\u{3000}"] {
        input.ad_request_data_json = blank;
        assert!(timeline_first_page_request(&[8, 1], &input).is_err());
    }
    let oversized = "x".repeat(64 * 1024 + 1);
    input.ad_request_data_json = &oversized;
    assert!(timeline_first_page_request(&[8, 1], &input).is_err());
    input = first_page();
    let hash = "x".repeat(4097);
    input.cached_first_page_md5 = &hash;
    assert!(timeline_first_page_request(&[8, 1], &input).is_err());
}

#[test]
fn first_page_checks_aggregate_and_encoded_budgets_separately() {
    let bytes = vec![0; MAX_BODY];
    let mut input = first_page();
    input.timeline_session_data = &bytes;
    assert!(timeline_first_page_request(&[8, 1], &input)
        .unwrap_err()
        .to_string()
        .contains("input too large"));
    // Raw inputs exactly fit; the protobuf tags/lengths must still cause refusal.
    input.timeline_session_data = &bytes[..MAX_BODY - 2 - input.ad_request_data_json.len()];
    assert!(timeline_first_page_request(&[8, 1], &input)
        .unwrap_err()
        .to_string()
        .contains("encoded request too large"));
    // Same aggregate guard across the two independent caches.
    input.timeline_session_data = &bytes[..MAX_BODY / 2];
    input.weishang_session_data = &bytes[..MAX_BODY / 2];
    assert!(timeline_first_page_request(&[8, 1], &input).is_err());
}

#[test]
fn first_page_encoder_does_not_invent_or_approve_an_ad_profile() {
    let mut input = first_page();
    input.ad_request_data_json = "caller-must-validate-json";
    let fields = p::decode(&timeline_first_page_request(&[8, 1], &input).unwrap()).unwrap();
    assert_eq!(
        buffer(p::data(&fields, 20).unwrap()).unwrap(),
        input.ad_request_data_json.as_bytes()
    );
}

fn post(id: u64, xml: &str, extra: &[Vec<u8>]) -> Vec<u8> {
    let mut fields = vec![
        p::uint(1, id),
        p::bytes(2, b"fixture_self"),
        p::bytes(3, "测试昵称".as_bytes()),
        p::uint(4, 100),
        p::bytes(5, &p::buffer(xml.as_bytes())),
    ];
    fields.extend_from_slice(extra);
    p::message(&fields).unwrap()
}
fn xml() -> &'static str {
    "<TimeLineObject><username>fixture_self</username><contentDesc>测试 &amp; 文本</contentDesc><ContentObject><mediaList><media/><media/></mediaList></ContentObject></TimeLineObject>"
}
fn success(extra: &[Vec<u8>]) -> Vec<u8> {
    let mut fields = vec![p::bytes(1, &p::uint(1, 0))];
    fields.extend_from_slice(extra);
    p::message(&fields).unwrap()
}

#[test]
fn object_retains_full_ids_and_signed_own_comment_ids_without_raw_ui_data() {
    let comment = p::message(&[
        p::bytes(1, b"fixture_self"),
        p::bytes(2, "本人".as_bytes()),
        p::bytes(5, "普通评论".as_bytes()),
        p::uint(6, 101),
        p::int32(7, -7),
    ])
    .unwrap();
    let reply_comment = p::message(&[
        p::bytes(1, b"fixture_other"),
        p::bytes(2, "对方".as_bytes()),
        p::bytes(5, "回复评论".as_bytes()),
        p::uint(6, 1_700_000_002),
        p::int32(7, 12),
        p::int32(8, -7),
        p::bytes(9, b"fixture_self"),
    ])
    .unwrap();
    let deleted_comment = p::message(&[
        p::bytes(1, b"fixture_other"),
        p::bytes(2, "对方".as_bytes()),
        p::bytes(5, "已删除评论".as_bytes()),
        p::uint(6, 1_700_000_003),
        p::int32(7, 13),
        p::uint(13, 1),
    ])
    .unwrap();
    let raw = post(
        u64::MAX,
        xml(),
        &[
            p::uint(6, 2),
            p::uint(7, 0),
            p::uint(10, 1),
            p::bytes(12, &comment),
            p::bytes(12, &reply_comment),
            p::bytes(12, &deleted_comment),
        ],
    );
    let object = decode_post(&raw, "fixture_self").unwrap();
    assert_eq!(object.id, "18446744073709551615");
    assert_eq!(object.publisher, "fixture_self");
    assert_eq!(object.content, "测试 & 文本");
    assert_eq!(object.media_count, 2);
    assert_eq!(object.liked, Some(true));
    assert_eq!(object.comments.len(), 2);
    assert_eq!(object.comments[0].id, Some(-7));
    assert_eq!(object.comments[0].content, "普通评论");
    assert_eq!(object.comments[0].reply_comment_id, None);
    assert_eq!(object.comments[0].reply_username, None);
    assert_eq!(object.comments[1].id, Some(12));
    assert_eq!(object.comments[1].reply_comment_id, Some(-7));
    assert_eq!(
        object.comments[1].reply_username.as_deref(),
        Some("fixture_self")
    );
    assert_eq!(object.delete_flag, 0);
    // Field 16 is ExtFlag (non-zero on normal posts), not DeleteFlag (field 25).
    let ext_flag_raw = post(u64::MAX, xml(), &[p::uint(16, 3)]);
    assert_eq!(
        decode_post(&ext_flag_raw, "fixture_self")
            .unwrap()
            .delete_flag,
        0
    );
    let deleted_raw = post(u64::MAX, xml(), &[p::uint(25, 1)]);
    assert_eq!(
        decode_post(&deleted_raw, "fixture_self")
            .unwrap()
            .delete_flag,
        1
    );
    let view = serde_json::to_value(object).unwrap();
    assert_eq!(view["id"], "18446744073709551615");
    assert!(view.get("raw").is_none());
}

#[test]
fn object_rejects_publisher_mismatch_dtd_and_truncated_or_ambiguous_id() {
    for xml in [
        "<TimeLineObject><username>other_user</username></TimeLineObject>",
        "<!DOCTYPE x [<!ENTITY a SYSTEM 'file:///fixture'>]><x>&a;</x>",
        "<not-closed>",
    ] {
        assert!(decode_post(&post(1, xml, &[]), "fixture_self").is_err());
    }
    for id in [1u64 << 32, i32::MAX as u64 + 1] {
        let comment = p::message(&[p::bytes(1, b"fixture_self"), p::uint(7, id)]).unwrap();
        assert!(decode_post(&post(1, xml(), &[p::bytes(12, &comment)]), "fixture_self").is_err());
    }
    assert!(decode_post(&post(1, xml(), &[p::uint(1, 2)]), "fixture_self").is_err());
}

#[test]
fn like_state_distinguishes_unknown_false_and_own_list_membership() {
    assert_eq!(
        decode_post(&post(1, xml(), &[]), "fixture_self")
            .unwrap()
            .liked,
        None
    );
    assert_eq!(
        decode_post(&post(1, xml(), &[p::uint(6, 0)]), "fixture_self")
            .unwrap()
            .liked,
        Some(false)
    );
    let own = p::message(&[p::bytes(1, b"fixture_self"), p::bytes(2, b"self")]).unwrap();
    assert_eq!(
        decode_post(
            &post(1, xml(), &[p::bytes(9, &own), p::uint(6, 0)]),
            "fixture_self"
        )
        .unwrap()
        .liked,
        None
    );
    assert_eq!(
        decode_post(&post(1, xml(), &[p::bytes(9, &own)]), "fixture_self")
            .unwrap()
            .liked,
        Some(true)
    );
    assert!(decode_post(
        &post(1, xml(), &[p::bytes(9, &own), p::uint(6, u64::MAX)]),
        "fixture_self"
    )
    .is_err());
}

#[test]
fn timeline_preserves_first_hash_and_distinguishes_missing_and_empty_sessions() {
    let prior = TimelineCursor {
        max_id: 100,
        md5: "first-hash".into(),
        session: vec![1, 0xff],
        secondary_session: vec![2, 0x80],
        ..Default::default()
    };
    let body = success(&[
        p::uint(3, 1),
        p::bytes(4, &post(u64::MAX, xml(), &[])),
        p::bytes(11, &p::buffer(&[])),
    ]);
    let page = decode_timeline(&body, &prior, "fixture_self").unwrap();
    assert_eq!(page.cursor.max_id, u64::MAX);
    assert_eq!(page.cursor.md5, "first-hash");
    assert!(page.cursor.session.is_empty());
    assert_eq!(page.cursor.secondary_session, [2, 0x80]);
    assert!(!page.unchanged);
    let malformed = success(&[p::uint(3, 0), p::bytes(11, &[8, 2, 18, 1, 0xff])]);
    assert!(decode_timeline(&malformed, &prior, "fixture_self").is_err());
}

#[test]
fn detail_requires_explicit_zero_ret_and_exact_target() {
    let raw = post(u64::MAX, xml(), &[]);
    let reply = success(&[p::bytes(2, &raw)]);
    assert!(decode_detail(&reply, u64::MAX, "fixture_self").is_ok());
    assert!(decode_detail(&reply, u64::MAX - 1, "fixture_self").is_err());
    assert!(decode_detail(&p::bytes(2, &raw), u64::MAX, "fixture_self").is_err());
    let rejected = p::message(&[p::bytes(1, &p::int32(1, -9)), p::bytes(2, &raw)]).unwrap();
    let error = decode_detail(&rejected, u64::MAX, "fixture_self")
        .err()
        .unwrap();
    assert_eq!(
        crate::ServiceRejected::find(&error),
        Some(&crate::ServiceRejected::new(crate::Service::Moments, -9))
    );
}

#[test]
fn operation_ack_checks_packed_unpacked_counts_and_signed_errors() {
    for response in [
        success(&[p::uint(2, 0)]),
        success(&[p::uint(2, 1), p::uint(3, 0)]),
        success(&[p::uint(2, 1), p::bytes(3, &[0])]),
    ] {
        decode_operation(&response).unwrap();
    }
    for response in [
        success(&[]),
        success(&[p::uint(2, 1)]),
        success(&[p::uint(2, 0), p::uint(3, 0)]),
        success(&[p::uint(2, 1), p::int32(3, -1)]),
        success(&[p::uint(2, 1), p::bytes(3, &[0x80])]),
        success(&[p::uint(2, 2), p::bytes(3, &[0, 0])]),
    ] {
        assert!(decode_operation(&response).is_err());
    }
}

#[test]
fn media_fingerprint_ignores_reactions_but_changes_with_source_material() {
    let post = |url: &str, count: u64| {
        let xml = format!("<TimeLineObject><ContentObject><mediaList><media><type>2</type><url>{url}</url></media></mediaList></ContentObject></TimeLineObject>");
        decode_post(
            &p::message(&[
                p::uint(1, 100),
                p::bytes(2, b"fixture_publisher"),
                p::bytes(5, &p::buffer(xml.as_bytes())),
                p::uint(7, count),
            ])
            .unwrap(),
            "fixture_self",
        )
        .unwrap()
    };
    let first = post("https://mmsns.qpic.cn/fixture-one", 0);
    let reacted = post("https://mmsns.qpic.cn/fixture-one", 2);
    let changed = post("https://mmsns.qpic.cn/fixture-two", 2);
    assert_eq!(first.media[0].cache_key, reacted.media[0].cache_key);
    assert_ne!(first.media[0].cache_key, changed.media[0].cache_key);
    assert_eq!(
        first.media[0].cache_key,
        "a26d3a39d10daf10952c04183d763f1e9577c64241d62563b27650ffa544e997"
    );
    assert_ne!(first.raw, reacted.raw);
}

#[test]
fn object_decodes_location_element_when_city_or_poi_present() {
    let xml_with_loc = r#"<TimelineObject><username>fixture_self</username><contentDesc>打卡</contentDesc><location city="上海市" latitude="31.230400" longitude="121.473700" poiName="外滩" poiAddress="中山东一路" poiScale="0"/><ContentObject><mediaList/></ContentObject></TimelineObject>"#;
    let decoded = decode_post(&post(888, xml_with_loc, &[]), "fixture_self").unwrap();
    let loc = decoded.location.as_ref().expect("location parsed");
    assert_eq!(loc.city, "上海市");
    assert_eq!(loc.poi_name, "外滩");
    assert_eq!(loc.poi_address, "中山东一路");
    assert_eq!(loc.latitude, Some(31.2304));
    assert_eq!(loc.longitude, Some(121.4737));

    let empty_loc = r#"<TimelineObject><username>fixture_self</username><location latitude="0" longitude="0"/><ContentObject><mediaList/></ContentObject></TimelineObject>"#;
    assert!(decode_post(&post(889, empty_loc, &[]), "fixture_self")
        .unwrap()
        .location
        .is_none());
}

#[test]
fn user_page_response_decodes_ret_tips_and_cursor() {
    let obj = post(555, xml(), &[]);
    let reply = p::message(&[
        p::bytes(1, &p::message(&[p::uint(1, 0)]).unwrap()),
        p::bytes(2, b"md5_first"),
        p::uint(3, 1),
        p::bytes(4, &obj),
        p::uint(5, 12),
        p::bytes(12, "朋友仅展示最近三天的朋友圈".as_bytes()),
    ])
    .unwrap();
    let page = decode_user_page(&reply, &UserPageCursor::default(), "fixture_self").unwrap();
    assert_eq!(page.posts.len(), 1);
    assert_eq!(page.posts[0].id, "555");
    assert_eq!(page.cursor.md5, "md5_first");
    assert_eq!(page.cursor.max_id, 555);
    assert_eq!(page.total_count, Some(12));
    assert_eq!(page.ret_tips.as_deref(), Some("朋友仅展示最近三天的朋友圈"));
    assert!(!page.unchanged);
    assert!(!page.reached_end);

    for code in [202u64, 207u64, 203u64] {
        let terminal = p::message(&[
            p::bytes(1, &p::message(&[p::uint(1, code)]).unwrap()),
            p::bytes(2, b"md5_end"),
            p::uint(3, 0),
        ])
        .unwrap();
        let page = decode_user_page(&terminal, &UserPageCursor::default(), "fixture_self").unwrap();
        assert!(page.posts.is_empty());
        assert!(page.reached_end);
    }

    let top_obj = post(100, xml(), &[]);
    let regular_obj = post(555, xml(), &[]);
    let with_top = p::message(&[
        p::bytes(1, &p::message(&[p::uint(1, 0)]).unwrap()),
        p::bytes(2, b"md5_top"),
        p::uint(3, 1),
        p::bytes(4, &regular_obj),
        p::bytes(19, &top_obj),
        p::uint(20, 444),
    ])
    .unwrap();
    let page = decode_user_page(&with_top, &UserPageCursor::default(), "fixture_self").unwrap();
    assert_eq!(page.posts.len(), 2);
    assert_eq!(page.posts[0].id, "100");
    assert_eq!(page.posts[1].id, "555");
    assert_eq!(page.cursor.max_id, 555);
    assert_eq!(page.continue_id, Some(444));

    let gap_page = p::message(&[
        p::bytes(1, &p::message(&[p::uint(1, 0)]).unwrap()),
        p::bytes(2, b""),
        p::uint(3, 0),
        p::uint(20, 321),
    ])
    .unwrap();
    let page = decode_user_page(
        &gap_page,
        &UserPageCursor {
            md5: String::new(),
            max_id: 555,
        },
        "fixture_self",
    )
    .unwrap();
    assert!(page.posts.is_empty());
    assert!(!page.reached_end);
    assert_eq!(page.cursor.max_id, 321);

    let rejected = p::message(&[
        p::bytes(1, &p::message(&[p::uint(1, (-1i64) as u64)]).unwrap()),
        p::bytes(2, b"md5_err"),
        p::uint(3, 0),
    ])
    .unwrap();
    assert!(decode_user_page(&rejected, &UserPageCursor::default(), "fixture_self").is_err());

    for code in [2001u64, 2003u64, 2004u64, 2005u64] {
        let restricted = p::message(&[
            p::bytes(1, &p::message(&[p::uint(1, code)]).unwrap()),
            p::bytes(2, b"md5_priv"),
            p::uint(3, 0),
        ])
        .unwrap();
        let page =
            decode_user_page(&restricted, &UserPageCursor::default(), "fixture_self").unwrap();
        assert!(page.reached_end);
        assert!(page.visibility_restricted);
    }
}

#[test]
fn decode_detail_or_deleted_treats_absent_empty_or_zero_id_object_as_none() {
    let base_ok = p::bytes(1, &p::message(&[p::uint(1, 0)]).unwrap());
    let absent = p::message(std::slice::from_ref(&base_ok)).unwrap();
    assert!(decode_detail_or_deleted(&absent, 100, "fixture_self")
        .unwrap()
        .is_none());

    let empty_obj = p::message(&[base_ok.clone(), p::bytes(2, &[])]).unwrap();
    assert!(decode_detail_or_deleted(&empty_obj, 100, "fixture_self")
        .unwrap()
        .is_none());

    let zero_id_obj = p::message(&[
        base_ok.clone(),
        p::bytes(2, &p::message(&[p::uint(1, 0)]).unwrap()),
    ])
    .unwrap();
    assert!(decode_detail_or_deleted(&zero_id_obj, 100, "fixture_self")
        .unwrap()
        .is_none());

    let valid_obj = post(100, xml(), &[]);
    let present = p::message(&[base_ok, p::bytes(2, &valid_obj)]).unwrap();
    assert_eq!(
        decode_detail_or_deleted(&present, 100, "fixture_self")
            .unwrap()
            .unwrap()
            .id,
        "100"
    );

    let rejected = p::message(&[p::bytes(
        1,
        &p::message(&[p::uint(1, (-200i64) as u64)]).unwrap(),
    )])
    .unwrap();
    assert!(decode_detail_or_deleted(&rejected, 100, "fixture_self").is_err());
}

#[test]
fn comment_decodes_images_and_emojis_without_exposing_secrets() {
    let inner_emoji = p::message(&[
        p::bytes(1, b"0123456789abcdef0123456789abcdef"),
        p::bytes(2, b"https://wxapp.tc.qq.com/emoji.gif"),
        p::bytes(5, b"https://wxapp.tc.qq.com/emoji.enc"),
        p::bytes(6, b"00112233445566778899aabbccddeeff"),
    ])
    .unwrap();
    let sns_emoji = p::message(&[
        p::bytes(1, b"0123456789abcdef0123456789abcdef"),
        p::bytes(2, &p::buffer(&inner_emoji)),
        p::uint(3, 120),
        p::uint(4, 120),
        p::uint(5, 4096),
        p::bytes(6, "哈哈".as_bytes()),
    ])
    .unwrap();
    let sns_image = p::message(&[
        p::bytes(1, b"https://mmsns.qpic.cn/comment/orig.jpg"),
        p::bytes(2, b"orig_tok"),
        p::uint(3, 800),
        p::uint(4, 600),
        p::bytes(8, b"https://mmsns.qpic.cn/comment/thumb.jpg"),
        p::bytes(9, b"thumb_tok"),
        p::bytes(10, b"12345"),
        p::bytes(11, b"1"),
        p::bytes(12, b"67890"),
        p::bytes(13, b"1"),
    ])
    .unwrap();
    let comment_item = p::message(&[
        p::bytes(1, b"friend_a"),
        p::bytes(2, b"Friend A"),
        p::bytes(5, b"nice"),
        p::uint(6, 1700000000),
        p::uint(7, 42),
        p::bytes(15, &sns_emoji),
        p::bytes(21, &sns_image),
    ])
    .unwrap();
    let obj = post(777, xml(), &[p::bytes(12, &comment_item)]);
    let decoded = decode_post(&obj, "fixture_self").unwrap();
    assert_eq!(decoded.comments.len(), 1);
    let comment = &decoded.comments[0];
    assert_eq!(comment.emojis.len(), 1);
    assert_eq!(comment.emojis[0].desc, "哈哈");
    assert!(comment.emojis[0].available);
    assert_eq!(
        comment.emojis[0].url(),
        Some("https://wxapp.tc.qq.com/emoji.gif")
    );
    assert_eq!(comment.images.len(), 1);
    assert!(comment.images[0].preview_available);
    assert!(comment.images[0].original_available);
    assert!(comment.images[0]
        .material(true)
        .unwrap()
        .url()
        .contains("token=thumb_tok"));

    let serialized = serde_json::to_string(comment).unwrap();
    assert!(!serialized.contains("orig_tok"));
    assert!(!serialized.contains("thumb_tok"));
    assert!(!serialized.contains("00112233445566778899aabbccddeeff"));
}
