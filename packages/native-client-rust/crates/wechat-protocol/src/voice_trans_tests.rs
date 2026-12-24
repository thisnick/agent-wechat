use super::*;
use crate::DeviceProfile;

const SILK: &[u8] = b"\x02#!SILK_V3\x03\x00abc";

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

fn note(audio: &[u8], scene: VoiceTransScene) -> VoiceTransInput {
    VoiceTransInput {
        voice_id: "v1".into(),
        msg_id: 7,
        new_msg_id: 999,
        from_user: "a".into(),
        to_user: "b".into(),
        scene,
        audio: audio.into(),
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
fn the_check_request_declares_silk_as_16_khz() {
    let input = note(SILK, VoiceTransScene::Direct);
    let request = encode_check_voice_trans(&synthetic_state(), &input).unwrap();
    let mut expected = b"\x12\x02v1\x18\x0f\x20\x07".to_vec();
    // Voice attributes: file type 6, encode type 6, 16000 (0x80 0x7d), 16 bits.
    expected.extend(b"\x2a\x09\x08\x06\x10\x06\x18\x80\x7d\x20\x10");
    expected.extend(b"\x30\xe7\x07\x38\x01\x42\x01a\x4a\x01b");
    assert_eq!(after_base(&request), expected);
}

#[test]
fn an_amr_note_of_a_group_is_declared_as_8_khz() {
    let input = note(b"#!AMR\n123", VoiceTransScene::Group);
    let request = encode_check_voice_trans(&synthetic_state(), &input).unwrap();
    let mut expected = b"\x12\x02v1\x18\x09\x20\x07".to_vec();
    expected.extend(b"\x2a\x09\x08\x05\x10\x05\x18\xc0\x3e\x20\x10");
    expected.extend(b"\x30\xe7\x07\x38\x02\x42\x01a\x4a\x01b");
    assert_eq!(after_base(&request), expected);
}

#[test]
fn audio_the_service_does_not_take_is_refused_before_a_request() {
    for audio in [&b"#!AMR-WB\n1"[..], b"#!OPUS_RAW_V1", b"RIFF", b""] {
        let input = note(audio, VoiceTransScene::Direct);
        assert!(!supported_voice_trans_audio(audio));
        assert!(encode_check_voice_trans(&synthetic_state(), &input).is_err());
        assert!(encode_upload_voice_for_trans(&synthetic_state(), &input, 0, 1).is_err());
    }
}

#[test]
fn an_upload_request_carries_its_piece_and_range() {
    let input = note(SILK, VoiceTransScene::Direct);
    let request = encode_upload_voice_for_trans(&synthetic_state(), &input, 12, 3).unwrap();
    let mut expected = b"\x12\x02v1".to_vec();
    expected.extend(b"\x1a\x09\x08\x06\x10\x06\x18\x80\x7d\x20\x10");
    // Total 15, start 12, length 3; then the three bytes as a buffer.
    expected.extend(b"\x22\x06\x08\x0f\x10\x0c\x18\x03\x2a\x07\x08\x03\x12\x03abc");
    expected.extend(b"\x30\x01\x3a\x01a\x42\x01b");
    assert_eq!(after_base(&request), expected);
    for (start, len) in [(0, 0), (15, 1), (12, 4), (u32::MAX, u32::MAX)] {
        assert!(encode_upload_voice_for_trans(&synthetic_state(), &input, start, len).is_err());
    }
}

#[test]
fn the_poll_request_names_the_transcription() {
    let request = encode_get_voice_trans_res(&synthetic_state(), "v1").unwrap();
    assert_eq!(after_base(&request), b"\x12\x02v1");
    assert!(encode_get_voice_trans_res(&synthetic_state(), "").is_err());
}

// Replies below have the shape the service returned on 2026-12-23, with synthetic values.
#[test]
fn a_check_reply_with_status_1_asks_for_the_audio() {
    let reply = hex::decode(
        "0a040800120010011a0a08001000220208002800220a089b9001100018808001\
         2a0208023000",
    )
    .unwrap();
    let decoded = decode_check_voice_trans(&reply).unwrap();
    assert_eq!(
        decoded,
        CheckVoiceReply {
            upload: Some(VoiceTransUpload {
                start: 0,
                chunk_len: 16_384
            }),
            result: VoiceTransText::default(),
            poll_interval_secs: 2,
        }
    );
    // Another status wants no audio.
    let mut other = reply;
    other[7] = 0;
    assert_eq!(decode_check_voice_trans(&other).unwrap().upload, None);
}

#[test]
fn an_upload_reply_names_the_next_byte_and_0_after_the_last_piece() {
    let middle = hex::decode("0a0408001200120b089b900110808001189b10").unwrap();
    assert_eq!(
        decode_upload_voice_for_trans(&middle).unwrap(),
        UploadVoiceTransReply {
            next_start_pos: Some(16_384),
            next_len: Some(2_075),
        }
    );
    let last = hex::decode("0a04080012001206080010001800").unwrap();
    assert_eq!(
        decode_upload_voice_for_trans(&last).unwrap(),
        UploadVoiceTransReply {
            next_start_pos: Some(0),
            next_len: Some(0),
        }
    );
}

#[test]
fn a_result_reply_holds_the_text_and_whether_it_is_final() {
    let reply = b"\x0a\x04\x08\x00\x12\x00\x12\x0b\x08\x01\x10\x01\x1a\x05hello\x1a\x02\x08\x02";
    let decoded = decode_get_voice_trans_res(reply).unwrap();
    assert_eq!(decoded.result.text, "hello");
    assert!(decoded.result.finished);
    assert_eq!(decoded.poll_interval_secs, 2);
    // No text yet.
    let waiting = decode_get_voice_trans_res(b"\x0a\x04\x08\x00\x12\x00").unwrap();
    assert_eq!(waiting.result, VoiceTransText::default());
    assert_eq!(waiting.poll_interval_secs, 1);
}

#[test]
fn a_refusal_keeps_the_service_code() {
    // Base response code -2, as for a SILK note declared as 24 kHz.
    let reply = b"\x0a\x0d\x08\xfe\xff\xff\xff\xff\xff\xff\xff\xff\x01\x12\x00";
    let error = decode_upload_voice_for_trans(reply).unwrap_err();
    let rejected = ServiceRejected::find(&error).unwrap();
    assert_eq!(rejected.service, Service::VoiceTranscription);
    assert_eq!(rejected.code, -2);
}

#[test]
fn a_reply_that_cannot_be_read_is_an_error_and_not_an_empty_text() {
    for bad in [
        // The text isn't UTF-8, or is a number; the end flag is a text.
        b"\x0a\x04\x08\x00\x12\x00\x12\x05\x10\x01\x1a\x01\xff".as_slice(),
        b"\x0a\x04\x08\x00\x12\x00\x12\x04\x10\x01\x18\x01",
        b"\x0a\x04\x08\x00\x12\x00\x12\x03\x12\x01a",
    ] {
        assert!(decode_get_voice_trans_res(bad).is_err(), "{bad:x?}");
    }
    // Spaces alone are no text.
    let blank = b"\x0a\x04\x08\x00\x12\x00\x12\x05\x10\x01\x1a\x01 ";
    let blank = decode_get_voice_trans_res(blank).unwrap().result;
    assert_eq!((blank.text.as_str(), blank.finished), ("", true));
    // More than 64 KiB: 70,000 bytes is the varint f0 a2 04.
    let mut long = b"\x0a\x04\x08\x00\x12\x00\x12\xf6\xa2\x04\x10\x01\x1a\xf0\xa2\x04".to_vec();
    long.extend([b'x'; 70_000]);
    let long = decode_get_voice_trans_res(&long).unwrap();
    assert_eq!(long.result.text.len(), 70_000);
    // An upload that starts at -1.
    let mut negative = b"\x0a\x04\x08\x00\x12\x00\x10\x01\x22\x0b\x10".to_vec();
    negative.extend(b"\xff\xff\xff\xff\xff\xff\xff\xff\xff\x01");
    assert!(decode_check_voice_trans(&negative).is_err());
}

#[test]
fn audio_without_speech_has_an_empty_final_text() {
    // The parts of WeChat's own replies for a silent note: base response code
    // -104 with the message it shows, then an empty result.
    let base = b"\x0a\x5e\x08\x98\xff\xff\xff\xff\xff\xff\xff\xff\x01\x12\x51\x0a\x4f\
        <e><Content><![CDATA[\xe6\x9c\xaa\xe8\xaf\x86\xe5\x88\xab\xe5\x88\xb0\xe6\x96\x87\
        \xe5\xad\x97]]></Content><ShowType>10</ShowType></e>";
    let polled = [base.as_slice(), b"\x12\x02\x08\x00\x1a\x02\x08\x02"].concat();
    let polled = decode_get_voice_trans_res(&polled).unwrap().result;
    assert_eq!((polled.text.as_str(), polled.finished), ("", true));
    let checked = [base.as_slice(), b"\x10\x03"].concat();
    let checked = decode_check_voice_trans(&checked).unwrap();
    assert_eq!(checked.result, polled);
    assert_eq!(checked.upload, None);
    // An upload has no such answer.
    assert!(decode_upload_voice_for_trans(base).is_err());
}
