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
fn check_voice_trans_encodes_silk_amr_and_scene_defaults() {
    let state = synthetic_state();
    let req = encode_check_voice_trans(
        &state,
        &VoiceTransInput {
            voice_id: "voice-123",
            msg_id: 7,
            new_msg_id: 999,
            from_user: "synthetic_a",
            to_user: "synthetic_b",
            scene: 0,
            sample_rate: 24000,
            encoded_bytes: Some(&[1, 2, 3, 4]),
        },
    )
    .unwrap();
    let f = p::decode(&req).unwrap();
    assert_eq!(opt_str(&f, 2).as_deref(), Some("voice-123"));
    assert_eq!(opt_u32(&f, 3), Some(4));
    assert_eq!(opt_i32(&f, 7), Some(1));
    let attr = p::decode(opt_bytes(&f, 5).unwrap()).unwrap();
    assert_eq!(opt_u32(&attr, 1), Some(6));
    assert_eq!(opt_u32(&attr, 2), Some(6));
    assert_eq!(opt_u32(&attr, 3), Some(24000));

    let amr_req = encode_check_voice_trans(
        &state,
        &VoiceTransInput {
            voice_id: "voice-amr",
            msg_id: 1,
            new_msg_id: 2,
            from_user: "synthetic_a",
            to_user: "123@chatroom",
            scene: 2,
            sample_rate: 16000,
            encoded_bytes: Some(b"#!AMR\n123"),
        },
    )
    .unwrap();
    let af = p::decode(&amr_req).unwrap();
    assert_eq!(opt_i32(&af, 7), Some(2));
    let amr_attr = p::decode(opt_bytes(&af, 5).unwrap()).unwrap();
    assert_eq!(opt_u32(&amr_attr, 1), Some(5));
    assert_eq!(opt_u32(&amr_attr, 2), Some(5));
    assert_eq!(opt_u32(&amr_attr, 3), Some(8000));
}

#[test]
fn voice_trans_upload_poll_and_rejection_roundtrip() {
    let state = synthetic_state();
    let input = VoiceTransInput {
        voice_id: "voice-123",
        msg_id: 7,
        new_msg_id: 999,
        from_user: "synthetic_a",
        to_user: "synthetic_b",
        scene: 1,
        sample_rate: 16000,
        encoded_bytes: Some(&[9; 16]),
    };
    let upload = encode_upload_voice_for_trans(&state, &input, 16, 0, &[9; 8]).unwrap();
    let uf = p::decode(&upload).unwrap();
    let ctx = p::decode(opt_bytes(&uf, 4).unwrap()).unwrap();
    assert_eq!(opt_u32(&ctx, 1), Some(16));
    assert_eq!(opt_u32(&ctx, 2), Some(0));
    assert_eq!(opt_u32(&ctx, 3), Some(8));

    let base_ok = p::message(&[p::int32(1, 0)]).unwrap();
    let up_ctx = p::message(&[p::uint(1, 16), p::uint(2, 8), p::uint(3, 8)]).unwrap();
    let up_resp = p::message(&[p::bytes(1, &base_ok), p::bytes(2, &up_ctx)]).unwrap();
    assert_eq!(
        decode_upload_voice_for_trans(&up_resp)
            .unwrap()
            .next_start_pos,
        Some(8)
    );

    let poll_req = encode_get_voice_trans_res(&state, "voice-123").unwrap();
    assert_eq!(
        opt_str(&p::decode(&poll_req).unwrap(), 2).as_deref(),
        Some("voice-123")
    );

    let trans_res =
        p::message(&[p::uint(1, 1), p::uint(2, 1), p::bytes(3, b"hello world")]).unwrap();
    let query_interval = p::message(&[p::uint(1, 99)]).unwrap();
    let check_resp = p::message(&[
        p::bytes(1, &base_ok),
        p::uint(2, 0),
        p::bytes(3, &trans_res),
        p::bytes(5, &query_interval),
    ])
    .unwrap();
    let decoded = decode_check_voice_trans(&check_resp).unwrap();
    assert_eq!(decoded.text, "hello world");
    assert_eq!(decoded.end_flag, 1);
    assert_eq!(decoded.poll_interval_secs, 5);

    let poll_resp = p::message(&[
        p::bytes(1, &base_ok),
        p::bytes(2, &trans_res),
        p::bytes(3, &query_interval),
    ])
    .unwrap();
    let poll = decode_get_voice_trans_res(&poll_resp).unwrap();
    assert_eq!(poll.text, "hello world");
    assert_eq!(poll.end_flag, 1);
    assert_eq!(poll.poll_interval_secs, 5);

    let rejected = p::message(&[p::bytes(1, &p::message(&[p::int32(1, -10)]).unwrap())]).unwrap();
    let err = decode_check_voice_trans(&rejected).unwrap_err();
    assert_eq!(
        ServiceRejected::find(&err).unwrap().service,
        Service::VoiceTranscription
    );
    assert_eq!(ServiceRejected::find(&err).unwrap().code, -10);
    assert!(encode_get_voice_trans_res(&state, "").is_err());
    assert!(encode_upload_voice_for_trans(&state, &input, 1, 0, &[]).is_err());
}
