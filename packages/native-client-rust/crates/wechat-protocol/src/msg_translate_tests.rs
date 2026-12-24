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

/// The request after its base request (field 1), whose bytes other tests cover.
fn after_base(request: &[u8]) -> &[u8] {
    assert_eq!(request[0], 0x0a);
    let (mut len, mut at, mut shift) = (0usize, 1usize, 0);
    loop {
        let byte = request[at];
        len |= usize::from(byte & 0x7f) << shift;
        (at, shift) = (at + 1, shift + 7);
        if byte & 0x80 == 0 {
            // The base request ends with scene 0.
            assert_eq!(request[at + len - 2..at + len], [0x30, 0x00]);
            return &request[at + len..];
        }
    }
}

fn text(text: &str, room: Option<&str>) -> TranslateTextInput {
    TranslateTextInput {
        client_msg_id: 1,
        text: text.into(),
        chat_room_id: room.map(str::to_owned),
    }
}

// The expected bytes below are written out by hand from the field layout: tag, length, value.
#[test]
fn a_translation_request_has_the_texts_and_the_target() {
    let state = synthetic_state();
    let request = encode_get_trans_text(&state, &[text("Hi", None)], "zh_CN").unwrap();
    assert_eq!(
        after_base(&request),
        b"\x10\x01\x1a\x08\x08\x01\x12\x02Hi\x20\x00\x22\x05zh_CN"
    );
    let request = encode_get_trans_text(&state, &[text("Hi", Some("r"))], " en ").unwrap();
    assert_eq!(
        after_base(&request),
        b"\x10\x01\x1a\x0b\x08\x01\x12\x02Hi\x1a\x01r\x20\x00\x22\x02en"
    );
    for (items, target) in [
        (vec![], "en"),
        (vec![text(" ", None)], "en"),
        (
            vec![text(&"x".repeat(MAX_TRANSLATE_TEXT_BYTES + 1), None)],
            "en",
        ),
        (vec![text("Hi", None)], ""),
        (vec![text("Hi", None)], "a-language-name-too-long"),
    ] {
        assert!(encode_get_trans_text(&state, &items, target).is_err());
    }
}

// Replies below have the shape the service returned on 2026-12-23, with synthetic text.
#[test]
fn a_translation_reply_keeps_the_source_language_and_the_credit() {
    let mut reply = b"\x0a\x04\x08\x00\x12\x00\x10\x01\x1a\x32".to_vec();
    reply.extend(b"\x08\x01\x12\x06\xe4\xbd\xa0\xe5\xa5\xbd\x18\x00\x22\x14Translated by Weixin");
    reply.extend(b"\x2a\x08\x08\x04\x12\x04\x08\x05\x10\x03\x30\x01\x42\x02en");
    reply.extend(b"\x22\x05zh_CN");
    assert_eq!(
        decode_get_trans_text(&reply).unwrap(),
        TranslateReply {
            items: vec![TranslatedText {
                client_msg_id: 1,
                text: "你好".into(),
                ret: 0,
                credit: Some("Translated by Weixin".into()),
                source_lang: Some("en".into()),
            }],
            target_lang: Some("zh_CN".into()),
        }
    );
}

#[test]
fn a_text_the_service_did_not_translate_keeps_its_result() {
    let reply = b"\x0a\x04\x08\x00\x12\x00\x10\x01\x1a\x0d\x08\x01\x18\xfb\xff\xff\xff\xff\xff\xff\xff\xff\x01";
    let reply = decode_get_trans_text(reply).unwrap();
    assert_eq!(reply.items[0].ret, -5);
    assert_eq!(reply.items[0].text, "");
    assert_eq!(reply.target_lang, None);
}

#[test]
fn language_detection_names_the_most_likely_language() {
    let request = encode_text_lang_detect(&synthetic_state(), "Hi").unwrap();
    assert_eq!(after_base(&request), b"\x12\x02Hi\x18\x01\x28\x01");
    let mut reply = b"\x0a\x06\x08\x00\x12\x02\x0a\x00".to_vec();
    reply.extend(b"\x12\x0f\x0a\x02en\x10\x64\x19\x00\x00\x00\x00\x00\x00\x59\x40");
    reply.extend(b"\x12\x0f\x0a\x02es\x10\x00\x19\x00\x00\x00\x00\x00\x00\x00\x00");
    reply.extend(b"\x1a\x02en\x20\x01\x28\x39\x30\x00");
    let reply = decode_text_lang_detect(&reply).unwrap();
    assert_eq!(reply.detected_lang.as_deref(), Some("en"));
    assert!(encode_text_lang_detect(&synthetic_state(), "  ").is_err());
}

#[test]
fn a_refusal_keeps_the_service_code() {
    let reply = b"\x0a\x0d\x08\xfe\xff\xff\xff\xff\xff\xff\xff\xff\x01\x12\x00";
    let errors = [
        decode_get_trans_text(reply).unwrap_err(),
        decode_text_lang_detect(reply).unwrap_err(),
    ];
    for error in errors {
        let rejected = ServiceRejected::find(&error).unwrap();
        assert_eq!(rejected.service, Service::Translation);
        assert_eq!(rejected.code, -2);
    }
}

/// A reply with one text, whose fields are given.
fn reply_with(item: &[u8]) -> Vec<u8> {
    let mut reply = b"\x0a\x04\x08\x00\x12\x00".to_vec();
    reply.extend([0x1a, item.len() as u8]);
    reply.extend(item);
    reply
}

#[test]
fn a_translation_keeps_its_spaces_and_line_breaks() {
    let reply = decode_get_trans_text(&reply_with(b"\x08\x01\x12\x05 a\nb\n")).unwrap();
    assert_eq!(reply.items[0].text, " a\nb\n");

    // More than 64 KiB: 70,000 bytes is the varint f0 a2 04.
    let mut long = b"\x0a\x04\x08\x00\x12\x00\x1a\xf6\xa2\x04\x08\x01\x12\xf0\xa2\x04".to_vec();
    long.extend([b'x'; 70_000]);
    let reply = decode_get_trans_text(&long).unwrap();
    assert_eq!(reply.items[0].text.len(), 70_000);
}

#[test]
fn a_malformed_translation_is_an_error() {
    for bad in [
        // The text isn't UTF-8.
        b"\x08\x01\x12\x01\xff".as_slice(),
        // The text is a number.
        b"\x08\x01\x10\x01",
        // No number, a repeated number and one past 32 bits.
        b"\x12\x01a",
        b"\x08\x01\x08\x01\x12\x01a",
        b"\x08\x80\x80\x80\x80\x10\x12\x01a",
        // A result past 32 bits.
        b"\x08\x01\x12\x01a\x18\x80\x80\x80\x80\x10",
    ] {
        assert!(decode_get_trans_text(&reply_with(bad)).is_err(), "{bad:x?}");
    }
    // Two entries for the same text, and an entry that is a number.
    let twice = b"\x0a\x04\x08\x00\x12\x00\x1a\x02\x08\x01\x1a\x02\x08\x01";
    assert!(decode_get_trans_text(twice).is_err());
    assert!(decode_get_trans_text(b"\x0a\x04\x08\x00\x12\x00\x18\x01").is_err());
    // A detected language that isn't UTF-8.
    assert!(decode_text_lang_detect(b"\x0a\x04\x08\x00\x12\x00\x1a\x01\xff").is_err());
}
