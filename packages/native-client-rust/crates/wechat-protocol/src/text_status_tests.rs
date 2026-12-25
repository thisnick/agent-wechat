use super::*;
use crate::DeviceProfile;

fn test_account() -> AccountState {
    AccountState {
        schema: 1,
        device: DeviceProfile {
            device_id: b"l0123456789abcde".to_vec(),
            device_type: "Linux".into(),
            client_version: -227_271_398,
        },
        uin: 123_456,
        own_username: "wxid_test".into(),
        cookie: vec![1, 2, 3],
        session_key: vec![0xaa; 16],
        request_key: vec![0xbb; 24],
        response_key: vec![0xcc; 24],
        auto_auth_key: vec![],
        key_info: vec![],
        database_password: vec![],
        auth_snapshot: crate::AuthSnapshot::default(),
        short_host: "szshort.weixin.qq.com".into(),
        long_host: "szlong.weixin.qq.com".into(),
    }
}

/// Sanitized server reply to CGI 5967 (`textstatusdeleteselfhistory`, `scene = 1`),
/// captured from a live service response rather than produced by our encoder.
const LIVE_CLEAR_REPLY_HEX: &str = "0a06080012020a00";

/// Sanitized server reply to CGI 5293 (`modtextstatus`, `visibility = 1`),
/// captured from a live service response with CDN icon URLs stripped and a
/// synthetic status ID substituted; retains server-generated fields (`f23`
/// `serverCreateTime`, `f30` `profileSeq`, server-synthesized `f10` fallback
/// description alongside `f31` `text`, and `topicInfo.f1` base64 topic ID).
const LIVE_MOD_REPLY_HEX: &str = concat!(
    "0a06080012020a00121776325f666978747572655f7374617475735f69645f3031",
    "2adc02714149414351414141414141414141414551414141414141414141414741",
    "416958516f4954565242654531525054305341426f4149674171414649454d5441",
    "784d576f454d5441784d596f42426b4e765a6d5a6c5a6249424342494147674169",
    "41436f417567456a646a46664e5467354e6d457a4f5455784d54426c4d325a6c4d",
    "3245354d574d35596d4a6c4f57526b4f474a6a4d57626941514a6c626b6742556a",
    "52305a584e30436c766c686f586c72726e6d6e4b726c726f7a6d6c62546d6d4c37",
    "6e704c727676497a6f7237666e72596e6c766f586e69596a6d6e4b7a6d6d37546d",
    "6c724264574f376374396b475950442f764e6b4765414353415270305a58683058",
    "334e305958526c5832526c5a6d463162485266615731685a3256664d726742384e",
    "7933325162514151447741632b7244506f424248526c6333534b41684e68643139",
    "77636d39695a5638784e7a6b344d5463794d6a637732044341553d"
);

/// Sanitized server reply to CGI 4245 (`textstatusgetselfhistories`),
/// captured from a live service response with CDN icon URLs stripped and
/// synthetic status/peer IDs substituted: item 1 is an active allow-list
/// status (`visibility = 3`, `whitelist = ["fixture_peer_1"]`), item 2 is a
/// cleared Only-Me status (`visibility = 1`, shortened `expireTime`).
const LIVE_HISTORIES_REPLY_HEX: &str = concat!(
    "0a06080012020a0012a4030a1176325f666978747572655f686973745f3112084d",
    "5441784d513d3d1ae0027141494143514141414141414141414145514141414141",
    "41414141414741416958516f4954565242654531525054305341426f4149674171",
    "414649454d5441784d576f454d5441784d596f42426b4e765a6d5a6c5a62494243",
    "4249414767416941436f417567456a646a46664e5467354e6d457a4f5455784d54",
    "426c4d325a6c4d3245354d574d35596d4a6c4f57526b4f474a6a4d57626941514a",
    "6c626b6744556a52305a584e30436c766c686f586c72726e6d6e4b726c726f7a6d",
    "6c62546d6d4c376e704c727676497a6f7237666e72596e6c766f586e69596a6d6e",
    "4b7a6d6d37546d6c7242645749626474396b475949694176646b47654941436b67",
    "4561644756346446397a644746305a56396b5a575a686457783058326c74595764",
    "6c587a4b3441596a6474396b47304145413841485371777a36415152305a584e30",
    "696749545958646663484a76596d56664d5463354f4445334d6a49354e413d3d20",
    "003000380440004a1843416761446d5a7065485231636d56666347566c636c3878",
    "5800128c030a1176325f666978747572655f686973745f3212084d5441784d513d",
    "3d1adc027141494143514141414141414141414145514141414141414141414147",
    "41416958516f4954565242654531525054305341426f4149674171414649454d54",
    "41784d576f454d5441784d596f42426b4e765a6d5a6c5a62494243424941476741",
    "6941436f417567456a646a46664e5467354e6d457a4f5455784d54426c4d325a6c",
    "4d3245354d574d35596d4a6c4f57526b4f474a6a4d57626941514a6c626b674255",
    "6a52305a584e30436c766c686f586c72726e6d6e4b726c726f7a6d6c62546d6d4c",
    "376e704c727676497a6f7237666e72596e6c766f586e69596a6d6e4b7a6d6d3754",
    "6d6c724264574f376374396b4759496a6474396b4765414353415270305a586830",
    "58334e305958526c5832526c5a6d463162485266615731685a3256664d72674238",
    "4e7933325162514151447741632b7244506f424248526c6333534b41684e686431",
    "3977636d39695a5638784e7a6b344d5463794d6a637720003000380340004a0443",
    "41553d58001a0208012000"
);

/// Sanitized slice of a live server reply to CGI 4255 (`textstatusgeticonconfig`)
/// containing two groups (`1` Feelings, `3` Activities), two active icons (`1000`
/// Happy, `1011` Coffee), and one expired icon (`1003` Insomnia, `end_time =
/// 1638316800`) with CDN icon URLs removed.
const LIVE_ICONS_REPLY_HEX: &str = concat!(
    "0a06080012020a0012931008a706120a6d61696e5f70616e656c1a5c0a0131120e",
    "0a02656e12084665656c696e677312150a057a685f434e120ce5bf83e68385e683",
    "b3e6b39512150a057a685f484b120ce5bf83e68385e683b3e6b39512150a057a68",
    "5f5457120ce5bf83e68385e683b3e6b3951a0020001a4c0a013312100a02656e12",
    "0a41637469766974696573120f0a057a685f434e1206e6b4bbe58aa8120f0a057a",
    "685f484b1206e6b4bbe58b95120f0a057a685f54571206e6b4bbe58b951a002000",
    "22df040a043130303010001ad00410001a0b0a02656e120548617070791a120a05",
    "7a685f434e1209e7be8ee6bb8be6bb8b1a0f0a057a685f484b1206e9968be5bf83",
    "1a0f0a057a685f54571206e9968be5bf8322240a02656e121e2248617070792220",
    "73686172656420627920256420667269656e6428732922230a057a685f434e121a",
    "2564e4b8aae69c8be58f8be4b99fe59ca8e7be8ee6bb8be6bb8b22200a057a685f",
    "484b12172564e5808be69c8be58f8be4baa6e983bde9968be5bf8322200a057a68",
    "5f545712172564e5808be69c8be58f8be4b99fe59ca8e9968be5bf83280030003a",
    "013140004a220a02656e121c224861707079222075736564206279202564206672",
    "69656e642873294a200a057a685f434e12172564e4b8aae69c8be58f8be59ca8e7",
    "be8ee6bb8be6bb8b4a1d0a057a685f484b12142564e5808be69c8be58f8be5a5bd",
    "e9968be5bf834a1d0a057a685f545712142564e5808be69c8be58f8be59ca8e996",
    "8be5bf835a006201316a1f0a02656e121922486170707922207769746820256420",
    "667269656e642873296a260a057a685f434e121de68891e5928c2564e4b8aae69c",
    "8be58f8be59ca8e7be8ee6bb8be6bb8b6a230a057a685f484b121ae68891e5928c",
    "2564e5808be69c8be58f8be5a5bde9968be5bf836a230a057a685f5457121ae688",
    "91e5928c2564e5808be69c8be58f8be59ca8e9968be5bf83720d0a02656e120722",
    "48617070792272180a057a685f434e120fe68891e59ca8e7be8ee6bb8be6bb8b72",
    "150a057a685f484b120ce68891e59ca8e9968be5bf8372150a057a685f5457120c",
    "e68891e59ca8e9968be5bf832000280022e8040a043130303310001ad90410001a",
    "0e0a02656e1208496e736f6d6e69611a0f0a057a685f434e1206e695b0e7be8a1a",
    "120a057a685f484b1209e79e93e59494e891971a0f0a057a685f54571206e5a4b1",
    "e79ca022270a02656e122122496e736f6d6e696122207368617265642062792025",
    "6420667269656e6428732922200a057a685f434e12172564e4b8aae69c8be58f8b",
    "e4b99fe59ca8e695b0e7be8a22230a057a685f484b121a2564e5808be69c8be58f",
    "8be4baa6e983bde79e93e59494e8919722200a057a685f545712172564e5808be6",
    "9c8be58f8be4b99fe59ca8e5a4b1e79ca028003080f69a8d063a0040014a250a02",
    "656e121f22496e736f6d6e696122207573656420627920256420667269656e6428",
    "73294a1d0a057a685f434e12142564e4b8aae69c8be58f8be59ca8e695b0e7be8a",
    "4a1d0a057a685f484b12142564e5808be69c8be58f8be79e93e59494e891974a1d",
    "0a057a685f545712142564e5808be69c8be58f8be59ca8e5a4b1e79ca05a006a22",
    "0a02656e121c22496e736f6d6e696122207769746820256420667269656e642873",
    "296a230a057a685f434e121ae68891e5928c2564e4b8aae69c8be58f8be59ca8e6",
    "95b0e7be8a6a230a057a685f484b121ae68891e5928c2564e5808be69c8be58f8b",
    "e79e93e59494e891976a230a057a685f5457121ae68891e5928c2564e5808be69c",
    "8be58f8be59ca8e5a4b1e79ca072100a02656e120a22496e736f6d6e6961227215",
    "0a057a685f434e120ce68891e59ca8e695b0e7be8a72180a057a685f484b120fe6",
    "8891e59ca8e79e93e59494e8919772150a057a685f5457120ce68891e59ca8e5a4",
    "b1e79ca0200028002288050a043130313110001af90410001a0c0a02656e120643",
    "6f666665651a120a057a685f434e1209e5969de59296e595a11a120a057a685f48",
    "4b1209e9a3b2e59296e595a11a120a057a685f54571209e5969de59296e595a122",
    "250a02656e121f22436f6666656522207368617265642062792025642066726965",
    "6e6428732922230a057a685f434e121a2564e4b8aae69c8be58f8be4b99fe59ca8",
    "e5969de59296e595a122290a057a685f484b12202564e5808be69c8be58f8be4ba",
    "a6e983bde596bae5baa6e9a3b2e59296e595a122230a057a685f5457121a2564e5",
    "808be69c8be58f8be4b99fe59ca8e5969de59296e595a1280030003a013340034a",
    "230a02656e121d22436f6666656522207573656420627920256420667269656e64",
    "2873294a200a057a685f434e12172564e4b8aae69c8be58f8be59ca8e5969de592",
    "96e595a14a200a057a685f484b12172564e5808be69c8be58f8be9a3b2e7b78ae5",
    "9296e595a14a200a057a685f545712172564e5808be69c8be58f8be59ca8e5969d",
    "e59296e595a15a006201336a200a02656e121a22436f6666656522207769746820",
    "256420667269656e642873296a260a057a685f434e121de68891e5928c2564e4b8",
    "aae69c8be58f8be59ca8e5969de59296e595a16a260a057a685f484b121de68891",
    "e5928c2564e5808be69c8be58f8be9a3b2e7b78ae59296e595a16a260a057a685f",
    "5457121de68891e5928c2564e5808be69c8be58f8be59ca8e5969de59296e595a1",
    "720e0a02656e120822436f666665652272180a057a685f434e120fe68891e59ca8",
    "e5969de59296e595a172180a057a685f484b120fe68891e59ca8e9a3b2e59296e5",
    "95a172180a057a685f5457120fe68891e59ca8e5969de59296e595a120002800"
);

#[test]
fn decodes_live_clear_mod_histories_and_icons_fixtures() {
    let clear_bytes = hex::decode(LIVE_CLEAR_REPLY_HEX).unwrap();
    decode_clear_text_status_response(&clear_bytes).unwrap();

    let mod_bytes = hex::decode(LIVE_MOD_REPLY_HEX).unwrap();
    let published = decode_mod_text_status_response(&mod_bytes).unwrap();
    assert_eq!(published.status_id, "v2_fixture_status_id_01");
    assert_eq!(published.icon_id, "1011");
    assert_eq!(published.icon_label, "Coffee");
    // Must prefer f31 `text` over the server-synthesized f10 fallback suffix.
    assert_eq!(published.text, "test");
    assert_eq!(published.visibility, TextStatusVisibility::OnlyMe);
    assert_eq!(published.create_time, 1_798_172_272);
    assert_eq!(published.expire_time, 1_798_258_672);

    let hist_bytes = hex::decode(LIVE_HISTORIES_REPLY_HEX).unwrap();
    let histories = decode_text_status_histories_response(&hist_bytes).unwrap();
    assert_eq!(histories.len(), 2);
    assert_eq!(histories[0].status_id, "v2_fixture_hist_1");
    assert_eq!(histories[0].text, "test");
    assert_eq!(
        histories[0].visibility,
        TextStatusVisibility::VisibleTo {
            users: vec!["fixture_peer_1".into()],
            label_ids: vec![],
        }
    );
    assert!(histories[0].expire_time > histories[0].create_time + 80_000);
    assert_eq!(histories[1].status_id, "v2_fixture_hist_2");
    assert_eq!(histories[1].visibility, TextStatusVisibility::OnlyMe);
    assert_eq!(histories[1].expire_time - histories[1].create_time, 24);

    let icons_bytes = hex::decode(LIVE_ICONS_REPLY_HEX).unwrap();
    let catalog =
        decode_text_status_icon_config_response(&icons_bytes, Some(1_798_172_272)).unwrap();
    assert_eq!(catalog.groups.len(), 2);
    assert_eq!(catalog.groups[0].id, "1");
    assert_eq!(catalog.groups[0].name, "Feelings");
    assert_eq!(catalog.groups[0].icons.len(), 1);
    assert_eq!(catalog.groups[0].icons[0].id, "1000");
    assert_eq!(catalog.groups[0].icons[0].label, "Happy");
    assert_eq!(catalog.groups[1].id, "3");
    assert_eq!(catalog.groups[1].name, "Activities");
    assert_eq!(catalog.groups[1].icons[0].id, "1011");
    assert_eq!(catalog.groups[1].icons[0].label, "Coffee");
}

#[test]
fn publish_encoder_uses_f31_text_only_and_all_four_visibility_modes() {
    let acct = test_account();
    let cases = [
        (TextStatusVisibility::Everyone, 2u64, false, false),
        (TextStatusVisibility::OnlyMe, 1u64, false, false),
        (
            TextStatusVisibility::VisibleTo {
                users: vec!["wxid_peer1".into()],
                label_ids: vec![7],
            },
            3u64,
            true,
            false,
        ),
        (
            TextStatusVisibility::HiddenFrom {
                users: vec!["wxid_peer2".into()],
                label_ids: vec![9],
            },
            4u64,
            false,
            true,
        ),
    ];
    for (vis, expected_code, has_private_info, has_blacklist) in cases {
        let req = encode_mod_text_status_request(
            &acct,
            &PublishTextStatusInput {
                icon_id: "1011".into(),
                icon_label: "Coffee".into(),
                text: "hello\n\n\nworld\n".into(),
                visibility: vis,
                existing_id: None,
                background_id: None,
                now_unix: 1_700_000_000,
                client_msg_id: Some("aw_test_1".into()),
            },
        )
        .unwrap();
        let top = p::decode(&req).unwrap();
        let ext_b64 = opt_str(&top, 2).unwrap().unwrap();
        let ext = p::decode(&STANDARD.decode(ext_b64).unwrap()).unwrap();
        // Android 8.0.80 writes f31 text only and omits legacy f10 description.
        assert_eq!(opt_str(&ext, 10).unwrap(), None);
        assert_eq!(
            opt_str(&ext, 31).unwrap().as_deref(),
            Some("hello\n\nworld")
        );
        assert_eq!(opt_u32(&ext, 9).unwrap(), Some(expected_code as u32));
        assert_eq!(opt_u32(&ext, 11).unwrap(), Some(1_700_000_000));
        assert_eq!(
            opt_u32(&ext, 12).unwrap(),
            Some(1_700_000_000 + TEXT_STATUS_DURATION_SECS)
        );
        assert_eq!(opt_str(&top, 6).unwrap().is_some(), has_private_info);
        assert_eq!(!repeated_str(&top, 3).is_empty(), has_blacklist);
        if has_private_info {
            let (users, labels) = decode_private_info(opt_str(&top, 6).unwrap().as_deref());
            assert_eq!(users, vec!["wxid_peer1"]);
            assert_eq!(labels, vec![7]);
        }
        if has_blacklist {
            assert_eq!(repeated_str(&top, 3), vec!["wxid_peer2"]);
            assert_eq!(repeated_str(&ext, 35), vec!["wxid_peer2"]);
            assert_eq!(repeated_u32(&ext, 34), vec![9]);
        }
    }
}

#[test]
fn text_normalization_and_unit_limits_match_android() {
    assert_eq!(normalize_text_status_text("   \n\t  ").unwrap(), "");
    assert_eq!(
        normalize_text_status_text("\n\nhello\r\n\r\n\r\nworld\n\n").unwrap(),
        "hello\n\nworld"
    );
    assert!(normalize_text_status_text("bad\x07bell").is_err());

    let ascii_max = "a".repeat(MAX_TEXT_STATUS_UNITS);
    assert_eq!(text_status_units(&ascii_max), 2000);
    assert!(normalize_text_status_text(&ascii_max).is_ok());
    assert!(normalize_text_status_text(&"a".repeat(MAX_TEXT_STATUS_UNITS + 1)).is_err());

    let cjk_max = "中".repeat(MAX_TEXT_STATUS_UNITS / 2);
    assert_eq!(text_status_units(&cjk_max), 2000);
    assert!(normalize_text_status_text(&cjk_max).is_ok());
    assert!(normalize_text_status_text(&"中".repeat(MAX_TEXT_STATUS_UNITS / 2 + 1)).is_err());
}

#[test]
fn validates_audience_and_rejects_non_zero_service_code() {
    let acct = test_account();
    let empty_allow = TextStatusVisibility::VisibleTo {
        users: vec![],
        label_ids: vec![],
    };
    assert!(encode_mod_text_status_request(
        &acct,
        &PublishTextStatusInput {
            icon_id: "1011".into(),
            icon_label: "Coffee".into(),
            text: "hi".into(),
            visibility: empty_allow,
            existing_id: None,
            background_id: None,
            now_unix: 1_700_000_000,
            client_msg_id: None,
        },
    )
    .is_err());

    let clear_req = encode_clear_text_status_request(&acct, "v2_abc").unwrap();
    let cf = p::decode(&clear_req).unwrap();
    assert_eq!(opt_str(&cf, 2).unwrap().as_deref(), Some("v2_abc"));
    assert_eq!(opt_u32(&cf, 3).unwrap(), Some(DELETE_SCENE_END_ACTIVE));

    let rejected = p::message(&[p::bytes(
        1,
        &p::message(&[p::uint(1, (-13i32) as u64)]).unwrap(),
    )])
    .unwrap();
    let err = decode_clear_text_status_response(&rejected).unwrap_err();
    assert!(crate::is_session_rejected(&err));
}

#[test]
fn decodes_empty_f31_without_f10_fallback_packed_labels_and_multi_config_icons() {
    let str_field = |n: u32, s: &str| p::bytes(n, s.as_bytes());
    let base_ok = p::bytes(1, &p::message(&[p::uint(1, 0)]).unwrap());

    // Icon-only status with explicit empty f31 alongside server-synthesized f10 notice
    // must decode text as "" rather than leaking the f10 boilerplate.
    let topic = p::message(&[str_field(10, "1011"), str_field(17, "Coffee")]).unwrap();
    let ext_icon_only = p::message(&[
        p::bytes(4, &topic),
        p::uint(9, VISIBILITY_HIDDEN_FROM),
        str_field(10, "[fallback notice]"),
        p::uint(11, 1_700_000_000),
        p::uint(12, 1_700_086_400),
        str_field(31, ""),
        // Packed repeated uint32 label_ids [7, 150] in f34.
        p::bytes(34, &[p::varint(7), p::varint(150)].concat()),
        str_field(35, "wxid_hidden"),
    ])
    .unwrap();
    let mod_hidden = p::message(&[
        base_ok.clone(),
        str_field(2, "v2_icon_only"),
        str_field(5, &STANDARD.encode(&ext_icon_only)),
    ])
    .unwrap();
    let decoded = decode_mod_text_status_response(&mod_hidden).unwrap();
    assert_eq!(decoded.text, "");
    assert_eq!(
        decoded.visibility,
        TextStatusVisibility::HiddenFrom {
            users: vec!["wxid_hidden".into()],
            label_ids: vec![7, 150],
        }
    );

    // Packed repeated uint32 label_ids in PrivateInfo.f4 for VisibleTo.
    let ext_allow = p::message(&[
        p::bytes(4, &topic),
        p::uint(9, VISIBILITY_VISIBLE_TO),
        p::uint(11, 1_700_000_000),
        p::uint(12, 1_700_086_400),
        str_field(31, "hi"),
    ])
    .unwrap();
    let priv_info = p::message(&[
        p::uint(1, 2),
        str_field(3, "wxid_peer"),
        p::bytes(4, &[p::varint(12), p::varint(300)].concat()),
    ])
    .unwrap();
    let mod_allow = p::message(&[
        base_ok.clone(),
        str_field(2, "v2_allow_packed"),
        str_field(5, &STANDARD.encode(&ext_allow)),
        str_field(6, &STANDARD.encode(&priv_info)),
    ])
    .unwrap();
    let decoded_allow = decode_mod_text_status_response(&mod_allow).unwrap();
    assert_eq!(
        decoded_allow.visibility,
        TextStatusVisibility::VisibleTo {
            users: vec!["wxid_peer".into()],
            label_ids: vec![12, 300],
        }
    );

    // Multi-config GetIconConfig: f5 carries an expired icon (1011) and an active icon
    // (1000) referencing group "3" whose display name is only defined in f2, while f2
    // also carries the active action for icon 1011.
    let i18n = |label: &str| p::message(&[str_field(1, "en"), str_field(2, label)]).unwrap();
    let icon_msg = |id: &str, gid: &str, label: &str, end: u32| {
        let act = p::message(&[
            p::bytes(3, &i18n(label)),
            p::uint(5, 0),
            p::uint(6, u64::from(end)),
            str_field(7, gid),
            p::uint(8, 1),
        ])
        .unwrap();
        p::message(&[str_field(1, id), p::bytes(3, &act)]).unwrap()
    };
    let group_3 = p::message(&[str_field(1, "3"), p::bytes(2, &i18n("Activities"))]).unwrap();
    let cfg_f5 = p::message(&[
        p::bytes(4, &icon_msg("1011", "3", "Old Coffee", 100)),
        p::bytes(4, &icon_msg("1000", "3", "Happy", 0)),
    ])
    .unwrap();
    let cfg_f2 = p::message(&[
        p::bytes(3, &group_3),
        p::bytes(4, &icon_msg("1011", "3", "Coffee", 0)),
    ])
    .unwrap();
    let icons_resp = p::message(&[base_ok, p::bytes(2, &cfg_f2), p::bytes(5, &cfg_f5)]).unwrap();
    let catalog = decode_text_status_icon_config_response(&icons_resp, Some(500)).unwrap();
    assert_eq!(catalog.groups.len(), 1);
    assert_eq!(catalog.groups[0].name, "Activities");
    assert_eq!(catalog.groups[0].icons.len(), 2);
    assert_eq!(catalog.groups[0].icons[0].id, "1000");
    assert_eq!(catalog.groups[0].icons[0].group_name, "Activities");
    assert_eq!(catalog.groups[0].icons[1].id, "1011");
    assert_eq!(catalog.groups[0].icons[1].label, "Coffee");
    assert_eq!(catalog.groups[0].icons[1].group_name, "Activities");
}
