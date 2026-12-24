//! Tests for direct voice and video calls whose peer (or local participant) is
//! muted / camera-off at `Join` or mid-call, including AV snapshots that omit
//! muted members from repeated field 4.
use super::*;

/// Hand-assembled protobuf wire bytes for `Join` tag 9 / `LiveSync` item 12
/// (`seq = 3`) carrying only `member_id = 0` (`status = 1`) and omitting the
/// muted peer (`member_id = 1`), not produced by our own encoder.
const WIRE_AV_OWN_0_ONLY_SEQ3: &[u8] = &[0x18, 0x03, 0x22, 0x02, 0x10, 0x01];

/// Hand-assembled protobuf wire bytes (`seq = 3`) carrying both `member_id = 0`
/// (`status = 1`) and `member_id = 1` (`status = 0`, proto3-omitted), not
/// produced by our own encoder.
const WIRE_AV_OWN_0_PEER_1_MUTED_SEQ3: &[u8] =
    &[0x18, 0x03, 0x22, 0x02, 0x10, 0x01, 0x22, 0x02, 0x08, 0x01];

/// Hand-assembled protobuf wire bytes (`seq = 3`) with an empty member list
/// (both participants muted / camera off), not produced by our own encoder.
const WIRE_AV_BOTH_OMITTED_SEQ3: &[u8] = &[0x18, 0x03];

/// Hand-assembled protobuf wire bytes (`seq = 5`) for an incoming video call
/// carrying only `member_id = 0` (`status = 3`: mic + camera on) and omitting
/// the peer whose mic and camera are both off (`status = 0`).
const WIRE_AV_VIDEO_OWN_0_ONLY_SEQ5: &[u8] = &[0x18, 0x05, 0x22, 0x02, 0x10, 0x03];

fn join_reply_with_av(video: bool, av_bytes: &[u8]) -> Vec<u8> {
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
        p::uint(1, 2),
        p::bytes(2, &member("own", 0, 1)),
        p::bytes(2, &member("peer", 1, 1)),
    ])
    .unwrap();
    wrapped_reply(
        3361,
        &p::message(&[
            p::uint(1, 7),
            p::uint(2, 9),
            p::uint(3, 0),
            p::bytes(4, &strategy),
            p::uint(8, if video { 1 } else { 2 }),
            p::bytes(9, av_bytes),
            p::uint(11, 99),
            p::bytes(12, b"joined-cursor"),
            p::bytes(13, &members),
        ])
        .unwrap(),
    )
}

fn av_sync(av_bytes: &[u8], cursor: &[u8]) -> Vec<u8> {
    let item = |kind, body: &[u8]| p::message(&[p::uint(1, kind), p::bytes(2, body)]).unwrap();
    let notify = p::message(&[
        p::uint(3, 7),
        p::uint(4, 9),
        p::bytes(5, &item(12, av_bytes)),
    ])
    .unwrap();
    let msg = p::message(&[p::uint(1, 10002), p::bytes(2, &notify)]).unwrap();
    host_reply(&p::message(&[p::bytes(1, &item(1, &msg)), p::bytes(2, cursor)]).unwrap())
}

fn av_bytes_for(sequence: u32, entries: &[(u16, u32, Option<&[u8]>)]) -> Vec<u8> {
    let mut fields = vec![p::uint(3, u64::from(sequence))];
    for &(member_id, status, info) in entries {
        let mut entry = vec![
            p::uint(1, u64::from(member_id)),
            p::uint(2, u64::from(status)),
        ];
        if let Some(info) = info {
            entry.push(p::bytes(3, info));
        }
        fields.push(p::bytes(4, &p::message(&entry).unwrap()));
    }
    p::message(&fields).unwrap()
}

fn video_transport(items: Vec<(CallHostRoute, Vec<u8>)>) -> FakeVideoTransport {
    FakeVideoTransport(std::cell::RefCell::new(items.into()))
}

fn video_session(wire: &FakeVideoTransport, st: &mut AccountState) -> NativeIncomingSession {
    let mut params = parameters();
    params.apply_offer(
        &wechat_protocol::calls::voice_offer::VoiceOffer::from_owned_random_video(
            0x0102_0300,
            [9; 32],
            Default::default(),
        )
        .unwrap(),
    );
    let invite = p::message(&[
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
    .unwrap();
    let note = InviteNotification::decode(&invite).unwrap();
    assert_eq!(note.room_type, Some(1));
    NativeIncomingSession::authenticate(wire, st, authority(), 1, [9; 32], params, &note, "peer")
        .unwrap()
}

#[test]
fn incoming_voice_join_with_muted_caller_is_media_ready_and_tracks_mid_call_toggles() {
    let cases: &[(&str, Vec<u8>)] = &[
        ("peer_omitted", WIRE_AV_OWN_0_ONLY_SEQ3.to_vec()),
        (
            "peer_explicit_zero",
            WIRE_AV_OWN_0_PEER_1_MUTED_SEQ3.to_vec(),
        ),
        ("both_omitted", WIRE_AV_BOTH_OMITTED_SEQ3.to_vec()),
        (
            "peer_muted_with_mic_metadata",
            av_bytes_for(3, &[(0, 1, Some(b"mic-meta")), (1, 0, Some(b"peer-meta"))]),
        ),
    ];

    for (label, join_av) in cases {
        let unmute_sync = av_sync(&av_bytes_for(4, &[(0, 1, None), (1, 1, None)]), b"c4");
        let remute_omit_sync = av_sync(&av_bytes_for(5, &[(0, 1, None)]), b"c5");
        let wire = transport(vec![
            (CallHostRoute::AppAuth, auth_reply()),
            (CallHostRoute::RingingAck, ack_reply()),
            (CallHostRoute::Transfer, join_reply_with_av(false, join_av)),
            (CallHostRoute::LiveSync, unmute_sync),
            (CallHostRoute::LiveSync, remute_omit_sync),
        ]);
        let mut st = state();
        let mut s = session(&wire, &mut st);
        s.ringing_ack(&wire, &mut st, authority(), tasks(1))
            .unwrap();
        s.accept(&wire, &mut st, authority(), tasks(2)).unwrap();
        assert!(
            s.media_ready(&st, authority()).unwrap(),
            "{label}: voice call with muted caller must be media-ready at Join"
        );
        assert_eq!(s.peer_microphone_muted(), Some(true), "{label}");
        s.take_media(&st, authority(), 0, 0)
            .expect("take_media must succeed with muted caller");

        // Peer unmutes mid-call.
        assert_eq!(
            s.poll(&wire, &mut st, authority(), tasks(3)).unwrap(),
            SyncProgress::MediaReady,
            "{label}: unmute poll"
        );
        assert_eq!(s.peer_microphone_muted(), Some(false), "{label}");

        // Peer mutes again and the server omits the muted peer from the replacement list.
        assert_eq!(
            s.poll(&wire, &mut st, authority(), tasks(4)).unwrap(),
            SyncProgress::MediaReady,
            "{label}: mid-call mute omitting peer must not fail"
        );
        assert_eq!(s.peer_microphone_muted(), Some(true), "{label}");
    }
}

#[test]
fn incoming_video_join_with_muted_or_omitted_caller_is_media_ready_and_tracks_camera() {
    let cases: &[(&str, Vec<u8>, bool, bool)] = &[
        // (label, join_av, expected_peer_muted, expected_peer_camera_enabled)
        (
            "peer_omitted_mic_and_cam_off",
            WIRE_AV_VIDEO_OWN_0_ONLY_SEQ5.to_vec(),
            true,
            false,
        ),
        (
            "peer_muted_cam_on",
            av_bytes_for(5, &[(0, 3, None), (1, 2, None)]),
            true,
            true,
        ),
        (
            "both_omitted",
            WIRE_AV_BOTH_OMITTED_SEQ3.to_vec(),
            true,
            false,
        ),
    ];

    for (label, join_av, expect_muted, expect_cam) in cases {
        let all_on = av_sync(&av_bytes_for(6, &[(0, 3, None), (1, 3, None)]), b"c6");
        let peer_off_omitted = av_sync(&av_bytes_for(7, &[(0, 3, None)]), b"c7");
        let wire = video_transport(vec![
            (CallHostRoute::AppAuth, auth_reply()),
            (CallHostRoute::RingingAck, ack_reply()),
            (CallHostRoute::Transfer, join_reply_with_av(true, join_av)),
            (CallHostRoute::LiveSync, all_on),
            (CallHostRoute::LiveSync, peer_off_omitted),
        ]);
        let mut st = state();
        let mut s = video_session(&wire, &mut st);
        s.ringing_ack(&wire, &mut st, authority(), tasks(1))
            .unwrap();
        s.accept_with_camera(&wire, &mut st, authority(), true, tasks(2))
            .unwrap();
        assert!(
            s.media_ready(&st, authority()).unwrap(),
            "{label}: video call must be media-ready at Join"
        );
        assert_eq!(s.peer_microphone_muted(), Some(*expect_muted), "{label}");
        assert_eq!(s.peer_camera_enabled(), Some(*expect_cam), "{label}");
        s.take_media(&st, authority(), 0, 0).unwrap();

        // Peer turns mic + camera on.
        assert_eq!(
            s.poll(&wire, &mut st, authority(), tasks(3)).unwrap(),
            SyncProgress::MediaReady
        );
        assert_eq!(s.peer_microphone_muted(), Some(false), "{label}");
        assert_eq!(s.peer_camera_enabled(), Some(true), "{label}");

        // Peer turns mic + camera off and server omits peer from the replacement list.
        assert_eq!(
            s.poll(&wire, &mut st, authority(), tasks(4)).unwrap(),
            SyncProgress::MediaReady
        );
        assert_eq!(s.peer_microphone_muted(), Some(true), "{label}");
        assert_eq!(s.peer_camera_enabled(), Some(false), "{label}");
    }
}

#[test]
fn unsupported_av_status_bits_remain_rejected_on_voice_and_video() {
    // Voice call with video bit (status = 2) stays not media-ready at Join.
    let wire = transport(vec![
        (CallHostRoute::AppAuth, auth_reply()),
        (CallHostRoute::RingingAck, ack_reply()),
        (
            CallHostRoute::Transfer,
            join_reply_with_av(false, &av_bytes_for(2, &[(0, 1, None), (1, 2, None)])),
        ),
    ]);
    let mut st = state();
    let mut s = session(&wire, &mut st);
    s.ringing_ack(&wire, &mut st, authority(), tasks(1))
        .unwrap();
    s.accept(&wire, &mut st, authority(), tasks(2)).unwrap();
    assert!(!s.media_ready(&st, authority()).unwrap());

    // Voice call post-start update with video bit (status = 2) still fails.
    let wire = transport(vec![
        (CallHostRoute::AppAuth, auth_reply()),
        (CallHostRoute::RingingAck, ack_reply()),
        (
            CallHostRoute::Transfer,
            join_reply_with_av(false, WIRE_AV_OWN_0_ONLY_SEQ3),
        ),
        (
            CallHostRoute::LiveSync,
            av_sync(&av_bytes_for(4, &[(0, 1, None), (1, 2, None)]), b"c4"),
        ),
    ]);
    let mut st = state();
    let mut s = session(&wire, &mut st);
    s.ringing_ack(&wire, &mut st, authority(), tasks(1))
        .unwrap();
    s.accept(&wire, &mut st, authority(), tasks(2)).unwrap();
    s.take_media(&st, authority(), 0, 0).unwrap();
    let err = s.poll(&wire, &mut st, authority(), tasks(3)).unwrap_err();
    assert!(
        err.to_string()
            .contains("Post-start call AV reconfiguration unsupported"),
        "{err:#}"
    );

    // Video call with sub-video bit (status = 4) stays not media-ready at Join.
    let wire = video_transport(vec![
        (CallHostRoute::AppAuth, auth_reply()),
        (CallHostRoute::RingingAck, ack_reply()),
        (
            CallHostRoute::Transfer,
            join_reply_with_av(true, &av_bytes_for(2, &[(0, 3, None), (1, 4, None)])),
        ),
    ]);
    let mut st = state();
    let mut s = video_session(&wire, &mut st);
    s.ringing_ack(&wire, &mut st, authority(), tasks(1))
        .unwrap();
    s.accept_with_camera(&wire, &mut st, authority(), true, tasks(2))
        .unwrap();
    assert!(!s.media_ready(&st, authority()).unwrap());

    // Video call post-start update with sub-video bit (status = 4) fails closed,
    // and av_update_allowed rejects a foreign member ID directly.
    let wire = video_transport(vec![
        (CallHostRoute::AppAuth, auth_reply()),
        (CallHostRoute::RingingAck, ack_reply()),
        (
            CallHostRoute::Transfer,
            join_reply_with_av(true, WIRE_AV_VIDEO_OWN_0_ONLY_SEQ5),
        ),
        (
            CallHostRoute::LiveSync,
            av_sync(&av_bytes_for(6, &[(0, 3, None), (1, 4, None)]), b"c6"),
        ),
    ]);
    let mut st = state();
    let mut s = video_session(&wire, &mut st);
    s.ringing_ack(&wire, &mut st, authority(), tasks(1))
        .unwrap();
    s.accept_with_camera(&wire, &mut st, authority(), true, tasks(2))
        .unwrap();
    s.take_media(&st, authority(), 0, 0).unwrap();
    let active = s.base.active.as_ref().unwrap();
    let mut foreign = BTreeMap::new();
    foreign.insert(9u16, (1u32, None));
    assert!(!av::av_update_allowed(active, &foreign, "own"));
    let err = s.poll(&wire, &mut st, authority(), tasks(3)).unwrap_err();
    assert!(
        err.to_string()
            .contains("Post-start call AV reconfiguration unsupported"),
        "{err:#}"
    );
}

#[test]
fn outgoing_voice_call_answered_by_muted_callee_reaches_media_ready() {
    let item = |kind, body: &[u8]| p::message(&[p::uint(1, kind), p::bytes(2, body)]).unwrap();
    let members = p::message(&[
        p::uint(1, 7),
        p::uint(2, 9),
        p::uint(3, 2),
        p::bytes(4, &member("own", 0, 1)),
        p::bytes(4, &member("peer", 1, 1)),
    ])
    .unwrap();
    let (engine, channel) = capabilities_for_codec(17);
    let cap = p::message(&[
        p::uint(1, 2),
        p::bytes(
            2,
            &p::message(&[p::bytes(1, &engine), p::bytes(2, &channel)]).unwrap(),
        ),
    ])
    .unwrap();
    // Callee joined muted, omitted from the AV replacement snapshot (seq 3).
    let notify = p::message(&[
        p::uint(3, 7),
        p::uint(4, 9),
        p::bytes(5, &item(10, &members)),
        p::bytes(5, &item(11, &cap)),
        p::bytes(5, &item(12, WIRE_AV_OWN_0_ONLY_SEQ3)),
    ])
    .unwrap();
    let msg = p::message(&[p::uint(1, 10002), p::bytes(2, &notify)]).unwrap();
    let joined_muted_sync =
        host_reply(&p::message(&[p::bytes(1, &item(1, &msg)), p::bytes(2, b"c2")]).unwrap());

    let (inv_eng, inv_ch) = capabilities_for_codec(0);
    let inv_cap = p::message(&[
        p::uint(1, 1),
        p::bytes(
            2,
            &p::message(&[p::bytes(1, &inv_eng), p::bytes(2, &inv_ch)]).unwrap(),
        ),
    ])
    .unwrap();
    let address = p::message(&[p::bytes(1, b"127.0.0.1"), p::uint(2, 6000)]).unwrap();
    let strategy = p::message(&[
        p::bytes(10, &[7; 32]),
        p::bytes(13, &inv_cap),
        p::uint(14, 0),
        p::bytes(
            15,
            &p::message(&[p::uint(1, 1), p::bytes(4, &address)]).unwrap(),
        ),
    ])
    .unwrap();
    let roster = p::message(&[
        p::uint(1, 1),
        p::bytes(2, &member("own", 0, 1)),
        p::bytes(2, &member("peer", 1, 2)),
    ])
    .unwrap();
    let client = p::message(&[
        p::bytes(1, &strategy),
        p::bytes(2, &roster),
        p::bytes(3, &av_bytes_for(1, &[(0, 1, None)])),
        p::uint(5, 99),
        p::bytes(6, b"c1"),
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

    let wire = transport(vec![
        (CallHostRoute::AppAuth, auth_reply()),
        (CallHostRoute::Invite, invite_reply),
        (CallHostRoute::LiveSync, joined_muted_sync),
        (
            CallHostRoute::LiveSync,
            av_sync(&av_bytes_for(4, &[(0, 1, None), (1, 1, None)]), b"c4"),
        ),
    ]);
    let mut st = state();
    let mut s =
        NativePersonalSession::authenticate(&wire, &mut st, authority(), 1, [9; 32], parameters())
            .unwrap();
    s.invite(&wire, &mut st, authority(), "peer", 123, tasks(1))
        .unwrap();
    assert!(!s.media_ready(&st, authority()).unwrap());
    assert_eq!(
        s.poll(&wire, &mut st, authority(), tasks(2)).unwrap(),
        SyncProgress::MediaReady
    );
    assert_eq!(s.peer_microphone_muted(), Some(true));
    s.take_media(&st, authority(), 0, 0).unwrap();

    // Callee unmutes mid-call.
    assert_eq!(
        s.poll(&wire, &mut st, authority(), tasks(3)).unwrap(),
        SyncProgress::MediaReady
    );
    assert_eq!(s.peer_microphone_muted(), Some(false));
}

#[test]
fn unmuted_caller_who_mutes_later_by_zero_or_omission_stays_connected() {
    // Voice call starts unmuted (both status=1), peer mutes with explicit status=0,
    // unmutes, then mutes again with peer omitted from field 4.
    let wire = transport(vec![
        (CallHostRoute::AppAuth, auth_reply()),
        (CallHostRoute::RingingAck, ack_reply()),
        (
            CallHostRoute::Transfer,
            join_reply_with_av(false, &av_bytes_for(1, &[(0, 1, None), (1, 1, None)])),
        ),
        (
            CallHostRoute::LiveSync,
            av_sync(&av_bytes_for(2, &[(0, 1, None), (1, 0, None)]), b"c2"),
        ),
        (
            CallHostRoute::LiveSync,
            av_sync(&av_bytes_for(3, &[(0, 1, None), (1, 1, None)]), b"c3"),
        ),
        (
            CallHostRoute::LiveSync,
            av_sync(&av_bytes_for(4, &[(0, 1, None)]), b"c4"),
        ),
    ]);
    let mut st = state();
    let mut s = session(&wire, &mut st);
    s.ringing_ack(&wire, &mut st, authority(), tasks(1))
        .unwrap();
    s.accept(&wire, &mut st, authority(), tasks(2)).unwrap();
    assert!(s.media_ready(&st, authority()).unwrap());
    assert_eq!(s.peer_microphone_muted(), Some(false));
    s.take_media(&st, authority(), 0, 0).unwrap();

    assert_eq!(
        s.poll(&wire, &mut st, authority(), tasks(3)).unwrap(),
        SyncProgress::MediaReady
    );
    assert_eq!(s.peer_microphone_muted(), Some(true));
    assert_eq!(
        s.poll(&wire, &mut st, authority(), tasks(4)).unwrap(),
        SyncProgress::MediaReady
    );
    assert_eq!(s.peer_microphone_muted(), Some(false));
    assert_eq!(
        s.poll(&wire, &mut st, authority(), tasks(5)).unwrap(),
        SyncProgress::MediaReady
    );
    assert_eq!(s.peer_microphone_muted(), Some(true));

    // Symmetric local-omitted snapshot ({ peer: 1 }) is also media-ready and unmuted.
    let wire = transport(vec![
        (CallHostRoute::AppAuth, auth_reply()),
        (CallHostRoute::RingingAck, ack_reply()),
        (
            CallHostRoute::Transfer,
            join_reply_with_av(false, &av_bytes_for(2, &[(1, 1, None)])),
        ),
    ]);
    let mut st = state();
    let mut s = session(&wire, &mut st);
    s.ringing_ack(&wire, &mut st, authority(), tasks(1))
        .unwrap();
    s.accept(&wire, &mut st, authority(), tasks(2)).unwrap();
    assert!(s.media_ready(&st, authority()).unwrap());
    assert_eq!(s.peer_microphone_muted(), Some(false));
}

fn outgoing_ringing_invite_reply(init_av: &[u8]) -> Vec<u8> {
    let (inv_eng, inv_ch) = capabilities_for_codec(0);
    let inv_cap = p::message(&[
        p::uint(1, 1),
        p::bytes(
            2,
            &p::message(&[p::bytes(1, &inv_eng), p::bytes(2, &inv_ch)]).unwrap(),
        ),
    ])
    .unwrap();
    let address = p::message(&[p::bytes(1, b"127.0.0.1"), p::uint(2, 6000)]).unwrap();
    let strategy = p::message(&[
        p::bytes(10, &[7; 32]),
        p::bytes(13, &inv_cap),
        p::uint(14, 0),
        p::bytes(
            15,
            &p::message(&[p::uint(1, 1), p::bytes(4, &address)]).unwrap(),
        ),
    ])
    .unwrap();
    let roster = p::message(&[
        p::uint(1, 1),
        p::bytes(2, &member("own", 0, 1)),
        p::bytes(2, &member("peer", 1, 2)),
    ])
    .unwrap();
    let client = p::message(&[
        p::bytes(1, &strategy),
        p::bytes(2, &roster),
        p::bytes(3, init_av),
        p::uint(5, 99),
        p::bytes(6, b"c0"),
    ])
    .unwrap();
    host_reply(
        &p::message(&[
            p::uint(1, 7),
            p::uint(2, 9),
            p::uint(3, 0),
            p::bytes(4, b"group"),
            p::bytes(5, &client),
        ])
        .unwrap(),
    )
}

fn item(kind: u64, body: &[u8]) -> Vec<u8> {
    p::message(&[p::uint(1, kind), p::bytes(2, body)]).unwrap()
}

fn sync(entries: Vec<Vec<u8>>, cursor: &[u8]) -> Vec<u8> {
    let mut notify_fields = vec![p::uint(3, 7), p::uint(4, 9)];
    for e in entries {
        notify_fields.push(p::bytes(5, &e));
    }
    let notify = p::message(&notify_fields).unwrap();
    let msg = p::message(&[p::uint(1, 10002), p::bytes(2, &notify)]).unwrap();
    host_reply(&p::message(&[p::bytes(1, &item(1, &msg)), p::bytes(2, cursor)]).unwrap())
}

#[test]
fn outgoing_split_polls_wait_for_cap_and_do_not_fabricate_mute_before_joined_av() {
    let members = p::message(&[
        p::uint(1, 7),
        p::uint(2, 9),
        p::uint(3, 2),
        p::bytes(4, &member("own", 0, 1)),
        p::bytes(4, &member("peer", 1, 1)),
    ])
    .unwrap();
    let (engine, channel) = capabilities_for_codec(17);
    let cap = p::message(&[
        p::uint(1, 2),
        p::bytes(
            2,
            &p::message(&[p::bytes(1, &engine), p::bytes(2, &channel)]).unwrap(),
        ),
    ])
    .unwrap();

    // 1. Outgoing voice: Poll 1 has roster (peer joined) BEFORE cap; Poll 2 has cap
    //    BEFORE joined AV (must not fabricate muted=true); Poll 3 has joined AV omitting peer.
    let wire = transport(vec![
        (CallHostRoute::AppAuth, auth_reply()),
        (
            CallHostRoute::Invite,
            outgoing_ringing_invite_reply(&av_bytes_for(1, &[(0, 1, None)])),
        ),
        (
            CallHostRoute::LiveSync,
            sync(vec![item(10, &members)], b"c1"),
        ),
        (CallHostRoute::LiveSync, sync(vec![item(11, &cap)], b"c2")),
        (
            CallHostRoute::LiveSync,
            sync(vec![item(12, WIRE_AV_OWN_0_ONLY_SEQ3)], b"c3"),
        ),
    ]);
    let mut st = state();
    let mut s =
        NativePersonalSession::authenticate(&wire, &mut st, authority(), 1, [9; 32], parameters())
            .unwrap();
    s.invite(&wire, &mut st, authority(), "peer", 123, tasks(1))
        .unwrap();
    assert_eq!(
        s.poll(&wire, &mut st, authority(), tasks(2)).unwrap(),
        SyncProgress::Waiting
    );
    assert_eq!(s.peer_microphone_muted(), None);
    assert_eq!(
        s.poll(&wire, &mut st, authority(), tasks(3)).unwrap(),
        SyncProgress::MediaReady
    );
    assert_eq!(s.peer_microphone_muted(), None);
    assert_eq!(
        s.poll(&wire, &mut st, authority(), tasks(4)).unwrap(),
        SyncProgress::MediaReady
    );
    assert_eq!(s.peer_microphone_muted(), Some(true));

    // 2. Outgoing video: Poll 1 has roster + cap + omitted-peer AV (mic and camera off).
    let wire = video_transport(vec![
        (CallHostRoute::AppAuth, auth_reply()),
        (
            CallHostRoute::Invite,
            outgoing_ringing_invite_reply(&av_bytes_for(1, &[(0, 3, None)])),
        ),
        (
            CallHostRoute::LiveSync,
            sync(
                vec![
                    item(10, &members),
                    item(11, &cap),
                    item(12, WIRE_AV_VIDEO_OWN_0_ONLY_SEQ5),
                ],
                b"c1",
            ),
        ),
    ]);
    let mut st = state();
    let mut s =
        NativePersonalSession::authenticate(&wire, &mut st, authority(), 1, [9; 32], parameters())
            .unwrap();
    s.invite_with_mode(
        &wire,
        &mut st,
        authority(),
        "peer",
        personal::CallMediaMode::Video {
            camera_enabled: true,
        },
        123,
        tasks(1),
    )
    .unwrap();
    assert_eq!(
        s.poll(&wire, &mut st, authority(), tasks(2)).unwrap(),
        SyncProgress::MediaReady
    );
    assert_eq!(s.peer_microphone_muted(), Some(true));
    assert_eq!(s.peer_camera_enabled(), Some(false));
}

#[test]
fn outgoing_av_before_roster_preserves_explicit_peer_state_and_codec0_cap_stays_waiting() {
    let members = p::message(&[
        p::uint(1, 7),
        p::uint(2, 9),
        p::uint(3, 2),
        p::bytes(4, &member("own", 0, 1)),
        p::bytes(4, &member("peer", 1, 1)),
    ])
    .unwrap();
    let (unselected_engine, unselected_channel) = capabilities_for_codec(0);
    let unselected_cap = p::message(&[
        p::uint(1, 2),
        p::bytes(
            2,
            &p::message(&[
                p::bytes(1, &unselected_engine),
                p::bytes(2, &unselected_channel),
            ])
            .unwrap(),
        ),
    ])
    .unwrap();
    let (engine, channel) = capabilities_for_codec(17);
    let selected_cap = p::message(&[
        p::uint(1, 3),
        p::bytes(
            2,
            &p::message(&[p::bytes(1, &engine), p::bytes(2, &channel)]).unwrap(),
        ),
    ])
    .unwrap();

    // 1. Outgoing video: Poll 1 delivers explicit peer AV (mic muted, camera off: status=0)
    //    BEFORE joined roster; Poll 2 delivers codec-0 cap update (must stay awaiting_cap);
    //    Poll 3 delivers joined roster (must stay Waiting, not UnsupportedCallMedia);
    //    Poll 4 delivers selected cap -> MediaReady with explicit peer mute/camera state visible.
    let wire = video_transport(vec![
        (CallHostRoute::AppAuth, auth_reply()),
        (
            CallHostRoute::Invite,
            outgoing_ringing_invite_reply(&av_bytes_for(1, &[(0, 3, None)])),
        ),
        (
            CallHostRoute::LiveSync,
            sync(
                vec![item(12, &av_bytes_for(2, &[(0, 3, None), (1, 0, None)]))],
                b"c1",
            ),
        ),
        (
            CallHostRoute::LiveSync,
            sync(vec![item(11, &unselected_cap)], b"c2"),
        ),
        (
            CallHostRoute::LiveSync,
            sync(vec![item(10, &members)], b"c3"),
        ),
        (
            CallHostRoute::LiveSync,
            sync(vec![item(11, &selected_cap)], b"c4"),
        ),
    ]);
    let mut st = state();
    let mut s =
        NativePersonalSession::authenticate(&wire, &mut st, authority(), 1, [9; 32], parameters())
            .unwrap();
    s.invite_with_mode(
        &wire,
        &mut st,
        authority(),
        "peer",
        personal::CallMediaMode::Video {
            camera_enabled: true,
        },
        123,
        tasks(1),
    )
    .unwrap();
    assert_eq!(
        s.poll(&wire, &mut st, authority(), tasks(2)).unwrap(),
        SyncProgress::Waiting
    );
    assert_eq!(
        s.poll(&wire, &mut st, authority(), tasks(3)).unwrap(),
        SyncProgress::Waiting
    );
    assert_eq!(
        s.poll(&wire, &mut st, authority(), tasks(4)).unwrap(),
        SyncProgress::Waiting
    );
    assert_eq!(s.peer_microphone_muted(), Some(true));
    assert_eq!(s.peer_camera_enabled(), Some(false));
    assert_eq!(
        s.poll(&wire, &mut st, authority(), tasks(5)).unwrap(),
        SyncProgress::MediaReady
    );
    assert_eq!(s.peer_microphone_muted(), Some(true));
    assert_eq!(s.peer_camera_enabled(), Some(false));

    // 2. Outgoing voice: Poll 1 delivers explicit muted peer AV BEFORE Poll 2 roster + cap.
    let wire = transport(vec![
        (CallHostRoute::AppAuth, auth_reply()),
        (
            CallHostRoute::Invite,
            outgoing_ringing_invite_reply(&av_bytes_for(1, &[(0, 1, None)])),
        ),
        (
            CallHostRoute::LiveSync,
            sync(vec![item(12, WIRE_AV_OWN_0_PEER_1_MUTED_SEQ3)], b"c1"),
        ),
        (
            CallHostRoute::LiveSync,
            sync(vec![item(10, &members), item(11, &selected_cap)], b"c2"),
        ),
    ]);
    let mut st = state();
    let mut s =
        NativePersonalSession::authenticate(&wire, &mut st, authority(), 1, [9; 32], parameters())
            .unwrap();
    s.invite(&wire, &mut st, authority(), "peer", 123, tasks(1))
        .unwrap();
    assert_eq!(
        s.poll(&wire, &mut st, authority(), tasks(2)).unwrap(),
        SyncProgress::Waiting
    );
    assert_eq!(
        s.poll(&wire, &mut st, authority(), tasks(3)).unwrap(),
        SyncProgress::MediaReady
    );
    assert_eq!(s.peer_microphone_muted(), Some(true));
}
