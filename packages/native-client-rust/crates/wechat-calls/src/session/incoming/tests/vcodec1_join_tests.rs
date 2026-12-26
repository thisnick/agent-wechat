//! Regression tests for per-caller Vcodec1 decode tier (`Cap11` field 12) on
//! answered direct video calls, keeping `RingingAck`, dialed calls, and
//! conferences unchanged.
use super::*;
use crate::session::parameters::independent_video_parameters;
use std::collections::VecDeque;
use wechat_protocol::calls::voice_offer::VCODEC1_DECODE_TIER_640;

struct RecordingTransport {
    replies: std::cell::RefCell<VecDeque<(CallHostRoute, Vec<u8>)>>,
    sent: std::cell::RefCell<Vec<(CallHostRoute, Vec<u8>)>>,
}

impl RecordingTransport {
    fn new(items: Vec<(CallHostRoute, Vec<u8>)>) -> Self {
        Self {
            replies: std::cell::RefCell::new(items.into()),
            sent: std::cell::RefCell::new(Vec::new()),
        }
    }

    fn take_sent(&self) -> Vec<(CallHostRoute, Vec<u8>)> {
        std::mem::take(&mut *self.sent.borrow_mut())
    }
}

impl PersonalTransport for RecordingTransport {
    fn call_rpc(
        &self,
        _state: &mut AccountState,
        route: CallHostRoute,
        request: &[u8],
    ) -> Result<Vec<u8>> {
        self.sent.borrow_mut().push((route, request.to_vec()));
        let (expected, reply) = self
            .replies
            .borrow_mut()
            .pop_front()
            .expect("unexpected host call");
        assert_eq!(route, expected);
        Ok(reply)
    }
}

fn video_invite_note() -> InviteNotification {
    InviteNotification::decode(
        &p::message(&[
            p::uint(1, 7),
            p::uint(2, 9),
            p::uint(3, 0),
            p::uint(4, 1),
            p::bytes(5, b"peer"),
            p::bytes(6, b"own"),
            p::bytes(7, b"peer"),
            p::bytes(8, b"own"),
            p::bytes(9, b"own"),
            p::bytes(9, b"peer"),
            p::bytes(10, b"wechat"),
            p::bytes(11, b"voip-2p"),
            p::uint(12, 1),
            p::bytes(13, b"owner-group"),
        ])
        .unwrap(),
    )
    .unwrap()
}

fn member_with_device_type(name: &str, id: u64, status: u64, device_type: Option<u32>) -> Vec<u8> {
    let mut parts = vec![
        p::bytes(1, name.as_bytes()),
        p::uint(2, id),
        p::uint(3, status),
        p::bytes(7, name.as_bytes()),
    ];
    if let Some(device_type) = device_type {
        parts.push(p::uint(5, u64::from(device_type)));
    }
    p::message(&parts).unwrap()
}

fn ack_reply_with_peer_device_type(sequence: u32, peer_device_type: Option<u32>) -> Vec<u8> {
    let memlist = if sequence == 0 {
        p::message(&[p::uint(1, 0)]).unwrap()
    } else {
        p::message(&[
            p::uint(1, u64::from(sequence)),
            p::bytes(2, &member_with_device_type("own", 0, 3, Some(0))),
            p::bytes(2, &member_with_device_type("peer", 1, 1, peer_device_type)),
        ])
        .unwrap()
    };
    host_reply(&p::bytes(
        1,
        &p::message(&[
            p::uint(1, 7),
            p::uint(2, 9),
            p::uint(3, 0),
            p::uint(4, 99),
            p::bytes(5, b"ack-cursor"),
            p::bytes(6, &memlist),
            p::bytes(7, &p::uint(14, 0)),
        ])
        .unwrap(),
    ))
}

fn livesync_roster_with_peer_device_type(sequence: u32, peer_device_type: Option<u32>) -> Vec<u8> {
    let roster_update = p::message(&[
        p::uint(1, 7),
        p::uint(2, 9),
        p::uint(3, u64::from(sequence)),
        p::bytes(4, &member_with_device_type("own", 0, 3, Some(0))),
        p::bytes(4, &member_with_device_type("peer", 1, 1, peer_device_type)),
    ])
    .unwrap();
    let item = |kind, body: &[u8]| p::message(&[p::uint(1, kind), p::bytes(2, body)]).unwrap();
    let notify = p::message(&[
        p::uint(3, 7),
        p::uint(4, 9),
        p::bytes(5, &item(10, &roster_update)),
    ])
    .unwrap();
    let msg = p::message(&[p::uint(1, 10002), p::bytes(2, &notify)]).unwrap();
    host_reply(&p::message(&[p::bytes(1, &item(1, &msg)), p::bytes(2, b"c1")]).unwrap())
}

fn join_reply(video: bool, member_sequence: u32) -> Vec<u8> {
    let (engine, channel) = capabilities_for_codec(17);
    let cap = p::message(&[
        p::uint(1, 1),
        p::bytes(
            2,
            &p::message(&[p::bytes(1, &engine), p::bytes(2, &channel)]).unwrap(),
        ),
    ])
    .unwrap();
    let address = p::message(&[p::bytes(1, b"127.0.0.1"), p::uint(2, 6000)]).unwrap();
    let strategy = p::message(&[
        p::bytes(10, &[7; 32]),
        p::bytes(13, &cap),
        p::uint(14, 0),
        p::bytes(
            15,
            &p::message(&[p::uint(1, 1), p::bytes(4, &address)]).unwrap(),
        ),
    ])
    .unwrap();
    let members = p::message(&[
        p::uint(1, u64::from(member_sequence)),
        p::bytes(2, &member_with_device_type("own", 0, 1, Some(5))),
        p::bytes(2, &member_with_device_type("peer", 1, 1, Some(1))),
    ])
    .unwrap();
    let av_list = av_status(2, if video { 3 } else { 1 });
    wrapped_reply(
        3361,
        &p::message(&[
            p::uint(1, 7),
            p::uint(2, 9),
            p::uint(3, 0),
            p::bytes(4, &strategy),
            p::uint(8, if video { 1 } else { 2 }),
            p::bytes(9, &av_list),
            p::uint(11, 99),
            p::bytes(12, b"joined-cursor"),
            p::bytes(13, &members),
        ])
        .unwrap(),
    )
}

fn common_body(raw: &[u8]) -> Vec<p::Field> {
    let req = CommonRequest::decode(raw).unwrap();
    fields(req.body.as_deref().expect("host request body")).unwrap()
}

fn ack_engine_fields(ack_request: &[u8]) -> Vec<p::Field> {
    let outer = common_body(ack_request);
    let inner = fields(data(&outer, 1).unwrap()).unwrap();
    let caps = fields(data(&inner, 12).unwrap()).unwrap();
    fields(data(&caps, 1).unwrap()).unwrap()
}

fn join_engine_fields(transfer_request: &[u8]) -> Vec<p::Field> {
    let outer = common_body(transfer_request);
    let frame = app_frame::TaskFrame::decode(data(&outer, 5).unwrap(), 3361).unwrap();
    let clear = app_frame::lz4_decode(&frame.payload, 64 * 1024).unwrap();
    let cloud = fields(&clear).unwrap();
    let inner = fields(data(&cloud, 2).unwrap()).unwrap();
    let caps = fields(data(&inner, 4).unwrap()).unwrap();
    fields(data(&caps, 1).unwrap()).unwrap()
}

fn invite_engine_fields(invite_request: &[u8]) -> Vec<p::Field> {
    let outer = common_body(invite_request);
    let client = fields(data(&outer, 4).unwrap()).unwrap();
    let caps = fields(data(&client, 5).unwrap()).unwrap();
    fields(data(&caps, 1).unwrap()).unwrap()
}

fn run_answered_hd_video_call(
    ack_sequence: u32,
    ack_peer_device_type: Option<u32>,
    ringing_sync_device_type: Option<Option<u32>>,
    camera_enabled: bool,
) -> (Vec<p::Field>, Vec<p::Field>) {
    let mut replies = vec![
        (CallHostRoute::AppAuth, auth_reply()),
        (
            CallHostRoute::RingingAck,
            ack_reply_with_peer_device_type(ack_sequence, ack_peer_device_type),
        ),
    ];
    if let Some(sync_dev) = ringing_sync_device_type {
        replies.push((
            CallHostRoute::LiveSync,
            livesync_roster_with_peer_device_type(ack_sequence.saturating_add(1), sync_dev),
        ));
    }
    let join_sequence = ack_sequence.saturating_add(if ringing_sync_device_type.is_some() {
        2
    } else {
        1
    });
    replies.push((CallHostRoute::Transfer, join_reply(true, join_sequence)));
    let wire = RecordingTransport::new(replies);
    let mut st = state();
    let mut params = independent_video_parameters(false).unwrap();
    let offer = wechat_protocol::calls::voice_offer::VoiceOffer::from_owned_random_video_hd(
        0x0102_0300,
        [9; 32],
        Default::default(),
    )
    .unwrap();
    params.apply_offer(&offer);
    let mut session = NativeIncomingSession::authenticate(
        &wire,
        &mut st,
        authority(),
        1,
        [9; 32],
        params,
        &video_invite_note(),
        "peer",
    )
    .unwrap();
    session
        .ringing_ack(&wire, &mut st, authority(), tasks(1))
        .unwrap();
    if ringing_sync_device_type.is_some() {
        session.poll(&wire, &mut st, authority(), tasks(2)).unwrap();
    }
    session
        .accept_with_camera(&wire, &mut st, authority(), camera_enabled, tasks(3))
        .unwrap();
    assert_eq!(session.phase(), IncomingPhase::Joined);

    let sent = wire.take_sent();
    let ack_body = sent
        .iter()
        .find(|(route, _)| *route == CallHostRoute::RingingAck)
        .map(|(_, body)| body.as_slice())
        .expect("RingingAck submitted");
    let join_body = sent
        .iter()
        .find(|(route, _)| *route == CallHostRoute::Transfer)
        .map(|(_, body)| body.as_slice())
        .expect("Join submitted");
    (ack_engine_fields(ack_body), join_engine_fields(join_body))
}

#[test]
fn roster_member_parses_device_type_from_hand_encoded_wire_bytes() {
    // Hand-encoded ConfMember wire bytes matching the official protobuf descriptor
    // (fields 1=openid, 2=memberid, 3=user_status, 5=device_type, 7=username) and
    // the wire shape observed on live AckResp rosters, using synthetic identities
    // rather than output from our own encoder.
    const RAW_IPAD_PEER: &[u8] = &[
        0x0a, 0x04, b'p', b'e', b'e', b'r', // f1 openid="peer"
        0x10, 0x00, // f2 memberid=0
        0x18, 0x01, // f3 user_status=1
        0x28, 0x01, // f5 device_type=1 (iOS/iPadOS)
        0x3a, 0x04, b'p', b'e', b'e', b'r', // f7 username="peer"
    ];
    const RAW_OWN_UNSET: &[u8] = &[
        0x0a, 0x03, b'o', b'w', b'n', // f1 openid="own"
        0x10, 0x01, // f2 memberid=1
        0x18, 0x03, // f3 user_status=3
        0x28, 0x00, // f5 device_type=0 (unset before Join)
        0x3a, 0x03, b'o', b'w', b'n', // f7 username="own"
    ];
    let parsed = parse_roster_entries(vec![RAW_IPAD_PEER, RAW_OWN_UNSET], "own", "peer").unwrap();
    assert_eq!(parsed["peer"].device_type, Some(MemberDeviceType::Ios));
    assert_eq!(parsed["own"].device_type, None);

    for (wire, expected) in [
        (0, None),
        (1, Some(MemberDeviceType::Ios)),
        (2, Some(MemberDeviceType::Android)),
        (3, Some(MemberDeviceType::Unknown(3))),
        (4, Some(MemberDeviceType::Macos)),
        (5, Some(MemberDeviceType::Linux)),
        (99, Some(MemberDeviceType::Unknown(99))),
    ] {
        let raw = member_with_device_type("peer", 0, 1, Some(wire));
        let parsed = parse_roster_entries(vec![&raw], "own", "peer").unwrap();
        assert_eq!(parsed["peer"].device_type, expected);
    }

    let omitted = member_with_device_type("peer", 0, 1, None);
    assert_eq!(
        parse_roster_entries(vec![&omitted], "own", "peer").unwrap()["peer"].device_type,
        None
    );

    // Duplicate field 5, wrong wire type, or out-of-range u32 varint on field 5 fails closed.
    let mut dup_f5 = member_with_device_type("peer", 0, 1, Some(1));
    dup_f5.extend(p::uint(5, 2));
    assert!(parse_roster_entries(vec![&dup_f5], "own", "peer").is_err());
    let mut bad_type = member("peer", 0, 1);
    bad_type.extend(p::bytes(5, &[1]));
    assert!(parse_roster_entries(vec![&bad_type], "own", "peer").is_err());
    let mut overflow = member("peer", 0, 1);
    overflow.extend(p::uint(5, u64::from(u32::MAX) + 1));
    assert!(parse_roster_entries(vec![&overflow], "own", "peer").is_err());
}

#[test]
fn answered_direct_video_keeps_f12_zero_for_ios_and_sets_8_for_android_desktop_unknown_missing() {
    // iPadOS / iOS caller (device_type = 1): both Ack and Join keep f12 = 0.
    let (ack, join) = run_answered_hd_video_call(1, Some(1), None, true);
    assert_eq!(p::scalar(&ack, 12).unwrap(), 0);
    assert_eq!(p::scalar(&join, 12).unwrap(), 0);

    // Android (2), macOS (4), Linux (5), unknown (3, 99), unset (0), omitted, and
    // empty AckResp memlist (seq = 0): Ack stays 0, Join sends 8 with HD fields intact.
    for (seq, dev, camera_enabled) in [
        (1, Some(2), true),
        (1, Some(2), false),
        (1, Some(4), true),
        (1, Some(5), true),
        (1, Some(3), true),
        (1, Some(99), true),
        (1, Some(0), true),
        (1, None, true),
        (0, None, true),
    ] {
        let (ack, join) = run_answered_hd_video_call(seq, dev, None, camera_enabled);
        assert_eq!(
            p::scalar(&ack, 12).unwrap(),
            0,
            "ack for seq={seq} dev={dev:?} cam={camera_enabled}"
        );
        assert_eq!(
            p::scalar(&join, 12).unwrap(),
            u64::from(VCODEC1_DECODE_TIER_640),
            "join for seq={seq} dev={dev:?} cam={camera_enabled}"
        );
        // All other HD direct fields stay intact.
        assert_eq!(p::scalar(&join, 2).unwrap(), 0x3fdd);
        assert_eq!(p::scalar(&join, 3).unwrap(), 0x7f);
        assert_eq!(p::scalar(&join, 9).unwrap(), 120);
        assert_eq!(p::scalar(&join, 14).unwrap(), 10);
        assert_eq!(p::scalar(&join, 24).unwrap(), 12);
        assert_eq!(p::scalar(&join, 42).unwrap(), 70);
    }

    // Ringing LiveSync roster update arriving before Join also informs the choice.
    let (ack, join) = run_answered_hd_video_call(0, None, Some(Some(1)), true);
    assert_eq!(p::scalar(&ack, 12).unwrap(), 0);
    assert_eq!(p::scalar(&join, 12).unwrap(), 0);

    // A ringing LiveSync roster update omitting field 5 preserves an iOS device_type
    // already reported in AckResp.
    let (ack, join) = run_answered_hd_video_call(1, Some(1), Some(None), true);
    assert_eq!(p::scalar(&ack, 12).unwrap(), 0);
    assert_eq!(p::scalar(&join, 12).unwrap(), 0);
}

#[test]
fn invalid_join_engine_capability_fails_before_spending_join() {
    let wire = RecordingTransport::new(vec![
        (CallHostRoute::AppAuth, auth_reply()),
        (
            CallHostRoute::RingingAck,
            ack_reply_with_peer_device_type(1, Some(2)),
        ),
    ]);
    let mut st = state();
    let mut params = independent_video_parameters(false).unwrap();
    // Malformed protobuf (truncated varint) passes VoiceParameters length check,
    // so Join preparation must fail before reserving tasks or marking Uncertain.
    params.engine_capability = vec![0x80];
    let mut session = NativeIncomingSession::authenticate(
        &wire,
        &mut st,
        authority(),
        1,
        [9; 32],
        params,
        &video_invite_note(),
        "peer",
    )
    .unwrap();
    session
        .ringing_ack(&wire, &mut st, authority(), tasks(1))
        .unwrap();
    assert!(session
        .accept_with_camera(&wire, &mut st, authority(), true, tasks(2))
        .is_err());
    assert_eq!(session.phase(), IncomingPhase::Acknowledged);
}

#[test]
fn answered_voice_dialed_direct_video_and_conference_offers_stay_unchanged() {
    // Answered direct voice call: untouched (f12 = 0 in both Ack and Join).
    let voice_wire = RecordingTransport::new(vec![
        (CallHostRoute::AppAuth, auth_reply()),
        (
            CallHostRoute::RingingAck,
            ack_reply_with_peer_device_type(1, Some(2)),
        ),
        (CallHostRoute::Transfer, join_reply(false, 2)),
    ]);
    let mut voice_st = state();
    let mut voice_session = NativeIncomingSession::authenticate(
        &voice_wire,
        &mut voice_st,
        authority(),
        1,
        [9; 32],
        parameters(),
        &notification(),
        "peer",
    )
    .unwrap();
    voice_session
        .ringing_ack(&voice_wire, &mut voice_st, authority(), tasks(1))
        .unwrap();
    voice_session
        .accept(&voice_wire, &mut voice_st, authority(), tasks(2))
        .unwrap();
    let voice_sent = voice_wire.take_sent();
    let voice_ack = voice_sent
        .iter()
        .find(|(r, _)| *r == CallHostRoute::RingingAck)
        .unwrap();
    let voice_join = voice_sent
        .iter()
        .find(|(r, _)| *r == CallHostRoute::Transfer)
        .unwrap();
    assert_eq!(p::scalar(&ack_engine_fields(&voice_ack.1), 12).unwrap(), 0);
    assert_eq!(
        p::scalar(&join_engine_fields(&voice_join.1), 12).unwrap(),
        0
    );

    // Dialed direct HD video call: Invite keeps f12 = 0.
    let (engine, channel) = capabilities_for_codec(17);
    let cap = p::message(&[
        p::uint(1, 1),
        p::bytes(
            2,
            &p::message(&[p::bytes(1, &engine), p::bytes(2, &channel)]).unwrap(),
        ),
    ])
    .unwrap();
    let address = p::message(&[p::bytes(1, b"127.0.0.1"), p::uint(2, 6000)]).unwrap();
    let strategy = p::message(&[
        p::bytes(10, &[7; 32]),
        p::bytes(13, &cap),
        p::uint(14, 0),
        p::bytes(
            15,
            &p::message(&[p::uint(1, 1), p::bytes(4, &address)]).unwrap(),
        ),
    ])
    .unwrap();
    let roster = p::message(&[
        p::uint(1, 1),
        p::bytes(2, &member_with_device_type("own", 0, 1, Some(5))),
        p::bytes(2, &member_with_device_type("peer", 1, 2, Some(2))),
    ])
    .unwrap();
    let client = p::message(&[
        p::bytes(1, &strategy),
        p::bytes(2, &roster),
        p::bytes(3, &av_status(1, 0)),
        p::uint(5, 99),
        p::bytes(6, b"c0"),
    ])
    .unwrap();
    let invite_reply = host_reply(
        &p::message(&[
            p::uint(1, 7),
            p::uint(2, 9),
            p::uint(3, 0),
            p::bytes(4, b"group"),
            p::bytes(5, &client),
        ])
        .unwrap(),
    );
    let dial_wire = RecordingTransport::new(vec![
        (CallHostRoute::AppAuth, auth_reply()),
        (CallHostRoute::Invite, invite_reply),
    ]);
    let mut dial_st = state();
    let mut dial_params = independent_video_parameters(false).unwrap();
    let dial_offer = wechat_protocol::calls::voice_offer::VoiceOffer::from_owned_random_video_hd(
        0x0102_0300,
        [9; 32],
        Default::default(),
    )
    .unwrap();
    dial_params.apply_offer(&dial_offer);
    let mut dial_session = NativePersonalSession::authenticate(
        &dial_wire,
        &mut dial_st,
        authority(),
        1,
        [9; 32],
        dial_params,
    )
    .unwrap();
    dial_session
        .invite_with_mode(
            &dial_wire,
            &mut dial_st,
            authority(),
            "peer",
            personal::CallMediaMode::Video {
                camera_enabled: true,
            },
            123,
            tasks(1),
        )
        .unwrap();
    let dial_sent = dial_wire.take_sent();
    let invite_req = dial_sent
        .iter()
        .find(|(r, _)| *r == CallHostRoute::Invite)
        .unwrap();
    let invite_fields = invite_engine_fields(&invite_req.1);
    assert_eq!(p::scalar(&invite_fields, 12).unwrap(), 0);
    assert_eq!(p::scalar(&invite_fields, 2).unwrap(), 0x3fdd);

    // Conference video parameters: unchanged SD offer with f12 = 8, video_length = 640.
    let conf_params = independent_video_parameters(true).unwrap();
    let conf_fields = fields(&conf_params.engine_capability).unwrap();
    assert_eq!(
        p::scalar(&conf_fields, 12).unwrap(),
        u64::from(VCODEC1_DECODE_TIER_640)
    );
    assert_eq!(p::scalar(&conf_fields, 2).unwrap(), 0x3f9d);
    assert_eq!(conf_params.video_length, 640);
}
