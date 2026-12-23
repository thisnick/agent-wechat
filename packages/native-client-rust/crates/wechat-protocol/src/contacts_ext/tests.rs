use super::*;
use crate::errors::{Service, ServiceRejected};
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
fn card_img_general_set_and_oplogs_roundtrip() {
    let acc = state();
    let up_req = encode_upload_card_img_request(&acc, "wxid_bob", "cid_1", 4, 0, b"data").unwrap();
    assert_eq!(
        p::optional_data(&p::decode(&up_req).unwrap(), 2).unwrap(),
        Some(b"cid_1".as_slice())
    );
    let up_reply = p::message(&[
        p::bytes(1, &base_ok()),
        p::bytes(5, b"https://img.example.test/card.jpg"),
    ])
    .unwrap();
    assert_eq!(
        decode_upload_card_img_response(&up_reply)
            .unwrap()
            .as_deref(),
        Some("https://img.example.test/card.jpg")
    );

    let _ = encode_delete_card_img_request(&acc, "wxid_bob").unwrap();
    decode_delete_card_img_response(&p::message(&[p::bytes(1, &base_ok())]).unwrap()).unwrap();

    let gs_req = encode_general_set_request(&acc, 1, "1").unwrap();
    assert_eq!(opt_u64(&p::decode(&gs_req).unwrap(), 2).unwrap(), Some(1));
    decode_general_set_response(&p::message(&[p::bytes(1, &base_ok())]).unwrap()).unwrap();

    let payloads = [
        (
            MOD_FUNCTION_SWITCH_CMD_ID,
            encode_oplog_function_switch(25, 2).unwrap(),
        ),
        (
            MOD_DISTURB_SETTING_CMD_ID,
            encode_oplog_disturb_setting(true, 1320, 480).unwrap(),
        ),
        (
            MOD_PLUGIN_INSTALL_CMD_ID,
            encode_oplog_plugin_install(0x8000, false).unwrap(),
        ),
        (
            MOD_SNS_USER_INFO_CMD_ID,
            encode_oplog_sns_user_info(1, "bg", 99, 0, 720).unwrap(),
        ),
        (
            MOD_SNS_BLACKLIST_CMD_ID,
            encode_oplog_sns_blacklist("wxid_bob", true).unwrap(),
        ),
        (
            MOD_DESCRIPTION_CMD_ID,
            encode_oplog_description("wxid_bob", "Teammate").unwrap(),
        ),
        (
            MOD_PHONE_NUM_LIST_CMD_ID,
            encode_oplog_phone_num_list("wxid_bob", &["13800138000".into()]).unwrap(),
        ),
        (
            MOD_SNS_NOT_INTEREST_CMD_ID,
            encode_oplog_sns_not_interest("wxid_bob", false).unwrap(),
        ),
        (
            MOD_SOCIAL_BLACKLIST_CMD_ID,
            encode_oplog_social_blacklist("wxid_bob", true).unwrap(),
        ),
        (
            MOD_DISCOVERY_CTRL_CMD_ID,
            encode_oplog_discovery_ctrl(0x8000, 0x8000).unwrap(),
        ),
    ];
    for (cmd_id, payload) in payloads {
        let env = encode_single_oplog_request(cmd_id, &payload).unwrap();
        assert!(p::optional_data(&p::decode(&env).unwrap(), 1)
            .unwrap()
            .is_some());
    }
    decode_single_oplog_response(&p::message(&[p::int32(1, 0)]).unwrap()).unwrap();
    let err = decode_single_oplog_response(&p::message(&[p::int32(1, -2)]).unwrap()).unwrap_err();
    assert_eq!(
        ServiceRejected::find(&err).unwrap().service,
        Service::Contact
    );
    assert!(encode_oplog_sns_user_info(0, "", 0, 0, 12).is_err());
}

#[test]
fn privacy_switch_table_matches_expected_pairs() {
    assert_eq!(
        resolve_privacy_function_switches("need_verify_friend", true, 0),
        Some(vec![(4, 1)])
    );
    assert_eq!(
        resolve_privacy_function_switches("find_by_wechat_id", true, 0),
        Some(vec![(25, 2)])
    );
    assert_eq!(
        resolve_privacy_function_switches("find_by_phone", false, 0),
        Some(vec![(8, 1)])
    );
    assert_eq!(
        resolve_privacy_function_switches("find_by_qq", true, 0),
        Some(vec![(2, 2), (3, 2)])
    );
    assert_eq!(
        resolve_privacy_function_switches("add_by_group", true, 0),
        Some(vec![(38, 2)])
    );
    assert_eq!(
        resolve_privacy_function_switches("add_by_qrcode", true, 0),
        Some(vec![(39, 2)])
    );
    assert_eq!(
        resolve_privacy_function_switches("add_by_card", true, 0),
        Some(vec![(40, 2)])
    );
    assert_eq!(
        resolve_privacy_function_switches("add_by_other", true, 0),
        Some(vec![(105, 2)])
    );
    assert_eq!(
        resolve_privacy_function_switches("recommend_phone_contacts", false, 0),
        Some(vec![(7, 1)])
    );
    assert_eq!(
        resolve_privacy_function_switches("discover_scan", true, 0),
        Some(vec![(43, 1)])
    );
    assert_eq!(
        resolve_privacy_function_switches("discover_finder_live", false, 0),
        Some(vec![(55, 2)])
    );
    assert_eq!(
        resolve_privacy_function_switches("function_switch", true, 99),
        Some(vec![(99, 1)])
    );
    assert_eq!(resolve_privacy_function_switches("unknown", true, 0), None);
}

#[test]
fn mobile_contacts_and_radar_search_roundtrip() {
    let acc = state();
    let hash = hex::encode(crate::crypto::md5(b"13800138000"));
    let normalized = normalize_mobile_entries(&[
        "+86 138-0013-8000".into(),
        "AABBCCDDEEFF00112233445566778899".into(),
        "123".into(),
    ]);
    assert_eq!(
        normalized,
        vec![hash.clone(), "aabbccddeeff00112233445566778899".into()]
    );

    let _ = encode_upload_mcontact_request(&acc, &normalized).unwrap();
    decode_upload_mcontact_response(&p::message(&[p::bytes(1, &base_ok())]).unwrap()).unwrap();

    let _ = encode_get_mfriend_request(&acc, &normalized, Some("cur_md5")).unwrap();
    let friend = p::message(&[
        p::bytes(1, b"wxid_alice"),
        p::bytes(2, b"Alice"),
        p::bytes(3, hash.as_bytes()),
        p::bytes(9, b"alice_id"),
    ])
    .unwrap();
    let gm_reply = p::message(&[
        p::bytes(1, &base_ok()),
        p::bytes(3, &friend),
        p::bytes(4, b"next_md5"),
    ])
    .unwrap();
    let gm = decode_get_mfriend_response(&gm_reply).unwrap();
    assert_eq!(gm.md5.as_deref(), Some("next_md5"));
    assert_eq!(gm.friends[0].alias, "alice_id");

    let _ = encode_list_mfriend_request(&acc, &normalized).unwrap();
    let lm_reply = p::message(&[p::bytes(1, &base_ok()), p::bytes(4, &friend)]).unwrap();
    assert_eq!(
        decode_list_mfriend_response(&lm_reply).unwrap().friends[0].username,
        "wxid_alice"
    );

    let radar_req = encode_radar_search_request(&acc, 1, 121.5, 25.0, 50).unwrap();
    let rf = p::decode(&radar_req).unwrap();
    assert!(matches!(
        p::optional(&rf, 3).unwrap(),
        Some(p::Value::Fixed32(_))
    ));
    let member = p::message(&[
        p::bytes(1, b"wxid_near"),
        p::uint(2, 10),
        p::bytes(3, b"Neighbor"),
        p::bytes(5, b"enc_near"),
    ])
    .unwrap();
    let r_reply = p::message(&[
        p::bytes(1, &base_ok()),
        p::bytes(2, b"tkt"),
        p::uint(3, 1),
        p::bytes(5, &member),
    ])
    .unwrap();
    let radar = decode_radar_search_response(&r_reply).unwrap();
    assert_eq!(radar.ticket.as_deref(), Some("tkt"));
    assert_eq!(radar.members[0].distance, 10);

    let err = decode_radar_search_response(&p::message(&[p::bytes(1, &base_err(-9))]).unwrap())
        .unwrap_err();
    assert_eq!(
        ServiceRejected::find(&err).unwrap().service,
        Service::Contact
    );
}
