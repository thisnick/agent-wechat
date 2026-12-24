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

// The expected bytes below are written out by hand from the field layout: tag, length, value.
#[test]
fn a_creation_names_the_chat_and_message_and_leaves_the_id_empty() {
    let input = MessageReminderInput {
        chat: "r@chatroom".into(),
        server_message_id: 300,
        text: "Hi".into(),
        remind_at: 1_800_000_000,
    };
    let request = encode_create_message_reminder(&synthetic_state(), &input).unwrap();
    let mut expected = b"\x10\x01\x1a\x21".to_vec();
    expected.extend(b"\x0a\x00\x10\x01\x18\x80\xa4\xa7\xda\x06\x20\x01");
    expected.extend(b"\x2a\x13\x0a\x02Hi\x1a\x0ar@chatroom\x20\xac\x02");
    expected.extend(b"\x20\x02");
    assert_eq!(after_base(&request), expected);

    type Change = fn(&mut MessageReminderInput);
    let changes: [Change; 5] = [
        |bad| bad.chat.clear(),
        |bad| bad.server_message_id = 0,
        |bad| bad.remind_at = 0,
        |bad| bad.text.clear(),
        |bad| bad.text = "x".repeat(MAX_REMINDER_TEXT_BYTES + 1),
    ];
    for change in changes {
        let mut bad = input.clone();
        change(&mut bad);
        assert!(encode_create_message_reminder(&synthetic_state(), &bad).is_err());
    }
}

#[test]
fn a_removal_names_only_the_id_and_a_list_request_nothing() {
    let state = synthetic_state();
    let request = encode_remove_message_reminder(&state, "7@nrid").unwrap();
    assert_eq!(
        after_base(&request),
        b"\x10\x02\x1a\x08\x0a\x067@nrid\x20\x02"
    );
    assert!(encode_remove_message_reminder(&state, "").is_err());
    let too_long = "7".repeat(MAX_REMINDER_ID_BYTES + 1);
    assert!(encode_remove_message_reminder(&state, &too_long).is_err());
    let request = encode_get_message_reminders(&state).unwrap();
    assert_eq!(after_base(&request), b"");
}

// Replies below have the shape the service returned on 2026-12-23, with synthetic values.
#[test]
fn a_creation_reply_gives_the_id() {
    let reply = b"\x0a\x04\x08\x00\x12\x00\x12\x067@nrid";
    assert_eq!(decode_create_message_reminder(reply).unwrap(), "7@nrid");
    assert!(decode_create_message_reminder(b"\x0a\x04\x08\x00\x12\x00").is_err());
    decode_remove_message_reminder(b"\x0a\x04\x08\x00\x12\x00").unwrap();
}

#[test]
fn a_list_keeps_chat_message_reminders() {
    let head = b"\x0a\x067@nrid\x10\x01\x18\x80\xa4\xa7\xda\x06";
    let message = b"\x2a\x10\x0a\x02Hi\x1a\x01p\x20\xac\x02\x2a\x04Peer";
    let tail = b"\x30\xf4\xa3\xa7\xda\x06\x38\x00\x42\x00\x50\x00";
    let item = |kind: u8| {
        let mut item = head.to_vec();
        item.extend([0x20, kind]);
        // What another kind has in this field is not a message.
        item.extend(if kind == 1 {
            &message[..]
        } else {
            b"\x2a\x02\xff\xff"
        });
        item.extend(tail);
        item
    };
    let mut reply = b"\x0a\x04\x08\x00\x12\x00".to_vec();
    // A reminder of another kind, an entry without a message, then a chat message's reminder.
    for item in [item(2), head.to_vec(), item(1)] {
        reply.extend([0x12, u8::try_from(item.len()).unwrap()]);
        reply.extend(item);
    }
    assert_eq!(
        decode_get_message_reminders(&reply).unwrap(),
        [PendingMessageReminder {
            id: "7@nrid".into(),
            chat: "p".into(),
            chat_name: Some("Peer".into()),
            server_message_id: 300,
            text: "Hi".into(),
            remind_at: 1_800_000_000,
            created_at: Some(1_799_999_988),
        }]
    );
    let empty = decode_get_message_reminders(b"\x0a\x04\x08\x00\x12\x00").unwrap();
    assert!(empty.is_empty());
}

#[test]
fn a_refusal_keeps_the_service_code() {
    let reply = b"\x0a\x0d\x08\xfe\xff\xff\xff\xff\xff\xff\xff\xff\x01\x12\x00";
    let errors = [
        decode_create_message_reminder(reply).unwrap_err(),
        decode_remove_message_reminder(reply).unwrap_err(),
        decode_get_message_reminders(reply).unwrap_err(),
    ];
    for error in errors {
        let rejected = ServiceRejected::find(&error).unwrap();
        assert_eq!(rejected.service, Service::MessageReminders);
        assert_eq!(rejected.code, -2);
    }
}
