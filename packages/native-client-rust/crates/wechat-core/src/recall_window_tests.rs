use super::*;
use wechat_profile::{DecodeState, DecodedField, RawFields, SourceMessageId};

const SENT: i64 = 1_800_000_000;

fn message(kind: i64, subtype: i64, status: i64) -> Message {
    let empty = DecodedField {
        text: None,
        state: DecodeState::Null,
        compression_flag: None,
    };
    let status = SqlValue::Integer(status.to_string());
    Message {
        id: SourceMessageId {
            database: "message_0.db".into(),
            table: "Msg_synthetic".into(),
            local_id: "1".into(),
        },
        server_message_id: Some("42".into()),
        server_id_signed: None,
        peer: Some("peer".into()),
        sender: Some("own".into()),
        outgoing: Some(true),
        message_type: kind,
        local_type: (subtype << 32 | kind).to_string(),
        create_time: SENT,
        sort_seq: None,
        content: empty.clone(),
        source: empty,
        raw_fields: RawFields::from([("status".into(), status)]),
    }
}

/// The last age at which the message can be recalled, checked on both sides.
fn last_age(message: &Message, limit: RecallLimit) -> i64 {
    let age = limit.seconds();
    assert_eq!(check(message, SENT + age), Ok(()));
    let late = check(message, SENT + age + 1);
    assert_eq!(late, Err(RecallExpired { limit }));
    age
}

#[test]
fn ordinary_messages_have_two_minutes() {
    // Text, photo, voice, card, video, sticker, location, link, chat history,
    // quote, pat, and the notice posted while a file uploads.
    let plain = [1, 3, 34, 42, 43, 47, 48].map(|kind| (kind, 0));
    let app = [5, 19, 57, 62, 74].map(|subtype| (MESSAGE_TYPE, subtype));
    for (kind, subtype) in plain.into_iter().chain(app) {
        let message = message(kind, subtype, 2);
        assert!(recallable_kind(&message));
        assert_eq!(last_age(&message, RecallLimit::TwoMinutes), 120);
    }
}

#[test]
fn files_have_three_hours_and_stopped_uploads_five_days() {
    for subtype in [6, 130] {
        let settled = message(MESSAGE_TYPE, subtype, 2);
        assert_eq!(last_age(&settled, RecallLimit::ThreeHours), 10_800);
        for status in [9, 10] {
            let stopped = message(MESSAGE_TYPE, subtype, status);
            assert_eq!(last_age(&stopped, RecallLimit::FiveDays), 431_999);
        }
    }
    // The status means this only for a file.
    let text = message(1, 0, 9);
    assert_eq!(last_age(&text, RecallLimit::TwoMinutes), 120);
}

#[test]
fn a_row_without_a_stored_subtype_uses_the_one_in_its_xml() {
    let row = |subtype: i64, prefix: &str| {
        let mut message = message(MESSAGE_TYPE, 0, 2);
        message.peer = Some("1@chatroom".into());
        message.content.text = Some(format!(
            "{prefix}<msg><appmsg appid=\"\"><title>report.pdf</title>\
             <type>{subtype}</type></appmsg></msg>"
        ));
        message
    };
    for prefix in ["", "own:\n"] {
        for subtype in [6, 130] {
            assert_eq!(limit(&row(subtype, prefix)), RecallLimit::ThreeHours);
        }
        for payment in [2000, 2001] {
            assert!(!recallable_kind(&row(payment, prefix)));
        }
    }
}

#[test]
fn a_message_from_the_future_is_expired_beyond_a_small_clock_difference() {
    let text = message(1, 0, 2);
    assert_eq!(check(&text, SENT - 10), Ok(()));
    assert!(check(&text, SENT - 11).is_err());
}

#[test]
fn calls_payments_and_notices_are_never_recalled() {
    for (kind, subtype) in [(50, 0), (49, 2000), (49, 2001), (10_000, 0), (0, 0)] {
        assert!(!recallable_kind(&message(kind, subtype, 2)));
    }
}

#[test]
fn built_in_and_service_chats_have_no_recall() {
    for chat in [
        "filehelper",
        "notifymessage",
        "gh_synthetic",
        "mphelper",
        "gh_synthetic@app",
        "synthetic@qy_u",
        "synthetic@qy_g",
        "synthetic@weclaw",
    ] {
        assert!(!recallable_chat(chat), "{chat}");
    }
    for chat in ["wxid_synthetic", "1@chatroom", "2@openim", "3@im.chatroom"] {
        assert!(recallable_chat(chat), "{chat}");
    }
}
