use super::*;
use crate::media::MediaDescriptor;

const BOT: &str = "bot@weclaw";

pub(crate) fn state() -> AccountState {
    AccountState {
        schema: 1,
        device: crate::DeviceProfile {
            device_id: b"0123456789abcdef".to_vec(),
            device_type: "D".into(),
            client_version: -227271398,
        },
        uin: 42,
        own_username: "self".into(),
        cookie: vec![],
        session_key: vec![6; 16],
        request_key: vec![7; 24],
        response_key: vec![8; 24],
        auto_auth_key: vec![],
        key_info: vec![],
        database_password: vec![],
        auth_snapshot: crate::AuthSnapshot::default(),
        long_host: "long.weixin.qq.com".into(),
        short_host: "short.weixin.qq.com".into(),
    }
}

fn uploaded(quality: MediaQuality, bytes: u32) -> UploadedMedia {
    UploadedMedia {
        descriptor: MediaDescriptor {
            file_id: "file".into(),
            aes_key: vec![0x11; 16],
            quality,
            expected_bytes: Some(bytes.into()),
            expected_md5: Some("22".repeat(16)),
            strict_size: true,
            expires_at: None,
        },
        plaintext_bytes: bytes,
        md5: "22".repeat(16),
        sha256: "33".repeat(32),
        file_name: "note.txt".into(),
        width: Some(120),
        height: Some(80),
    }
}

fn image(original: Option<u32>) -> UploadedImage {
    UploadedImage {
        original: original.map(|bytes| uploaded(MediaQuality::Original, bytes)),
        standard: uploaded(MediaQuality::Standard, 500),
        thumbnail: uploaded(MediaQuality::Thumbnail, 50),
    }
}

/// The message pack of a request, after checking what wraps it.
fn pack(message: &ClawBotMessage) -> Vec<p::Field> {
    let state = state();
    let request = p::decode(&request(&state, BOT, "client", message).unwrap()).unwrap();
    assert_eq!(p::scalar(&request, 2).unwrap(), 24);
    let pack = p::decode(p::data(&request, 3).unwrap()).unwrap();
    let own = state.own_username.as_bytes();
    for (field, value) in [
        (2, own),
        (3, BOT.as_bytes()),
        (4, b"client"),
        (7, BOT.as_bytes()),
    ] {
        assert_eq!(p::data(&pack, field).unwrap(), value, "field {field}");
    }
    pack
}

fn inner(pack: &[p::Field], number: u32) -> Vec<p::Field> {
    p::decode(p::data(pack, number).unwrap()).unwrap()
}

fn numbers(fields: &[p::Field], of: &[u32]) -> Vec<u64> {
    of.iter().map(|n| p::scalar(fields, *n).unwrap()).collect()
}

#[test]
fn text_is_type_1_in_field_101() {
    let pack = pack(&ClawBotMessage::Text("hi".into()));
    assert_eq!(p::scalar(&pack, 1).unwrap(), 1);
    assert_eq!(p::data(&inner(&pack, 101), 1).unwrap(), b"hi");
}

#[test]
fn an_image_names_its_upload_once_and_every_copy_size() {
    let pack = pack(&ClawBotMessage::Image(Box::new(image(Some(9000)))));
    assert_eq!(p::scalar(&pack, 1).unwrap(), 3);
    let image = inner(&pack, 102);
    assert_eq!(p::data(&image, 1).unwrap(), "11".repeat(16).as_bytes());
    assert_eq!(p::data(&image, 3).unwrap(), b"file");
    // Encryption version, original, standard and thumbnail bytes, height, width.
    let sizes = numbers(&image, &[2, 4, 5, 6, 7, 8]);
    assert_eq!(sizes, [1, 9000, 500, 50, 80, 120]);
}

#[test]
fn an_image_whose_copies_are_separate_uploads_is_refused() {
    let state = state();
    let mut image = image(None);
    image.thumbnail.descriptor.file_id = "other".into();
    let message = ClawBotMessage::Image(Box::new(image));
    assert!(request(&state, BOT, "client", &message).is_err());
}

#[test]
fn video_file_and_voice_use_their_own_fields() {
    let video = pack(&ClawBotMessage::Video {
        upload: Box::new(UploadedVideo {
            video: uploaded(MediaQuality::Video, 700),
            thumbnail: uploaded(MediaQuality::Thumbnail, 50),
            original: None,
        }),
        play_seconds: 6,
    });
    assert_eq!(p::scalar(&video, 1).unwrap(), 43);
    // Bytes, seconds, thumbnail bytes, width, height.
    let sizes = numbers(&inner(&video, 103), &[4, 5, 8, 9, 10]);
    assert_eq!(sizes, [700, 6, 50, 120, 80]);

    let file = pack(&ClawBotMessage::File(Box::new(uploaded(
        MediaQuality::File,
        9,
    ))));
    assert_eq!(numbers(&file, &[1, 8]), [49, 6]);
    let card = inner(&file, 104);
    let xml = std::str::from_utf8(p::data(&card, 1).unwrap()).unwrap();
    assert!(xml.contains("<title>note.txt</title>") && xml.contains("<type>6</type>"));
    // Without one root element, ClawBot gets this XML as text and not the file.
    assert!(xml.starts_with("<msg><appmsg ") && xml.ends_with("</msg>"));

    let voice = pack(&ClawBotMessage::Voice {
        upload: Box::new(uploaded(MediaQuality::Voice, 300)),
        duration_ms: 1500,
    });
    assert_eq!(p::scalar(&voice, 1).unwrap(), 34);
    let voice = inner(&voice, 109);
    assert_eq!(numbers(&voice, &[1, 2, 3]), [4, 1500, 300]);
    assert_eq!(p::data(&voice, 6).unwrap(), b"file");
}

#[test]
fn only_a_clawbot_chat_is_a_destination() {
    let state = state();
    let message = ClawBotMessage::Text("hi".into());
    assert!(request(&state, "peer", "client", &message).is_err());
}

#[test]
fn a_reply_gives_the_server_id_or_the_refusal() {
    // Hand-written: base response {1: 0}, then server ID 300 as a varint.
    let sent = response(&[0x0a, 0x02, 0x08, 0x00, 0x10, 0xac, 0x02]).unwrap();
    assert_eq!(sent.status, SendStatus::ServerAccepted);
    assert_eq!(sent.server_message_id.as_deref(), Some("300"));
    // Base response {1: 5}: refused, so there is no ID.
    let refused = response(&[0x0a, 0x02, 0x08, 0x05]).unwrap();
    assert_eq!(
        (refused.status, refused.service_code),
        (SendStatus::Rejected, 5)
    );
    // Accepted without an ID is not a known outcome.
    assert!(response(&[0x0a, 0x02, 0x08, 0x00]).is_err());
}

#[test]
fn a_read_notice_is_type_51_naming_the_last_message() {
    let read = crate::SessionReadNotification {
        peer_username: BOT.into(),
        last_message_server_id: "12".into(),
        last_message_create_time: 1_700_000_005,
        client_message_id: "client".into(),
    };
    let request = p::decode(&read_request(&state(), &read).unwrap()).unwrap();
    let pack = p::decode(p::data(&request, 3).unwrap()).unwrap();
    assert_eq!(p::scalar(&pack, 1).unwrap(), 51);
    assert_eq!(p::data(&pack, 3).unwrap(), BOT.as_bytes());
    let status = p::decode(p::data(&pack, 108).unwrap()).unwrap();
    assert_eq!(p::scalar(&status, 2).unwrap(), 1);
    let function = p::decode(p::data(&status, 3).unwrap()).unwrap();
    assert_eq!(p::data(&function, 1).unwrap(), b"lastMessage");
    let argument: serde_json::Value =
        serde_json::from_slice(p::data(&function, 2).unwrap()).unwrap();
    let expected = serde_json::json!({"messageSvrId": "12", "MsgCreateTime": "1700000005"});
    assert_eq!(argument, expected);
    let ordinary = crate::SessionReadNotification {
        peer_username: "friend".into(),
        ..read
    };
    assert!(read_request(&state(), &ordinary).is_err());
}

#[test]
fn a_mark_is_type_51_with_only_its_code() {
    for (mark, code) in [
        (crate::SessionMark::Unread, 13),
        (crate::SessionMark::Read, 14),
    ] {
        let mark = crate::SessionMarkNotification {
            peer_username: BOT.into(),
            mark,
            client_message_id: "client".into(),
        };
        let request = p::decode(&mark_request(&state(), &mark).unwrap()).unwrap();
        let pack = p::decode(p::data(&request, 3).unwrap()).unwrap();
        assert_eq!(p::scalar(&pack, 1).unwrap(), 51);
        let status = p::decode(p::data(&pack, 108).unwrap()).unwrap();
        assert_eq!(p::scalar(&status, 2).unwrap(), code);
        assert_eq!(status.len(), 1);
    }
}
