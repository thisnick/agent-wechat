use super::*;
use crate::DeviceProfile;

fn synthetic_state() -> AccountState {
    AccountState {
        schema: 1,
        device: DeviceProfile {
            device_id: b"0123456789abcdef".to_vec(),
            device_type: "UnifiedPCLinux x86_64".into(),
            client_version: -227271398,
        },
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
        long_host: "long.weixin.qq.com".into(),
        short_host: "short.weixin.qq.com".into(),
    }
}

#[test]
fn get_trans_text_encodes_and_decodes_roundtrip() {
    let state = synthetic_state();
    let req = encode_get_trans_text(
        &state,
        &[TranslateTextInput {
            client_msg_id: 42,
            text: "Hello",
            chat_room_id: Some("123@chatroom"),
            scene: 1,
        }],
        "zh_CN",
    )
    .unwrap();
    let rf = p::decode(&req).unwrap();
    assert_eq!(opt_str(&rf, 4).as_deref(), Some("zh_CN"));
    let org = p::decode(p::data(&rf, 3).unwrap()).unwrap();
    assert_eq!(opt_u32(&org, 4), Some(1));
    assert!(p::optional(&org, 5).unwrap().is_none());

    let base_ok = p::message(&[p::int32(1, 0)]).unwrap();
    let item = p::message(&[
        p::uint(1, 42),
        p::bytes(2, "你好".as_bytes()),
        p::int32(3, 0),
        p::bytes(4, "WeChat Translate".as_bytes()),
        p::int32(6, 1),
    ])
    .unwrap();
    let resp = p::message(&[
        p::bytes(1, &base_ok),
        p::uint(2, 1),
        p::bytes(3, &item),
        p::bytes(4, b"zh_CN"),
    ])
    .unwrap();
    let decoded = decode_get_trans_text(&resp, "en").unwrap();
    assert_eq!(decoded.len(), 1);
    assert_eq!(decoded[0].translated_text, "你好");
    assert_eq!(
        decoded[0].brand_wording.as_deref(),
        Some("WeChat Translate")
    );
    assert!(decoded[0].can_re_trans);
}

#[test]
fn text_lang_detect_and_web_translate_h5_roundtrip() {
    let state = synthetic_state();
    let detect_req = encode_text_lang_detect(&state, "Bonjour").unwrap();
    let df = p::decode(&detect_req).unwrap();
    assert_eq!(opt_str(&df, 2).as_deref(), Some("Bonjour"));
    assert_eq!(opt_u32(&df, 3), Some(1));
    assert_eq!(opt_u32(&df, 5), Some(1));

    let base_ok = p::message(&[p::int32(1, 0)]).unwrap();
    let detect_resp = p::message(&[p::bytes(1, &base_ok), p::bytes(3, b"fr")]).unwrap();
    assert_eq!(
        decode_text_lang_detect(&detect_resp)
            .unwrap()
            .detected_lang
            .as_deref(),
        Some("fr")
    );

    let h5_req = encode_web_translate_h5(
        &state,
        "https://example.test/article",
        &["Hello".into(), "World".into()],
        "",
        "zh_CN",
    )
    .unwrap();
    let hf = p::decode(&h5_req).unwrap();
    assert_eq!(opt_u32(&hf, 2), Some(2));
    assert_eq!(opt_str(&hf, 4).as_deref(), Some("auto"));
    assert_eq!(opt_str(&hf, 5).as_deref(), Some("zh_CN"));
    assert_eq!(
        opt_str(&hf, 7).as_deref(),
        Some("https://example.test/article")
    );

    let h5_resp = p::message(&[
        p::bytes(1, &base_ok),
        p::bytes(3, "你好".as_bytes()),
        p::bytes(3, "世界".as_bytes()),
        p::int32(4, 0),
        p::bytes(5, b"WeChat"),
        p::bytes(6, b"zh_CN"),
    ])
    .unwrap();
    let decoded = decode_web_translate_h5(&h5_resp).unwrap();
    assert_eq!(decoded.targets, vec!["你好", "世界"]);
    assert_eq!(decoded.to_lang.as_deref(), Some("zh_CN"));

    let rejected = p::message(&[p::bytes(1, &p::message(&[p::int32(1, -44)]).unwrap())]).unwrap();
    let err = decode_web_translate_h5(&rejected).unwrap_err();
    assert_eq!(
        ServiceRejected::find(&err).unwrap().service,
        Service::Translation
    );
    assert!(encode_text_lang_detect(&state, "   ").is_err());
    assert!(encode_web_translate_h5(&state, "", &[], "auto", "en").is_err());
}
