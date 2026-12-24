//! What a pin of each message type says. The XML is synthetic and hand-written.
use super::*;
use wechat_profile::{DecodeState, DecodedField, SourceMessageId};

fn stored(kind: i64, text: &str) -> Message {
    let field = |text| DecodedField {
        text,
        state: DecodeState::Utf8,
        compression_flag: None,
    };
    Message {
        id: SourceMessageId {
            database: "message/message_0.db".into(),
            table: "Msg_example".into(),
            local_id: "1".into(),
        },
        server_message_id: Some("42".into()),
        server_id_signed: Some("42".into()),
        peer: Some("synthetic@chatroom".into()),
        sender: Some("ada".into()),
        outgoing: Some(false),
        message_type: kind,
        local_type: kind.to_string(),
        create_time: 100,
        sort_seq: None,
        content: field(Some(format!("ada:\n{text}"))),
        source: field(None),
        raw_fields: Default::default(),
    }
}

fn summary(kind: i64, text: &str) -> Option<String> {
    pin_summary(&stored(kind, text), Some("own"))
}

fn app(subtype: i32, rest: &str) -> Option<String> {
    let xml =
        format!("<msg><appmsg><title>Trip plan</title><type>{subtype}</type>{rest}</appmsg></msg>");
    summary(MSG_TYPE_APP, &xml)
}

#[test]
fn text_and_media_pins_have_their_label_and_text() {
    for (kind, text, expected) in [
        (1, "hello\nall", "hello\nall"),
        (3, "<msg><img/></msg>", "📷"),
        (43, "<msg><videomsg/></msg>", "🎬"),
        (47, "<msg><emoji/></msg>", "😀"),
        (34, "<msg><voicemsg voicelength='2500'/></msg>", "🎤 3\""),
        (34, "<msg><voicemsg voicelength='90'/></msg>", "🎤 1\""),
        (
            48,
            "<msg><location x='1' y='2' label='Street 1' poiname='Park'/></msg>",
            "📍 Park",
        ),
        (
            50,
            "<voipmsg type='VoIPBubbleMsg'><VoIPBubbleMsg><room_type>1</room_type></VoIPBubbleMsg></voipmsg>",
            "📞",
        ),
        (
            50,
            "<voipmsg type='VoIPBubbleMsg'><VoIPBubbleMsg><room_type>0</room_type></VoIPBubbleMsg></voipmsg>",
            "📹",
        ),
        (
            42,
            "<msg username='gh_news' nickname='News' certflag='24'/>",
            "📇 News",
        ),
        (66, "<msg username='x@openim' nickname='Chen'/>", "📇 Chen"),
    ] {
        assert_eq!(summary(kind, text).as_deref(), Some(expected), "{text}");
    }
    let mut own = stored(1, "");
    own.outgoing = Some(true);
    own.content.text = Some("mine".into());
    assert_eq!(pin_summary(&own, Some("own")).as_deref(), Some("mine"));
}

#[test]
fn application_message_pins_have_their_label_and_title() {
    for (subtype, rest, expected) in [
        (1, "", "Trip plan"),
        (3, "", "🎵 Trip plan"),
        (4, "", "🎬 Trip plan"),
        (5, "", "🔗 Trip plan"),
        (6, "", "📎 Trip plan"),
        (8, "", "😀"),
        (19, "", "💬"),
        (24, "<des>Bring water</des>", "📝 Bring water"),
        (33, "", "📱 Trip plan"),
        (57, "", "Trip plan"),
        (130, "", "📎 Trip plan"),
        (
            51,
            "<finderFeed><nickname>Ada</nickname></finderFeed>",
            "📺 Ada",
        ),
        (
            63,
            "<finderLive><nickname>Ada</nickname></finderLive>",
            "🔴 Ada",
        ),
        (
            87,
            "<textannouncement>Meet at 3</textannouncement>",
            "Meet at 3",
        ),
    ] {
        assert_eq!(app(subtype, rest).as_deref(), Some(expected), "{subtype}");
    }
}

#[test]
fn a_long_note_is_not_shortened() {
    let text = "long ".repeat(400) + "end";
    let note = app(24, &format!("<des>{text}</des>"));
    assert_eq!(note, Some(format!("📝 {text}")));
}

#[test]
fn messages_the_official_client_never_pins_have_no_summary() {
    for subtype in [
        app::FILE_UPLOAD_NOTICE,
        app::FILE_UPLOAD_NOTICE_VARIANT,
        2000,
        2001,
    ] {
        assert_eq!(app(subtype, ""), None, "{subtype}");
    }
    let personal = "<msg username='wxid_card' nickname='Ada'/>";
    assert_eq!(summary(42, personal), None);
    assert_eq!(summary(10000, "a notice"), None);
}

#[test]
fn a_type_without_a_text_of_its_own_shows_only_its_emoji() {
    let place = "<msg><location x='1' y='2' label='Street 1'/></msg>";
    assert_eq!(summary(48, place).as_deref(), Some("📍"));
    let untitled = "<msg><appmsg><title></title><type>5</type></appmsg></msg>";
    assert_eq!(summary(MSG_TYPE_APP, untitled).as_deref(), Some("🔗"));
}
